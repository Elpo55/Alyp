use super::Profile;
use crate::{
    i18n::{Language, Locale},
    session::Controller,
    settings::Settings,
};
use anyhow::{Context, Result, bail, ensure};
use parking_lot::Mutex;
use serde_json::Value;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

pub(super) const COMMANDS: [(&str, &str); 9] = [
    ("start", "Start the current queue"),
    ("pause", "Pause the session"),
    ("resume", "Resume the session"),
    ("stop", "Stop the session"),
    ("status", "Check session status"),
    ("image", "Show the latest screenshot"),
    ("queue", "View the brawler queue"),
    ("confirm", "Confirm the selected brawler"),
    ("restart", "Restart Brawl Stars"),
];

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    Start,
    Pause(bool),
    Stop,
    Status,
    Image,
    Queue(usize),
    Confirm(String),
    Restart,
}

impl Action {
    pub fn parse(name: &str, argument: &str, page: usize) -> Option<Self> {
        Some(match name {
            "start" => Self::Start,
            "pause" => Self::Pause(true),
            "resume" => Self::Pause(false),
            "stop" => Self::Stop,
            "status" => Self::Status,
            "image" => Self::Image,
            "queue" => Self::Queue(page),
            "confirm" => Self::Confirm(argument.to_owned()),
            "restart" => Self::Restart,
            _ => return None,
        })
    }
}

#[derive(Default)]
pub(super) struct Message {
    pub text: String,
    pub photo: Option<Arc<[u8]>>,
    pub starting: Option<String>,
}

impl Message {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }
}

fn problem(language: Language, error: anyhow::Error) -> String {
    if error.is::<rusqlite::Error>() {
        language.text("Alyp could not access local session storage. Check disk space and folder permissions.")
            .to_owned()
    } else if error.is::<std::io::Error>() {
        language
            .text("Alyp could not access a local file or device. Open Logs in Alyp for details.")
            .to_owned()
    } else {
        language.event(&error.to_string()).into_owned()
    }
}

fn startup(language: Language, serial: &str, status: &Value, revision: &str) -> Option<String> {
    let replaced = status["queue_revision"] != revision;
    if !replaced
        && status["active"] == true
        && status["frame_id"] == 0
        && !matches!(
            status["phase"].as_str(),
            Some("waiting-game" | "paused" | "stopping")
        )
    {
        return None;
    }
    let prefix = if !replaced && status["failed"] == true {
        "Could not start Alyp on {serial}"
    } else {
        "Alyp on {serial}"
    };
    let state = if replaced {
        "Session ended"
    } else {
        status["state"].as_str().unwrap_or("Session ended")
    };
    Some(format!(
        "{}\n{}",
        language.render(prefix, &[("serial", serial)]),
        language.event(state)
    ))
}

#[derive(Clone)]
pub(super) struct Control {
    controller: Arc<Mutex<Option<Controller>>>,
    profile: Option<Profile>,
    stop: Arc<AtomicBool>,
    pub serial: String,
    pub language: Locale,
}

impl Control {
    pub fn new(
        controller: Controller,
        profile: Option<Profile>,
        stop: Arc<AtomicBool>,
        language: Locale,
    ) -> Self {
        let serial = controller.serial().to_owned();
        Self {
            controller: Arc::new(Mutex::new(Some(controller))),
            profile,
            stop,
            serial,
            language,
        }
    }

    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Release);
    }
    pub fn close(&self) {
        self.controller.lock().take();
    }

    fn with<T>(&self, apply: impl FnOnce(&mut Controller) -> Result<T>) -> Result<T> {
        let mut current = self.controller.lock();
        ensure!(
            !self.stop.load(Ordering::Acquire),
            "This controller is closed."
        );
        apply(current.as_mut().context("This controller is closed.")?)
    }

    fn settings(&self) -> Result<Option<Settings>> {
        let Some(profile) = &self.profile else {
            return Ok(None);
        };
        let current = profile.read().clone();
        Settings::parse(&current).map(Some)
    }

    fn execute(&self, action: Action) -> Result<Message> {
        self.with(|controller| {
            let language = self.language.get();
            let text = match action {
                Action::Start => {
                    controller.start(self.settings()?)?;
                    let status = controller.status()?;
                    let revision = status["queue_revision"]
                        .as_str()
                        .context("Missing queue revision")?;
                    if let Some(message) = startup(language, &self.serial, &status, revision) {
                        message
                    } else {
                        return Ok(Message {
                            text: language
                                .render("Starting Alyp on {serial}…", &[("serial", &self.serial)]),
                            starting: Some(revision.to_owned()),
                            photo: None,
                        });
                    }
                }
                Action::Image => {
                    let bytes = controller.snapshot(false)?;
                    if bytes.is_empty() {
                        language.text("No image available.").into()
                    } else {
                        return Ok(Message {
                            photo: Some(bytes),
                            ..Message::default()
                        });
                    }
                }
                Action::Queue(page) => {
                    let settings = self.settings()?;
                    controller.queue(page, settings.as_ref(), language)?
                }
                Action::Confirm(name) => {
                    controller.confirm_named(language.canonical(&name))?;
                    language.text("Brawler confirmed.").into()
                }
                Action::Restart => {
                    controller.restart_game()?;
                    language
                        .text("Game restart requested. The queue will resume from the lobby.")
                        .into()
                }
                Action::Status | Action::Pause(_) | Action::Stop => {
                    match action {
                        Action::Pause(enabled) => controller.pause(enabled)?,
                        Action::Stop => controller.stop()?,
                        _ => {}
                    }
                    language.event(&controller.status_text()?).into_owned()
                }
            };
            Ok(Message::new(text))
        })
    }

    pub async fn command(&self, action: Action) -> Message {
        let control = self.clone();
        match tokio::task::spawn_blocking(move || control.execute(action)).await {
            Ok(Ok(reply)) => reply,
            Ok(Err(e)) => Message::new(problem(self.language.get(), e)),
            Err(_) => Message::new(
                self.language
                    .get()
                    .text("The command could not be completed."),
            ),
        }
    }

    pub async fn started(&self, revision: String) -> String {
        let revision: Arc<str> = revision.into();
        let mut attempts = 0;
        loop {
            tokio::time::sleep(Duration::from_millis(if attempts < 40 {
                250
            } else {
                1000
            }))
            .await;
            let control = self.clone();
            let id = revision.clone();
            match tokio::task::spawn_blocking(move || control.with(|c| c.poll(&id))).await {
                Ok(Ok(status)) => {
                    if let Some(result) =
                        startup(self.language.get(), &self.serial, &status, &revision)
                    {
                        return result;
                    }
                }
                Ok(Err(e)) => return problem(self.language.get(), e),
                Err(_) => {
                    return self
                        .language
                        .get()
                        .text("Could not read the session status.")
                        .into();
                }
            }
            attempts += 1;
        }
    }

    pub fn report(&self) -> Result<Message> {
        self.with(|controller| {
            let status = controller.status()?;
            if status["active"] != true || status["failed"] == true {
                bail!("No active session");
            }
            let state = match status["phase"].as_str() {
                Some("paused") => "Paused",
                Some("stopping") => "Stopping",
                _ => status["state"].as_str().unwrap_or_default(),
            };
            let language = self.language.get();
            let mut message = Message::new(language.event(state));
            if let Some(progress) = progress(language, &status) {
                message.text.push('\n');
                message.text.push_str(&progress);
            }
            if status["frame_live"] == true {
                message.photo = controller
                    .snapshot(true)
                    .ok()
                    .filter(|data| !data.is_empty());
            }
            Ok(message)
        })
    }
}

fn progress(language: Language, status: &Value) -> Option<String> {
    let position = status["queue_index"].as_u64()?.checked_add(1)?;
    let total = status["queue"].as_array()?.len();
    let matches = language.count("{count} matches", status["matches"].as_u64()?);
    let wins = language.count("{count} wins", status["wins"].as_u64()?);
    let mut line = language.render(
        "Queue {position}/{total}, {matches}, {wins}",
        &[
            ("position", &position.to_string()),
            ("total", &total.to_string()),
            ("matches", &matches),
            ("wins", &wins),
        ],
    );
    if let Some(trophies) = status["trophies"].as_u64() {
        line.push_str(&format!(
            " ({})",
            language.count("{count} trophies", trophies)
        ));
    }
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn startup_reports_and_progress_use_the_selected_language() {
        let fr = Language::from_code("fr").unwrap();
        let mut status = json!({
            "queue_revision":"abc","active":true,"phase":"loading","state":"Reading menu",
            "frame_id":0,"queue_index":0,"queue":[{},{}],"matches":2,"wins":1,"trophies":745
        });
        assert!(startup(fr, "mock", &status, "abc").is_none());
        status["frame_id"] = 1.into();
        assert_eq!(
            startup(fr, "mock", &status, "abc").unwrap(),
            "Alyp sur mock\nLecture du menu"
        );
        assert_eq!(
            startup(fr, "mock", &status, "other").unwrap(),
            "Alyp sur mock\nSession terminée"
        );
        assert_eq!(
            progress(fr, &status).unwrap(),
            "File 1/2, 2 matchs, 1 victoire (745 trophées)"
        );
        status["trophies"] = Value::Null;
        assert_eq!(
            progress(fr, &status).unwrap(),
            "File 1/2, 2 matchs, 1 victoire"
        );
    }
}
