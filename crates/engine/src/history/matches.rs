use super::{hash::digest, is_win, migrate};
use crate::settings::{ABILITIES, Entry, GAME_MODES, Settings, TRIO, brawler_key};
use anyhow::{Context, Result, ensure};
use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone, Debug, Serialize)]
pub struct Goal {
    pub id: String,
    pub brawler: String,
    pub metric: &'static str,
    pub target: u64,
}

pub fn goal_message(name: &str, metric: &str, target: u64) -> String {
    let name = if name.is_empty() {
        "Current brawler"
    } else {
        name
    };
    match metric {
        "matches" | "wins" => {
            let action = if metric == "wins" { "won" } else { "played" };
            let unit = if target == 1 { "match" } else { "matches" };
            format!("{name} {action} {target} {unit}")
        }
        "trophies" if target == 1 => format!("{name} reached 1 trophy"),
        _ => format!("{name} reached {target} {metric}"),
    }
}

#[derive(Default, Copy, Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    pub index: usize,
    pub count: u64,
    pub wins: u64,
}

struct Checkpoint {
    serial: String,
    hash: String,
}

fn targets(settings: &Settings, normalize: bool) -> String {
    let trio = settings.game_mode == TRIO;
    let items = settings
        .queue
        .iter()
        .map(|e| {
            let name = if normalize {
                brawler_key(&e.brawler)
            } else {
                e.brawler.clone()
            };
            json!([name, e.matches, e.wins, e.trophies, trio])
        })
        .collect();
    let prefix = if normalize { "brawlers:" } else { "targets:" };
    format!("{prefix}{}", digest(Value::Array(items)))
}

fn previous_hashes(settings: &Settings) -> [String; 3] {
    let trio = settings.game_mode == TRIO;
    let mut profile = json!(settings.queue);
    for entry in profile.as_array_mut().unwrap() {
        entry[TRIO] = trio.into();
        for key in ["projectile_speed", "hold_seconds", "retreat_range"] {
            if entry[key] == 0.0 {
                entry[key] = 0.into();
            }
        }
    }
    let old = digest(profile.clone());
    for entry in profile.as_array_mut().unwrap() {
        if entry["abilities"] == json!(ABILITIES) {
            entry["abilities"] = json!([]);
        }
    }
    [targets(settings, false), old, digest(profile)]
}

impl Checkpoint {
    fn restore(db: &Connection, s: &Settings, serial: &str) -> Result<(Option<Self>, Progress)> {
        if !s.resume_queue {
            if db
                .prepare(
                    "SELECT 1 FROM queue_progress WHERE serial=? AND tag=? AND package=? LIMIT 1",
                )?
                .exists(params![serial, s.player_tag, s.package])?
            {
                db.execute(
                    "DELETE FROM queue_progress WHERE serial=? AND tag=? AND package=?",
                    params![serial, s.player_tag, s.package],
                )?;
            }
            return Ok((None, Progress::default()));
        }
        let checkpoint = Self {
            serial: serial.to_owned(),
            hash: targets(s, true),
        };
        let mut query = db.prepare(
            "SELECT position, matches, wins FROM queue_progress
             WHERE serial = ? AND tag = ? AND package = ? AND queue_hash = ?",
        )?;
        let mut read = |hash: &str| {
            query
                .query_row(params![serial, s.player_tag, s.package, hash], |r| {
                    Ok(Progress {
                        index: r.get::<_, u32>(0)? as usize,
                        count: r.get::<_, u32>(1)?.into(),
                        wins: r.get::<_, u32>(2)?.into(),
                    })
                })
                .optional()
        };
        let mut progress = read(&checkpoint.hash)?;
        if progress.is_none() {
            for hash in previous_hashes(s) {
                if let Some(record) = read(&hash)? {
                    let tx = db.unchecked_transaction()?;
                    tx.execute(
                        "DELETE FROM queue_progress
                         WHERE serial = ? AND tag = ? AND package = ? AND queue_hash = ?",
                        params![serial, s.player_tag, s.package, hash],
                    )?;
                    if record.index < s.queue.len() {
                        checkpoint.save(&tx, s, record)?;
                        progress = Some(record);
                    }
                    tx.commit()?;
                    break;
                }
            }
        }
        Ok((
            Some(checkpoint),
            progress
                .filter(|p| p.index < s.queue.len())
                .unwrap_or_default(),
        ))
    }

    fn save(&self, db: &Connection, s: &Settings, p: Progress) -> Result<()> {
        if p.index >= s.queue.len() {
            db.execute(
                "DELETE FROM queue_progress WHERE serial=? AND tag=? AND package=?",
                params![self.serial, s.player_tag, s.package],
            )?;
        } else {
            db.execute(
                "INSERT OR REPLACE INTO queue_progress VALUES(?,?,?,?,?,?,?)",
                params![
                    self.serial,
                    s.player_tag,
                    s.package,
                    self.hash,
                    i64::try_from(p.index)?,
                    i64::try_from(p.count)?,
                    i64::try_from(p.wins)?
                ],
            )?;
        }
        Ok(())
    }
}

pub struct Matches {
    pub settings: Arc<Settings>,
    db: Connection,
    serial: Option<String>,
    checkpoint: Option<Checkpoint>,
    pub run: String,
    pub progress: Progress,
    pub start: Option<f64>,
    pub brawler: String,
    pub match_mode: Option<String>,
    pub trophies: Option<i64>,
    pub trophy_recorded: bool,
    lobby_trophies: Option<(String, i64)>,
    before: Option<i64>,
    pub pending_trophies: Option<(i64, String)>,
    pub goals: Arc<VecDeque<Goal>>,
    pub(crate) on_goal: Option<fn(&Goal)>,
}

impl Matches {
    pub fn replay(s: Arc<Settings>) -> Result<Self> {
        let mut db = Connection::open_in_memory()?;
        migrate(&mut db)?;
        Self::new(s, db, None)
    }

    pub fn new(settings: Arc<Settings>, db: Connection, serial: Option<String>) -> Result<Self> {
        let (checkpoint, progress) = if let Some(id) = &serial {
            Checkpoint::restore(&db, &settings, id)?
        } else {
            (None, Progress::default())
        };
        Ok(Self {
            settings,
            db,
            serial,
            checkpoint,
            run: Uuid::new_v4().simple().to_string(),
            progress,
            start: None,
            brawler: String::new(),
            match_mode: None,
            trophies: None,
            trophy_recorded: false,
            lobby_trophies: None,
            before: None,
            pending_trophies: None,
            goals: Arc::default(),
            on_goal: None,
        })
    }

    pub fn complete(&self) -> bool {
        self.progress.index >= self.settings.queue.len()
    }
    pub fn entry(&self) -> &Entry {
        &self.settings.queue[self.progress.index.min(self.settings.queue.len() - 1)]
    }
    pub fn playing_requested(&self) -> bool {
        let name = &self.entry().brawler;
        name.is_empty() || brawler_key(name) == brawler_key(&self.brawler)
    }

    pub fn battle(&mut self, now: f64, name: &str, game_mode: &str) {
        if self.start.is_some() || self.complete() {
            return;
        }
        self.start = Some(now);
        self.brawler = name.to_owned();
        self.match_mode = GAME_MODES
            .contains(&game_mode)
            .then(|| game_mode.to_owned());
        self.trophy_recorded = false;
        self.before = self
            .lobby_trophies
            .take()
            .filter(|(k, _)| *k == brawler_key(name))
            .map(|(_, n)| n);
        self.pending_trophies = None;
    }

    pub fn discard_battle(&mut self) {
        self.start = None;
        self.brawler.clear();
        self.match_mode = None;
        self.trophy_recorded = false;
        self.lobby_trophies = None;
        self.before = None;
        self.pending_trophies = None;
    }

    pub fn record_trophies(&mut self, n: i64, check_goal: bool) -> Result<bool> {
        ensure!(n >= 0, "Invalid trophy count");
        if self.complete() {
            return Ok(true);
        }
        let target = self.entry().trophies;
        if check_goal && target > 0 && n as u64 >= target {
            let tx = self.db.unchecked_transaction()?;
            let goal = self.write_goal(&tx, "trophies", target)?;
            tx.commit()?;
            return Ok(self.advance(goal));
        }
        if self.trophy_recorded && self.trophies == Some(n) {
            return Ok(false);
        }
        self.trophies = Some(n);
        self.trophy_recorded = true;
        if !self.entry().brawler.is_empty() {
            self.lobby_trophies = Some((brawler_key(&self.entry().brawler), n));
        }
        Ok(false)
    }

    pub fn confirm_trophies(&mut self, value: i64) -> Result<()> {
        ensure!(value >= 0, "Invalid trophy count");
        let (id, name) = self
            .pending_trophies
            .as_ref()
            .context("No match to update")?;
        self.db.execute(
            "UPDATE match_trophies SET trophies_after=? WHERE match_id=?",
            params![value, id],
        )?;
        let key = brawler_key(name);
        if !self.complete() && brawler_key(&self.entry().brawler) == key {
            self.trophies = Some(value);
            self.trophy_recorded = true;
        }
        self.lobby_trophies = Some((key, value));
        self.pending_trophies = None;
        Ok(())
    }

    pub fn finish(&mut self, outcome: &str, now: f64, mode: &str) -> Result<bool> {
        let Some(start) = self.start else {
            return Ok(false);
        };
        let mut p = self.progress;
        let mut goal = None;
        let mode = if GAME_MODES.contains(&mode) {
            Some(mode)
        } else {
            self.match_mode.as_deref()
        };
        let tx = self.db.unchecked_transaction()?;
        if self.serial.is_some() && !self.settings.player_tag.is_empty() {
            tx.execute(
                "INSERT OR IGNORE INTO run_accounts VALUES(?,?)",
                params![self.run, self.settings.player_tag],
            )?;
        }
        tx.execute(
            "INSERT INTO matches(ended, brawler, outcome, seconds, mode, run, game_mode)
             VALUES (?, ?, ?, ?, 'play', ?, ?)",
            params![
                Utc::now().to_rfc3339_opts(SecondsFormat::Micros, false),
                self.brawler,
                outcome,
                now - start,
                self.run,
                mode,
            ],
        )?;
        let id = tx.last_insert_rowid();
        if let Some(score) = self.before {
            tx.execute(
                "INSERT INTO match_trophies(match_id,trophies_before) VALUES(?,?)",
                [id, score],
            )?;
        }
        if self.playing_requested() {
            p.count += 1;
            p.wins += u64::from(is_win(outcome));
            let e = self.entry();
            if e.wins > 0 && p.wins >= e.wins {
                goal = Some(self.write_goal(&tx, "wins", e.wins)?);
            } else if e.matches > 0 && p.count >= e.matches {
                goal = Some(self.write_goal(&tx, "matches", e.matches)?);
            } else if let Some(checkpoint) = &self.checkpoint {
                checkpoint.save(&tx, &self.settings, p)?;
            }
        }
        tx.commit()?;
        self.start = None;
        if self.before.take().is_some() {
            self.pending_trophies = Some((id, self.brawler.clone()));
        }
        if let Some(goal) = goal {
            return Ok(self.advance(goal));
        }
        self.progress = p;
        Ok(false)
    }

    fn write_goal(&self, db: &Connection, metric: &'static str, target: u64) -> Result<Goal> {
        let p = Progress {
            index: self.progress.index + 1,
            ..Progress::default()
        };
        if let Some(serial) = &self.serial {
            db.execute(
                "INSERT INTO completed_goals(serial, brawler, metric, target, queue_complete)
                 VALUES (?, ?, ?, ?, ?)",
                params![
                    serial,
                    self.entry().brawler,
                    metric,
                    i64::try_from(target)?,
                    p.index == self.settings.queue.len(),
                ],
            )?;
            db.execute(
                "DELETE FROM completed_goals WHERE id<=?",
                [db.last_insert_rowid() - 2000],
            )?;
        }
        if let Some(checkpoint) = &self.checkpoint {
            checkpoint.save(db, &self.settings, p)?;
        }
        Ok(Goal {
            id: format!("{}:{}", self.run, self.progress.index),
            brawler: self.entry().brawler.clone(),
            metric,
            target,
        })
    }

    fn advance(&mut self, goal: Goal) -> bool {
        if let Some(notify) = self.on_goal {
            notify(&goal);
        }
        let goals = Arc::make_mut(&mut self.goals);
        if goals.len() >= 32 {
            goals.pop_front();
        }
        goals.push_back(goal);
        self.progress = Progress {
            index: self.progress.index + 1,
            ..Default::default()
        };
        self.trophies = None;
        self.trophy_recorded = false;
        self.complete()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::open;
    #[test]
    fn goal_messages_include_the_brawler_and_the_unit() {
        assert_eq!(
            goal_message("", "matches", 1),
            "Current brawler played 1 match"
        );
        assert_eq!(goal_message("Bull", "wins", 1), "Bull won 1 match");
        assert_eq!(goal_message("Colt", "trophies", 1), "Colt reached 1 trophy");
    }
    #[test]
    fn resumes_legacy_progress_and_stops_at_absolute_trophy_goal() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let s = Arc::new(Settings::parse(
            "resume_queue=true\n[[queue]]\nbrawler='Colt'\ntrophies=1000\n[[queue]]\nbrawler='BULL'\nwins=2",
        )?);
        assert_eq!(
            targets(&s, true),
            "brawlers:496463674bad929dc5df8f2eb845a082c3ba06d3c21da7150702bba22d386eb6"
        );
        let new = || Matches::new(s.clone(), open(dir.path())?, Some("test".into()));
        let mut m = new()?;
        m.record_trophies(707, true)?;
        for i in 0..5 {
            m.battle(0., "COLT", "solo_showdown");
            assert!(!m.finish("win", 10., "auto")?);
            assert!(!m.finish("win", 10., "auto")?);
            m.confirm_trophies(715 + i * 8)?;
        }
        drop(m);
        let mut m = new()?;
        assert_eq!(m.progress.count, 5);
        assert_eq!(m.progress.index, 0);
        assert!(!m.record_trophies(999, true)?);
        assert!(!m.record_trophies(1000, true)?);
        assert_eq!(m.entry().brawler, "BULL");
        assert_eq!(m.goals[0].target, 1000);
        let earlier = m.goals.clone();
        for i in 0..2 {
            m.battle(100., "Bull", "trio_showdown");
            assert_eq!(m.finish("trio-rank-2", 120., "auto")?, i == 1);
        }
        assert!(m.complete());
        assert_eq!(earlier.len(), 1);
        assert_eq!(m.goals.len(), 2);
        assert_eq!(new()?.progress, Progress::default());
        Ok(())
    }
    #[test]
    fn wrong_brawler_and_failed_writes_do_not_advance_the_queue() -> Result<()> {
        let mut m = Matches::replay(Arc::new(Settings::parse(
            "[[queue]]\nbrawler='Bull'\nmatches=1",
        )?))?;
        m.on_goal = Some(|_| panic!("Uncommitted goal"));
        m.battle(2., "Colt", "auto");
        assert!(!m.finish("win", 5., "auto")?);
        assert_eq!(m.progress, Progress::default());
        m.db.execute_batch(
            "CREATE TRIGGER broken BEFORE INSERT ON matches BEGIN SELECT RAISE(FAIL,'busy');END",
        )?;
        m.battle(6., "Bull", "auto");
        assert!(m.finish("win", 7., "auto").is_err());
        assert_eq!(m.start, Some(6.));
        m.db.execute_batch("DROP TRIGGER broken")?;
        m.on_goal = Some(|goal| assert_eq!((goal.metric, goal.target), ("matches", 1)));
        assert!(m.finish("win", 7., "auto")?);
        Ok(())
    }
}
