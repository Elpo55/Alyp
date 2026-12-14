use super::{
    ipc,
    status::{Reply, Session, queue_in, queue_text, valid_cursor, valid_id},
    worker::Worker,
};
use crate::{
    android::Adb,
    cancel::Cancel,
    i18n::Language,
    paths::Paths,
    settings::{Entry, Settings, brawler_key},
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::sync::Arc;

pub struct Controller {
    paths: Paths,
    session: Session,
    worker: Option<Worker>,
    pub(crate) on_goal: Option<super::GoalListener>,
}

impl Controller {
    pub fn new(paths: Paths, serial: Option<&str>, settings: Settings) -> Result<Self> {
        let name = if let Some(s) = serial.filter(|s| !s.is_empty()) {
            ensure!(
                s.len() <= 1024 && !s.chars().any(char::is_control),
                "Invalid Android device"
            );
            s.to_owned()
        } else {
            let available = Adb::new(&paths)?.devices(false, &Cancel::default())?;
            ensure!(
                available.len() == 1,
                "Select a connected ADB device. Available devices {available:?}"
            );
            available.into_iter().next().unwrap()
        };
        Ok(Self {
            paths,
            session: Session::new(name, Arc::new(settings)),
            worker: None,
            on_goal: None,
        })
    }

    pub fn serial(&self) -> &str {
        &self.session.serial
    }

    pub fn owns_session(&mut self) -> bool {
        self.worker.as_mut().is_some_and(Worker::running)
    }

    pub fn start(&mut self, settings: Option<Settings>) -> Result<()> {
        ensure!(!self.owns_session(), "A session is already running");
        if let Some(settings) = settings {
            self.session = Session::new(self.session.serial.clone(), Arc::new(settings));
        }
        self.worker = Some(Worker::spawn(&self.session, self.on_goal.clone())?);
        Ok(())
    }

    fn remote(&self, cmd: &str) -> Result<Option<Reply>> {
        let call = |name: &str| ipc::remote(&self.paths, self.serial(), name);
        match call(cmd) {
            Err(error) if error.to_string() == format!("'{cmd}'") => {
                previous_protocol(cmd, &self.session.revision, |name| {
                    call(name)?.context("The session ended")
                })
                .map(Some)
            }
            response => response,
        }
    }

    fn send(&mut self, cmd: &str) -> Result<Reply> {
        if !self.owns_session()
            && let Some(reply) = self.remote(cmd)?
        {
            return Ok(reply);
        }
        if let Some(worker) = &mut self.worker {
            return worker.request(cmd);
        }
        self.session.dispatch(cmd)
    }

    fn request(&mut self, cmd: &str) -> Result<Value> {
        self.send(cmd)?.json()
    }

    pub fn status(&mut self) -> Result<Value> {
        self.request("state")
    }
    pub(crate) fn poll(&mut self, revision: &str) -> Result<Value> {
        ensure!(valid_id(revision), "Invalid queue revision");
        self.request(&format!("poll/{revision}/"))
    }

    pub fn status_text(&mut self) -> Result<String> {
        Ok(self
            .request("status-text")?
            .as_str()
            .context("Missing session status")?
            .to_owned())
    }

    pub fn queue(
        &mut self,
        page: usize,
        pending: Option<&Settings>,
        language: Language,
    ) -> Result<String> {
        if language.code() != "en" {
            let mut current = self.status()?;
            if current["active"] == true {
                let entries: Vec<Entry> = serde_json::from_value(current["queue"].take())?;
                return queue_in(&entries, page, language);
            }
            return queue_in(
                &pending.unwrap_or(&self.session.settings).queue,
                page,
                language,
            );
        }
        let cmd = format!("queue-page/{page}");
        if self.owns_session() {
            return Ok(self
                .request(&cmd)?
                .as_str()
                .context("Missing queue")?
                .to_owned());
        }
        if let Some(reply) = self.remote(&cmd)? {
            return Ok(reply.json()?.as_str().context("Missing queue")?.to_owned());
        }
        queue_text(&pending.unwrap_or(&self.session.settings).queue, page)
    }

    pub fn snapshot(&mut self, compact: bool) -> Result<Arc<[u8]>> {
        let Reply::Bytes(data) = self.send(if compact { "preview" } else { "frame" })? else {
            bail!("No frame available")
        };
        Ok(data)
    }

    pub fn pause(&mut self, enabled: bool) -> Result<()> {
        self.request(if enabled { "pause" } else { "resume" })?;
        Ok(())
    }
    pub fn stop(&mut self) -> Result<()> {
        self.request("stop")?;
        Ok(())
    }
    pub fn restart_game(&mut self) -> Result<()> {
        self.request("restart-game")?;
        Ok(())
    }

    fn confirm(&mut self, id: &str) -> Result<()> {
        ensure!(valid_id(id), "Invalid brawler confirmation");
        self.request(&format!("selection/{id}"))?;
        Ok(())
    }

    pub fn confirm_named(&mut self, name: &str) -> Result<()> {
        let status = self.status()?;
        let expected = status["selection"]["brawler"]
            .as_str()
            .context("No brawler is waiting for confirmation in the lobby")?;
        let key = brawler_key(name);
        ensure!(
            !key.is_empty() && key == brawler_key(expected),
            "Select {expected} in the lobby and confirm that name"
        );
        self.confirm(status["selection"]["id"].as_str().unwrap_or_default())
    }

    fn completed(&mut self) -> Result<Value> {
        if self.owns_session() {
            return Ok(Value::Null);
        }
        let Some(worker) = self.worker.as_mut() else {
            return Ok(json!({}));
        };
        let status = worker.request("state-preview/")?.json()?;
        Ok(json!({"serial":self.serial(),"status":status}))
    }

    fn state(&mut self, data: &Value, allow_poll: bool) -> Result<Value> {
        let preview = data["preview"] == true;
        let cursor = match &data["cursor"] {
            Value::Null => None,
            Value::String(s) if valid_cursor(s) => Some(s.as_str()),
            _ if !preview => None,
            _ => bail!("Invalid preview cursor"),
        };
        if allow_poll && !data["queue_revision"].is_null() {
            let revision = data["queue_revision"]
                .as_str()
                .filter(|s| valid_id(s))
                .context("Invalid queue revision")?;
            let preview = if preview {
                cursor.unwrap_or("first")
            } else {
                ""
            };
            return self.request(&format!("poll/{revision}/{preview}"));
        }
        if preview && data.get("cursor").is_some() {
            return self.request(&format!("state-preview/{}", cursor.unwrap_or_default()));
        }
        let mut status = self.status()?;
        if preview && status["frame_id"] != data["frame"] && !status["ms"].is_null() {
            let image = self.snapshot(status["compact_preview"] == true)?;
            if !image.is_empty() {
                status["image"] = STANDARD.encode(image).into();
            }
        }
        Ok(status)
    }
}

fn previous_protocol(
    cmd: &str,
    revision: &str,
    call: impl Fn(&str) -> Result<Reply>,
) -> Result<Reply> {
    let cursor = match cmd {
        "status-text" => return Ok(Reply::Json(call("state")?.json()?["state"].take())),
        _ if cmd.starts_with("queue-page/") => {
            let state = call("state")?.json()?;
            let rows = state["queue"].as_array().context("Missing session queue")?;
            let queue: Vec<_> = rows
                .iter()
                .map(|row| Entry {
                    brawler: row["brawler"].as_str().unwrap_or_default().into(),
                    style: row["style"].as_str().unwrap_or("balanced").into(),
                    ..Entry::default()
                })
                .collect();
            return Ok(Reply::Json(queue_text(&queue, cmd[11..].parse()?)?.into()));
        }
        _ if cmd.starts_with("poll/") => {
            let (_, cursor) = cmd[5..].split_once('/').context("Missing queue revision")?;
            if cursor.is_empty() {
                return call("state");
            }
            cursor
        }
        _ if cmd.starts_with("state-preview/") => &cmd["state-preview/".len()..],
        _ => bail!("Unknown session command"),
    };
    let mut state = call("state")?.json()?;
    if let Some(frame) = state["frame_id"]
        .as_u64()
        .filter(|_| !state["ms"].is_null())
    {
        let next = format!("{revision}:{frame}");
        if cursor != next {
            let image = if state["compact_preview"] == true {
                "preview"
            } else {
                "frame"
            };
            if let Reply::Bytes(data) = call(image)?
                && !data.is_empty()
            {
                state["image"] = STANDARD.encode(data).into();
            }
        }
        state["preview_cursor"] = next.into();
    } else {
        state["preview_cursor"] = Value::Null;
    }
    Ok(Reply::Json(state))
}

#[derive(Default)]
pub(crate) struct Sessions {
    pub on_goal: Option<super::GoalListener>,
    control: Option<Controller>,
    closed: bool,
}

impl Sessions {
    pub fn close(&mut self) {
        self.closed = true;
        self.control = None;
    }

    pub fn dispatch(&mut self, paths: &Paths, cmd: &str, data: &Value) -> Result<Value> {
        ensure!(!self.closed, "This controller is closed.");
        let serial = data["serial"].as_str().filter(|s| !s.is_empty());
        match cmd {
            "completedSession" => {
                return self
                    .control
                    .as_mut()
                    .map_or_else(|| Ok(json!({})), Controller::completed);
            }
            "start" => {
                ensure!(
                    data["observe"].is_null() || data["observe"] == false,
                    "Observation mode has been removed."
                );
                let settings =
                    Settings::parse(data["profile"].as_str().context("Missing profile")?)?;
                if let Some(control) = &mut self.control
                    && (control.owns_session()
                        || (serial.is_none() || serial == Some(control.serial()))
                            && control.status()?["active"] == true)
                {
                    bail!("A session is already running");
                }
                let mut control = Controller::new(paths.clone(), serial, settings)?;
                control.on_goal = self.on_goal.clone();
                if control.status()?["active"] != true {
                    control.start(None)?;
                }
                self.control = Some(control);
            }
            "state"
                if serial.is_some()
                    && self
                        .control
                        .as_mut()
                        .is_none_or(|c| serial != Some(c.serial()) && !c.owns_session()) =>
            {
                self.control = Some(Controller::new(paths.clone(), serial, Settings::default())?);
            }
            _ => (),
        }
        let control = self.control.as_mut().context("No open session")?;
        match cmd {
            "state" | "start" => (),
            "pause" => control.pause(data["enabled"].as_bool().context("Missing pause state")?)?,
            "confirmSelection" => control.confirm(data["id"].as_str().unwrap_or_default())?,
            "stop" => control.stop()?,
            _ => bail!("Unknown command"),
        }
        control.state(data, cmd == "state")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn older_desktops_can_share_the_queue_and_preview_without_resending_images() -> Result<()> {
        let revision = "1234567890abcdef1234567890abcdef";
        let shots = Cell::new(0);
        let request = |cmd: &str| {
            previous_protocol(cmd, revision, |cmd| match cmd {
                "state" => Ok(Reply::Json(json!({
                    "ms": 4,
                    "frame_id": 12,
                    "compact_preview": true,
                    "state": "Paused",
                    "queue": [{"brawler": "Bull", "style": "support", "legacy": true}],
                }))),
                "preview" => {
                    shots.set(shots.get() + 1);
                    Ok(Reply::Bytes(Arc::from(&b"jpeg"[..])))
                }
                _ => bail!("Unexpected command"),
            })?
            .json()
        };
        assert_eq!(request("status-text")?, "Paused");
        assert_eq!(request("queue-page/1")?, "1. Bull (support)");
        assert!(request("queue-page/2").is_err());
        assert!(request("stop").is_err());
        assert_eq!(shots.get(), 0);
        let first = request("state-preview/")?;
        assert_eq!(first["image"], "anBlZw==");
        let cursor = first["preview_cursor"].as_str().unwrap();
        assert!(valid_cursor(cursor));
        let next = request(&format!("poll/{revision}/{cursor}"))?;
        assert_eq!(next["preview_cursor"], cursor);
        assert!(next.get("image").is_none());
        assert_eq!(shots.get(), 1);
        Ok(())
    }

    #[test]
    fn retired_observation_requests_never_activate_input() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut sessions = Sessions::default();
        let data = json!({"observe":true,"serial":"virtual","profile":""});
        let err = sessions
            .dispatch(&Paths::isolated(temp.path()), "start", &data)
            .unwrap_err();
        assert!(err.to_string().contains("Observation"));
        assert!(sessions.control.is_none());
        Ok(())
    }
}
