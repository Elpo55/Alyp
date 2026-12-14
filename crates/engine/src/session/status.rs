use super::preview::{Picture, Preview};
use crate::{
    cancel::{Cancel, now},
    history::{events::EventWriter, matches::Goal},
    i18n::Language,
    menu::Selection,
    recording,
    settings::{Entry, MENU_MAX_AGE, Settings},
};
use anyhow::{Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use parking_lot::Mutex;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use uuid::Uuid;

const PAGE: usize = 16;

pub(super) fn queue_text(entries: &[Entry], page: usize) -> Result<String> {
    queue_in(entries, page, Language::default())
}

pub(super) fn queue_in(entries: &[Entry], page: usize, language: Language) -> Result<String> {
    let total = entries.len().div_ceil(PAGE).max(1);
    ensure!(
        (1..=total).contains(&page),
        "Choose a queue page between 1 and {total}."
    );
    let mut lines = Vec::new();
    if total > 1 {
        lines.push(language.render(
            "Page {page} of {total}",
            &[("page", &page.to_string()), ("total", &total.to_string())],
        ));
    }
    for (i, e) in entries
        .iter()
        .enumerate()
        .skip((page - 1) * PAGE)
        .take(PAGE)
    {
        let name = if e.brawler.is_empty() {
            language.text("Current selection")
        } else {
            language.brawler(&e.brawler)
        };
        let style = if language.code() == "en" {
            &e.style
        } else {
            language.playstyle(&e.style)
        };
        lines.push(format!("{}. {name} ({style})", i + 1));
    }
    Ok(if lines.is_empty() {
        language.text("The queue is empty.").into()
    } else {
        lines.join("\n")
    })
}

#[derive(Serialize)]
pub(super) struct Timings {
    pub vision_ms: Option<f64>,
    pub decision_ms: f64,
    pub ocr_ms: Option<f64>,
    pub arrival_age_ms: i64,
    pub capture: &'static str,
    pub capture_size: [usize; 2],
    pub provider: &'static str,
    pub decoded: u64,
    pub captured: u64,
    pub used: u64,
    pub sample_time: f64,
    pub capture_started: f64,
}

#[derive(Default)]
pub(super) struct Report {
    pub latency: f64,
    pub captured_at: f64,
    pub delivery: &'static str,
    pub progress: String,
    pub timings: Option<Timings>,
    pub queue_index: Option<usize>,
    pub trophies: Option<i64>,
    pub goals: Arc<VecDeque<Goal>>,
    pub game_mode: String,
    pub matches: Option<u64>,
    pub wins: Option<u64>,
}

#[derive(Default)]
struct Live {
    current: bool,
    failed: bool,
    finished: bool,
    state: String,
    phase: Option<&'static str>,
    last_event: String,
    frame_id: u64,
    preview_id: u64,
    preview: Option<Preview>,
    report: Report,
    selection: Option<Selection>,
    confirmed: Option<String>,
    recorder: Option<recording::Status>,
}

pub(super) struct Session {
    pub serial: String,
    pub settings: Arc<Settings>,
    pub stop: Cancel,
    pub paused: Arc<AtomicBool>,
    pub restart: Arc<AtomicBool>,
    pub(super) revision: String,
    pub on_goal: Option<fn(&Goal)>,
    live: Mutex<Live>,
    events: Mutex<Option<EventWriter>>,
}

pub(super) enum Reply {
    Json(Value),
    Bytes(Arc<[u8]>),
}

impl Reply {
    pub fn json(self) -> Result<Value> {
        match self {
            Self::Json(v) => Ok(v),
            Self::Bytes(_) => bail!("Expected a session response"),
        }
    }
}

pub(super) fn valid_id(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

pub(super) fn valid_cursor(s: &str) -> bool {
    s.split_once(':').is_some_and(|(id, n)| {
        valid_id(id) && (1..=20).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())
    })
}

impl Session {
    pub fn new(serial: String, settings: Arc<Settings>) -> Self {
        Self {
            serial,
            settings,
            stop: Cancel::default(),
            paused: Arc::default(),
            restart: Arc::default(),
            revision: Uuid::new_v4().simple().to_string(),
            on_goal: None,
            live: Mutex::new(Live {
                state: "Ready".into(),
                ..Live::default()
            }),
            events: Mutex::default(),
        }
    }

    pub fn begin(&self, events: EventWriter) {
        *self.events.lock() = Some(events);
        self.notify("Connecting to Android", Some("starting"));
    }

    pub fn recording(&self, status: recording::Status) {
        self.live.lock().recorder = Some(status);
    }

    pub fn confirmed(&self, id: &str) -> bool {
        self.live.lock().confirmed.as_deref() == Some(id)
    }

    pub fn paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    pub fn notify(&self, message: &str, phase: Option<&'static str>) {
        let mut live = self.live.lock();
        live.current = false;
        live.selection = None;
        self.change(&mut live, message, phase);
    }

    pub fn publish(
        &self,
        message: &str,
        phase: &'static str,
        selection: Option<Selection>,
        picture: Picture,
        report: Report,
    ) {
        let mut live = self.live.lock();
        live.current = true;
        live.frame_id += 1;
        if !live.preview.as_ref().is_some_and(|p| p.matches(&picture)) {
            live.preview_id = live.frame_id;
            live.preview = Some(Preview::new(picture));
        }
        live.selection = selection.filter(|s| Some(&s.id) != live.confirmed.as_ref());
        live.report = report;
        self.change(&mut live, message, Some(phase));
    }

    fn change(&self, live: &mut Live, message: &str, phase: Option<&'static str>) {
        if phase.is_some() {
            live.phase = phase;
        }
        let event = if phase == Some("playing") {
            "Match in progress"
        } else {
            message
        };
        if event != "Waiting" && event != live.last_event {
            if let Some(events) = self.events.lock().as_ref() {
                events.emit(event, "info");
            }
            live.last_event.clear();
            live.last_event.push_str(event);
        }
        live.state.clear();
        live.state.push_str(message);
    }

    pub fn compress(&self) {
        let (id, preview) = {
            let live = self.live.lock();
            (live.frame_id, live.preview.clone())
        };
        if let Some(mut preview) = preview
            && preview.compress().is_ok()
        {
            let mut live = self.live.lock();
            if live.frame_id == id {
                live.preview = Some(preview);
            }
        }
    }

    pub fn finish(&self, error: Option<String>) {
        {
            let mut live = self.live.lock();
            live.current = false;
            live.selection = None;
            live.finished = true;
            self.paused.store(false, Ordering::Release);
            if let Some(error) = error {
                live.failed = true;
                live.state = error;
                if let Some(events) = self.events.lock().as_ref() {
                    events.emit(&live.state, "error");
                }
            } else if !matches!(
                live.phase,
                Some("complete" | "complete-away" | "time-limit")
            ) {
                self.change(&mut live, "Session ended", None);
            }
        }
        if let Some(events) = self.events.lock().as_mut() {
            events.close();
        }
    }

    pub fn image(&self, compact: bool) -> Result<Arc<[u8]>> {
        let preview = self.live.lock().preview.clone();
        Ok(preview
            .map(|p| p.image(compact))
            .transpose()?
            .unwrap_or_default())
    }

    pub fn status(&self, revision: Option<&str>, cursor: Option<&str>) -> Result<Value> {
        let (mut value, preview) = {
            let live = self.live.lock();
            let active = !live.finished && live.phase.is_some();
            let paused = active && self.paused();
            let stopping = active && self.stop.stopped();
            let phase = if stopping {
                Some("stopping")
            } else if paused {
                Some("paused")
            } else {
                live.phase
            };
            let receiving = active && !paused && !stopping && !live.failed && live.current;
            let info = &live.report;
            let age = live
                .preview
                .as_ref()
                .map(|_| (now() - info.captured_at).max(0.));
            let stale = receiving
                && (phase == Some("waiting-input")
                    || age.is_some_and(|a| a >= self.settings.max_frame_age.max(MENU_MAX_AGE)));
            let id = live
                .preview
                .as_ref()
                .map(|_| format!("{}:{}", self.revision, live.preview_id));
            let logs = self
                .events
                .lock()
                .as_ref()
                .map(EventWriter::diagnostics)
                .unwrap_or_default();
            let selection = live
                .selection
                .as_ref()
                .filter(|_| active && !paused && !stopping);
            let mode = if info.game_mode.is_empty() {
                &self.settings.game_mode
            } else {
                &info.game_mode
            };
            let msg = json!({
                "state": live.state,
                "active": active,
                "paused": paused,
                "phase": phase,
                "frame_live": receiving && !stale,
                "frame_stale": stale,
                "ms": age.map(|_| info.latency.round_ties_even() as i64),
                "frame_age_ms": age.map(|a| (a * 1000.).round_ties_even() as i64),
                "frame_id": live.frame_id,
                "preview_cursor": id,
                "compact_preview": true,
                "queue_revision": self.revision,
                "progress": info.progress,
                "queue_index": info.queue_index,
                "game_mode": mode,
                "trophies": info.trophies,
                "matches": info.matches,
                "wins": info.wins,
                "goals": info.goals.as_ref(),
                "selection": selection,
                "notify_goals": self.settings.notify_goals,
                "delivery": info.delivery,
                "failed": live.failed,
                "timings": info.timings,
                "log_error": logs.error,
                "log_dropped": logs.dropped,
                "recording": live.recorder.as_ref().map(recording::Status::get),
            });
            let attach = cursor.is_some() && cursor != id.as_deref();
            (msg, live.preview.clone().filter(|_| attach))
        };
        if revision != Some(self.revision.as_str()) {
            value["queue"] = serde_json::to_value(&self.settings.queue)?;
        }
        if let Some(p) = preview {
            value["image"] = STANDARD.encode(p.image(true)?).into();
        }
        Ok(value)
    }

    pub fn dispatch(&self, cmd: &str) -> Result<Reply> {
        let response = match cmd {
            "frame" | "preview" => return Ok(Reply::Bytes(self.image(cmd == "preview")?)),
            "status-text" => {
                let live = self.live.lock();
                if live.finished {
                    live.state.clone().into()
                } else if self.stop.stopped() {
                    "Stopping".into()
                } else if self.paused() {
                    "Paused".into()
                } else {
                    live.state.clone().into()
                }
            }
            "state" => self.status(None, None)?,
            "stop" => {
                self.stop.stop();
                true.into()
            }
            "pause" | "resume" | "restart-game" => {
                let live = self.live.lock();
                let active = !live.finished && live.phase.is_some();
                if cmd == "restart-game" {
                    ensure!(
                        active && !self.stop.stopped(),
                        "Start a session before restarting Brawl Stars."
                    );
                    self.restart.store(true, Ordering::Release);
                } else {
                    ensure!(active, "No active session");
                    ensure!(!self.stop.stopped(), "The session is stopping");
                    self.paused.store(cmd == "pause", Ordering::Release);
                }
                true.into()
            }
            _ if cmd.starts_with("state-preview/") => {
                let cursor = &cmd["state-preview/".len()..];
                ensure!(
                    cursor.is_empty() || valid_cursor(cursor),
                    "Invalid preview cursor"
                );
                self.status(None, Some(cursor))?
            }
            _ if cmd.starts_with("poll/") => {
                let (revision, preview) = cmd[5..]
                    .split_once('/')
                    .ok_or_else(|| anyhow::anyhow!("Invalid queue revision"))?;
                ensure!(valid_id(revision), "Invalid queue revision");
                ensure!(
                    matches!(preview, "" | "first") || valid_cursor(preview),
                    "Invalid preview cursor"
                );
                self.status(Some(revision), (!preview.is_empty()).then_some(preview))?
            }
            _ if cmd.starts_with("queue-page/") => {
                let page = cmd[11..].parse()?;
                queue_text(&self.settings.queue, page)?.into()
            }
            _ if cmd.starts_with("selection/") => {
                let id = &cmd[10..];
                ensure!(valid_id(id), "Invalid brawler confirmation");
                let mut live = self.live.lock();
                ensure!(
                    !self.paused()
                        && !self.stop.stopped()
                        && live.selection.as_ref().is_some_and(|s| s.id == id),
                    "That brawler selection is no longer waiting for confirmation"
                );
                live.confirmed = Some(id.into());
                live.selection = None;
                true.into()
            }
            _ => bail!("Unknown command"),
        };
        Ok(Reply::Json(response))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Frame;

    fn session() -> Session {
        Session::new("mock".into(), Arc::new(Settings::default()))
    }

    fn image() -> Picture {
        Picture {
            frame: Frame::bgr(64, 36, vec![120; 64 * 36 * 3]).unwrap(),
            objects: Vec::new(),
            path: Vec::new(),
            aim: None,
        }
    }

    #[test]
    fn preview_cursor_changes_only_for_new_pixels_or_drawing() -> Result<()> {
        let session = session();
        let publish = |image, captured_at| {
            session.publish(
                "Live",
                "playing",
                None,
                image,
                Report {
                    captured_at,
                    ..Default::default()
                },
            );
        };
        publish(image(), now() - 10.);
        let first = session.status(None, Some(""))?;
        assert_eq!(first["frame_stale"], true);
        assert!(first["frame_age_ms"].as_i64().unwrap() >= 10_000);
        assert!(first["image"].is_string());
        assert!(first["queue"].is_array());
        let revision = first["queue_revision"].as_str();
        let cursor = first["preview_cursor"].as_str();
        publish(image(), now());
        let repeated = session.status(revision, cursor)?;
        assert_eq!(repeated["frame_id"], 2);
        assert_eq!(repeated["preview_cursor"], first["preview_cursor"]);
        assert_eq!(repeated["frame_stale"], false);
        assert_eq!(repeated["frame_live"], true);
        assert!(repeated.get("image").is_none());
        assert!(repeated.get("queue").is_none());
        let mut annotated = image();
        annotated.path = vec![[0.1, 0.1], [0.8, 0.7]];
        publish(annotated, now());
        let next = session.status(revision, cursor)?;
        assert_ne!(next["preview_cursor"], first["preview_cursor"]);
        assert_ne!(next["image"], first["image"]);
        session.finish(None);
        let done = session.status(None, Some(""))?;
        assert_eq!(done["image"], next["image"]);
        assert_eq!(done["frame_live"], false);
        assert_eq!(done["active"], false);
        Ok(())
    }

    #[test]
    fn confirmation_matches_one_visible_selection() -> Result<()> {
        let session = session();
        let id = Uuid::new_v4().simple().to_string();
        let selection = Selection {
            id: id.clone(),
            brawler: "Bull".into(),
        };
        session.publish(
            "Confirm",
            "selection",
            Some(selection.clone()),
            image(),
            Report::default(),
        );
        let command = format!("selection/{id}");
        let other = Uuid::new_v4().simple();
        assert!(session.dispatch(&format!("selection/{other}")).is_err());
        session.dispatch("pause")?;
        assert!(session.dispatch(&command).is_err());
        session.dispatch("resume")?;
        session.dispatch(&command)?;
        assert!(session.confirmed(&id));
        assert!(session.dispatch(&command).is_err());
        session.publish(
            "Confirm",
            "selection",
            Some(selection),
            image(),
            Report::default(),
        );
        assert!(session.status(None, None)?["selection"].is_null());
        Ok(())
    }
}
