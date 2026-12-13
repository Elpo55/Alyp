use super::Profile;
use crate::{session::Controller, settings::Settings};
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

pub(super) const NAMES: [&str; 9] = [
    "start", "pause", "resume", "stop", "status", "image", "queue", "confirm", "restart",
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

fn problem(error: anyhow::Error) -> String {
    if error.is::<rusqlite::Error>() {
        "Alyp could not access local session storage. Check disk space and folder permissions."
            .to_owned()
    } else if error.is::<std::io::Error>() {
        "Alyp could not access a local file or device. Open Logs in Alyp for details.".to_owned()
    } else {
        error.to_string()
    }
}

fn startup(serial: &str, status: &Value, revision: &str) -> Option<String> {
    if status["queue_revision"] != revision {
        return Some(format!("Alyp on {serial}\nSession ended"));
    }
    if status["active"] == true
        && status["frame_id"] == 0
        && !matches!(
            status["phase"].as_str(),
            Some("waiting-game" | "paused" | "stopping")
        )
    {
        return None;
    }
    let prefix = if status["failed"] == true {
        "Could not start Alyp on"
    } else {
        "Alyp on"
    };
    let state = status["state"].as_str().unwrap_or("Session ended");
    Some(format!("{prefix} {serial}\n{state}"))
}

#[derive(Clone)]
pub(super) struct Control {
    controller: Arc<Mutex<Option<Controller>>>,
    profile: Option<Profile>,
    stop: Arc<AtomicBool>,
    pub serial: String,
}

impl Control {
    pub fn new(controller: Controller, profile: Option<Profile>, stop: Arc<AtomicBool>) -> Self {
        let serial = controller.serial().to_owned();
        Self {
            controller: Arc::new(Mutex::new(Some(controller))),
            profile,
            stop,
            serial,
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
            let text = match action {
                Action::Start => {
                    controller.start(self.settings()?)?;
                    let status = controller.status()?;
                    let revision = status["queue_revision"]
                        .as_str()
                        .context("Missing queue revision")?;
                    if let Some(message) = startup(&self.serial, &status, revision) {
                        message
                    } else {
                        return Ok(Message {
                            text: format!("Starting Alyp on {}…", self.serial),
                            starting: Some(revision.to_owned()),
                            photo: None,
                        });
                    }
                }
                Action::Image => {
                    let bytes = controller.snapshot(false)?;
                    if bytes.is_empty() {
                        "No image available.".into()
                    } else {
                        return Ok(Message {
                            photo: Some(bytes),
                            ..Message::default()
                        });
                    }
                }
                Action::Queue(page) => {
                    let settings = self.settings()?;
                    controller.queue(page, settings.as_ref())?
                }
                Action::Confirm(name) => {
                    controller.confirm_named(&name)?;
                    "Brawler confirmed.".into()
                }
                Action::Restart => {
                    controller.restart_game()?;
                    "Game restart requested. The queue will resume from the lobby.".into()
                }
                Action::Status => controller.status_text()?,
                Action::Pause(enabled) => {
                    controller.pause(enabled)?;
                    controller.status_text()?
                }
                Action::Stop => {
                    controller.stop()?;
                    controller.status_text()?
                }
            };
            Ok(Message::new(text))
        })
    }

    pub async fn command(&self, action: Action) -> Message {
        let control = self.clone();
        match tokio::task::spawn_blocking(move || control.execute(action)).await {
            Ok(Ok(reply)) => reply,
            Ok(Err(e)) => Message::new(problem(e)),
            Err(_) => Message::new("The command could not be completed."),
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
                    if let Some(result) = startup(&self.serial, &status, &revision) {
                        return result;
                    }
                }
                Ok(Err(e)) => return problem(e),
                Err(_) => return "Could not read the session status.".into(),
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
            let mut message = Message::new(state);
            if let Some(progress) = status["progress"].as_str().filter(|s| !s.is_empty()) {
                message.text.push('\n');
                message.text.push_str(progress);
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
