use super::{
    GoalListener,
    ipc::Server,
    runner,
    status::{Reply, Session},
};
use crate::{
    cancel::Cancelled,
    child::{self, Lines},
    history::{events::EventWriter, matches::Goal},
    paths::Paths,
    settings::Settings,
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use parking_lot::Mutex;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    io::{self, Write},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

const STARTUP: Duration = Duration::from_secs(12);
const REPLY: Duration = Duration::from_secs(6);
const LIMIT: u64 = 96 << 20;

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum Message<'a> {
    Started(Value),
    Goal(&'a Goal),
    Ok(Value),
    Bytes(String),
    Error(String),
    #[serde(untagged)]
    Finished {
        ended: Value,
        frame: Option<String>,
    },
}

fn send(value: Message<'_>) -> Result<()> {
    let mut output = io::stdout().lock();
    let mut data = serde_json::to_vec(&value)?;
    data.push(b'\n');
    output.write_all(&data)?;
    output.flush()?;
    Ok(())
}

fn start_session(paths: &Paths) -> Result<(Arc<Session>, Server)> {
    let mut request = child::receive(16 << 20)?;
    let serial = request["serial"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control))
        .context("Invalid Android device")?
        .to_owned();
    let settings = Arc::new(Settings::from_value(request["settings"].take())?);
    let mut session = Session::new(serial.clone(), settings);
    if session.settings.notify_goals && request["goal_events"] == true {
        session.on_goal = Some(|goal| {
            let _ = send(Message::Goal(goal));
        });
    }
    let session = Arc::new(session);
    let server = Server::start(paths, session.clone())?;
    session.begin(EventWriter::new(paths.history.clone(), serial)?);
    Ok((session, server))
}

fn commands(session: &Session, closed: &Mutex<bool>) -> Result<()> {
    loop {
        let request = child::receive(4096)?;
        let cmd = request.as_str().context("Expected session command")?;
        let response = match session.dispatch(cmd) {
            Ok(Reply::Json(v)) => Message::Ok(v),
            Ok(Reply::Bytes(data)) => Message::Bytes(STANDARD.encode(data)),
            Err(e) => Message::Error(e.to_string()),
        };
        let closed = closed.lock();
        if *closed {
            return Ok(());
        }
        send(response)?;
    }
}

pub fn run_worker(paths: &Paths) -> Result<()> {
    let (session, server) = match start_session(paths) {
        Ok(value) => value,
        Err(e) => return send(Message::Error(e.to_string())),
    };
    let closed = Arc::new(Mutex::new(false));
    let handle = session.clone();
    let done = closed.clone();
    thread::Builder::new()
        .name("desktop-control".into())
        .spawn(move || {
            if commands(&handle, &done).is_err() {
                handle.stop.stop();
            }
        })?;
    send(Message::Started(session.status(None, None)?))?;
    let error = runner::run(paths, &session)
        .err()
        .filter(|e| !e.is::<Cancelled>() || !session.stop.stopped())
        .map(|e| e.to_string());
    *closed.lock() = true;
    session.finish(error);
    let status = session
        .status(Some(&session.revision), Some(""))
        .or_else(|_| session.status(Some(&session.revision), None))?;
    let frame = session
        .image(false)
        .ok()
        .filter(|b| !b.is_empty())
        .map(|b| STANDARD.encode(b));
    let frame = frame.filter(|data| Some(data.as_str()) != status["image"].as_str());
    drop(server);
    send(Message::Finished {
        ended: status,
        frame,
    })
}

pub(super) struct Worker {
    lines: Option<Lines>,
    last: Value,
    queue: Value,
    finished: Option<Instant>,
    image: Option<Value>,
    full: Option<Value>,
}

fn forward(message: &Value, listener: Option<&GoalListener>) -> bool {
    let Some(goal) = message.get("goal") else {
        return true;
    };
    if let Some(notify) = listener {
        notify(goal);
    }
    false
}

impl Worker {
    pub fn spawn(session: &Session, listener: Option<GoalListener>) -> Result<Self> {
        let mut cmd = child::command(std::env::current_exe()?);
        let listener = listener.filter(|_| session.settings.notify_goals);
        let goal_events = listener.is_some();
        let mut lines = Lines::spawn_filtered(cmd.arg("session-worker"), LIMIT, move |message| {
            forward(message, listener.as_ref())
        })?;
        lines.send(json!({
            "serial":session.serial,
            "settings":session.settings.as_ref(),
            "goal_events":goal_events
        }))?;
        let mut ready = lines.recv(STARTUP)?;
        if let Some(message) = ready["error"].as_str() {
            bail!("{message}");
        }
        let mut last = ready["started"].take();
        ensure!(last["active"] == true, "Could not start the session");
        let queue = last
            .as_object_mut()
            .unwrap()
            .remove("queue")
            .context("Missing session queue")?;
        Ok(Self {
            lines: Some(lines),
            last,
            queue,
            finished: None,
            image: None,
            full: None,
        })
    }

    fn retire(&mut self, reply: Result<Value>) {
        if let Some(mut lines) = self.lines.take() {
            lines.close(Duration::from_millis(300));
        }
        self.finished = Some(Instant::now());
        match reply {
            Ok(mut msg) if msg["ended"].is_object() => {
                self.last = msg["ended"].take();
                self.image = self.last.as_object_mut().unwrap().remove("image");
                self.full = msg
                    .as_object_mut()
                    .unwrap()
                    .remove("frame")
                    .filter(|v| v.is_string());
            }
            error => {
                let message = error.err().map_or_else(
                    || "The session stopped unexpectedly".into(),
                    |e| e.to_string(),
                );
                for field in ["active", "paused", "frame_live", "frame_stale"] {
                    self.last[field] = false.into();
                }
                self.last["state"] = message.into();
                self.last["failed"] = true.into();
                self.last["selection"] = Value::Null;
                self.last["phase"] = Value::Null;
            }
        }
    }

    pub fn running(&mut self) -> bool {
        if let Some(lines) = self.lines.as_mut() {
            match lines.poll(Duration::ZERO) {
                Ok(None) => return true,
                Ok(Some(msg)) => self.retire(Ok(msg)),
                Err(e) => self.retire(Err(e)),
            }
        }
        false
    }

    pub fn request(&mut self, cmd: &str) -> Result<Reply> {
        if let Some(lines) = self.lines.as_mut() {
            let _ = lines.send(cmd);
            match lines.recv(REPLY) {
                Ok(mut msg) if msg.get("ok").is_some() => {
                    let value = msg["ok"].take();
                    if let Some(status) = value.as_object().filter(|v| v.contains_key("active")) {
                        self.last = Value::Object(
                            status
                                .iter()
                                .filter(|(k, _)| !matches!(k.as_str(), "image" | "queue"))
                                .map(|(k, v)| (k.clone(), v.clone()))
                                .collect(),
                        );
                    }
                    return Ok(Reply::Json(value));
                }
                Ok(msg) if msg["bytes"].is_string() => {
                    return Ok(Reply::Bytes(
                        STANDARD.decode(msg["bytes"].as_str().unwrap())?.into(),
                    ));
                }
                Ok(msg) if msg["error"].is_string() => bail!("{}", msg["error"].as_str().unwrap()),
                other => self.retire(other),
            }
        }
        self.finished_reply(cmd)
    }

    fn finished_reply(&self, cmd: &str) -> Result<Reply> {
        let value = match cmd {
            "frame" | "preview" => {
                let image = if cmd == "frame" {
                    self.full.as_ref().or(self.image.as_ref())
                } else {
                    self.image.as_ref()
                };
                let bytes = image
                    .and_then(Value::as_str)
                    .map(|s| STANDARD.decode(s))
                    .transpose()?
                    .unwrap_or_default();
                return Ok(Reply::Bytes(bytes.into()));
            }
            "status-text" => self.last["state"].clone(),
            "stop" => true.into(),
            "pause" | "resume" => bail!("No active session"),
            "restart-game" => bail!("Start a session before restarting Brawl Stars."),
            _ if cmd.starts_with("selection/") => {
                bail!("That brawler selection is no longer waiting for confirmation")
            }
            _ => {
                let (rev, preview) = if let Some(token) = cmd.strip_prefix("poll/") {
                    token.split_once('/').context("Invalid queue revision")?
                } else {
                    ("", cmd.strip_prefix("state-preview/").unwrap_or_default())
                };
                let mut value = self.last.clone();
                if value["queue_revision"] != rev {
                    value["queue"] = self.queue.clone();
                }
                if let Some(age) = value["frame_age_ms"].as_u64()
                    && let Some(stop) = self.finished
                {
                    value["frame_age_ms"] =
                        age.saturating_add(stop.elapsed().as_millis() as u64).into();
                }
                if (!preview.is_empty() || cmd == "state-preview/")
                    && self.last["preview_cursor"] != preview
                    && let Some(image) = &self.image
                {
                    value["image"] = image.clone();
                }
                value
            }
        };
        Ok(Reply::Json(value))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(lines) = self.lines.as_mut() {
            let _ = lines.send("stop");
            lines.close(REPLY);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goal_events_do_not_consume_command_replies() -> Result<()> {
        let (sender, inbox) = std::sync::mpsc::channel();
        let listener: GoalListener = Arc::new(move |goal| {
            sender.send(goal.clone()).unwrap();
        });
        let goal = Goal {
            id: "run:1".into(),
            brawler: "Colt".into(),
            metric: "trophies",
            target: 1000,
        };
        let event = serde_json::to_value(Message::Goal(&goal))?;
        let reply = serde_json::to_value(Message::Ok(json!({"goals": [&goal]})))?;
        assert!(!forward(&event, None));
        assert!(inbox.try_recv().is_err());
        assert!(!forward(&event, Some(&listener)));
        assert!(forward(&reply, Some(&listener)));
        assert_eq!(inbox.try_recv()?, serde_json::to_value(&goal)?);
        assert!(inbox.try_recv().is_err());
        Ok(())
    }
}
