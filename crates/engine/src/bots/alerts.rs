use super::{Bot, Platform, RETRY_ALERT, commands::Message, http::Failure};
use crate::{history, i18n::Language};
use anyhow::Result;
use rusqlite::Connection;
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

pub(super) trait Delivery: Send {
    fn send(&mut self, message: &Message) -> impl Future<Output = Result<(), Failure>> + Send;
}

struct History {
    db: Connection,
    goals: Option<i64>,
    failures: Option<i64>,
}

impl History {
    fn new(path: &Path, serial: &str, goals: bool, failures: bool) -> Result<Self> {
        let db = history::open(path)?;
        db.busy_timeout(Duration::from_millis(250))?;
        let cursor = |sql: &str| db.query_row(sql, [serial], |r| r.get(0));
        let goals = goals
            .then(|| cursor("SELECT coalesce(max(id),0) FROM completed_goals WHERE serial=?"))
            .transpose()?;
        let failures = failures
            .then(|| {
                cursor(
                    "SELECT coalesce(max(id), 0) FROM session_events
                 WHERE serial = ? AND level = 'error'",
                )
            })
            .transpose()?;
        Ok(Self {
            db,
            goals,
            failures,
        })
    }

    fn messages(&mut self, serial: &str, language: Language) -> Result<Vec<String>> {
        let mut lines = Vec::new();
        let mut goals = self.goals;
        let mut failures = self.failures;
        if let Some(after) = goals {
            let mut query = self.db.prepare_cached(
                "SELECT id, brawler, metric, target, queue_complete FROM completed_goals
                 WHERE serial = ? AND id > ? ORDER BY id LIMIT 8",
            )?;
            let mut rows = query.query((serial, after))?;
            while let Some(row) = rows.next()? {
                let name: String = row.get(1)?;
                let metric: String = row.get(2)?;
                let target = u64::try_from(row.get::<_, i64>(3)?)?;
                let summary = language.goal(&name, &metric, target);
                let mut message =
                    language.render("Goal reached: {summary}.", &[("summary", &summary)]);
                if row.get::<_, bool>(4)? {
                    message.push(' ');
                    message.push_str(language.text("Queue complete."));
                }
                lines.push(message);
                goals = Some(row.get(0)?);
            }
        }
        if let Some(after) = failures {
            let mut query = self.db.prepare_cached(
                "SELECT id FROM session_events
                 WHERE serial = ? AND level = 'error' AND id > ? ORDER BY id LIMIT 8",
            )?;
            let mut rows = query.query((serial, after))?;
            while let Some(row) = rows.next()? {
                failures = Some(row.get(0)?);
                lines.push(
                    language
                        .text("Session ended with an error. Open Logs in Alyp for details.")
                        .into(),
                );
            }
        }
        self.goals = goals;
        self.failures = failures;
        Ok(lines)
    }
}

pub(super) struct Alerts {
    history: Option<History>,
    interval: Duration,
    next: Instant,
}

impl Alerts {
    pub async fn new(bot: &Arc<Bot>) -> Self {
        let interval = Duration::from_secs(bot.config.report_minutes * 60);
        let mut alerts = Self {
            history: None,
            interval,
            next: Instant::now() + interval,
        };
        if bot.config.goals || bot.config.failures {
            let control = bot.clone();
            let history = tokio::task::spawn_blocking(move || {
                History::new(
                    &control.paths.history,
                    &control.control.serial,
                    control.config.goals,
                    control.config.failures,
                )
            })
            .await;
            if let Ok(Ok(history)) = history {
                alerts.history = Some(history);
            } else {
                let mut status = bot.status.lock();
                status.history_error =
                    "Could not open session history. Reconnect the bot to retry session alerts.";
                status.goals = false;
                status.failures = false;
            }
        }
        alerts
    }

    fn pending(&mut self, bot: &Bot) -> Option<Message> {
        let mut lines = self
            .history
            .as_mut()
            .and_then(|h| {
                h.messages(&bot.control.serial, bot.control.language.get())
                    .ok()
            })
            .unwrap_or_default();
        let mut result = Message::default();
        if !self.interval.is_zero() && Instant::now() >= self.next {
            self.next = Instant::now() + self.interval;
            if let Ok(report) = bot.control.report() {
                lines.push(report.text);
                result.photo = report.photo;
            }
        }
        if lines.is_empty() {
            return None;
        }
        result.text = lines.join("\n");
        Some(result)
    }

    pub async fn deliver(mut self, bot: Arc<Bot>, mut delivery: impl Delivery) {
        let mut pending = None;
        while self.history.is_some() || !self.interval.is_zero() {
            let mut wait = Duration::from_secs(2);
            if bot.status.lock().connection == "Connected" {
                if pending.is_none() {
                    let control = bot.clone();
                    let Ok((alerts, message)) = tokio::task::spawn_blocking(move || {
                        let message = self.pending(&control);
                        (self, message)
                    })
                    .await
                    else {
                        break;
                    };
                    self = alerts;
                    pending = message;
                }
                if let Some(message) = &pending {
                    match delivery.send(message).await {
                        Ok(()) => {
                            pending = None;
                            bot.alert("");
                        }
                        Err(e) if matches!(e.code, 400 | 403 | 404) => {
                            bot.alert(match bot.config.platform {
                                Platform::Telegram => "Session alerts stopped. Open the bot's private chat and send /help, then reconnect it.",
                                Platform::Discord => "Session alerts stopped. Allow direct messages from the bot, then reconnect it.",
                            });
                            break;
                        }
                        Err(e) => {
                            bot.alert(RETRY_ALERT);
                            wait = Duration::from_secs(15).max(e.retry);
                        }
                    }
                }
                if self.history.is_none() && pending.is_none() {
                    wait = self
                        .next
                        .saturating_duration_since(Instant::now())
                        .max(Duration::from_secs(1));
                }
            }
            tokio::time::sleep(wait).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_reports_new_goals_and_redacts_failures() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let db = history::open(folder.path())?;
        let insert = "INSERT INTO completed_goals(serial, brawler, metric, target, queue_complete)
                      VALUES (?, ?, 'trophies', 1000, 1)";
        db.execute(insert, ["emulator", "Rosa"])?;
        let mut stream = History::new(folder.path(), "emulator", true, true)?;
        let mut localized = History::new(folder.path(), "emulator", true, true)?;
        db.execute(insert, ["other", "Stu"])?;
        db.execute(insert, ["emulator", "Bull"])?;
        db.execute(
            "INSERT INTO session_events(recorded, serial, mode, level, message, run)
             VALUES ('2026', 'emulator', 'play', 'error', 'private detail', 'test')",
            [],
        )?;
        assert_eq!(
            stream.messages("emulator", Language::default())?,
            [
                "Bull reached 1000 trophies. Queue complete.",
                "Session ended with an error. Open Logs in Alyp for details."
            ]
        );
        assert!(stream.messages("emulator", Language::default())?.is_empty());
        assert_eq!(
            localized.messages("emulator", Language::from_code("fr").unwrap())?,
            [
                "Objectif atteint pour Bull (1000 trophées). File terminée.",
                "La session s’est arrêtée sur une erreur. Consultez le journal dans Alyp.",
            ]
        );
        Ok(())
    }
}
