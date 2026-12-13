mod reader;
mod writer;

use crate::{android::Device, cancel::now, frame::Frame, paths::Paths, settings::Settings};
use anyhow::Result;
use chrono::Utc;
use parking_lot::Mutex;
pub use reader::Recording;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    mpsc::{self, SyncSender, TrySendError},
};
use std::thread;
use uuid::Uuid;

const MAX_FILES: usize = 200_000;
const MAX_JSON: u64 = 1024 * 1024;
const MAX_IMAGE: u64 = 128 * 1024 * 1024;

#[derive(Default)]
struct State {
    file: String,
    active: bool,
    saved: bool,
    limit_kind: Option<&'static str>,
    frames_written: u64,
    error: Option<String>,
    dropped: u64,
    skipped: u64,
    bytes: u64,
    frames_pending: u32,
    next_frame: f64,
}

impl State {
    fn summary(&self) -> Value {
        json!({"dropped_events":self.dropped,"skipped_frames":self.skipped,"limit_reached":self.limit_kind.is_some(),
            "limit_kind":self.limit_kind,"frames_written":self.frames_written})
    }
}

#[derive(Clone)]
pub struct Status(Arc<Mutex<State>>);
impl Status {
    pub fn get(&self) -> Value {
        let s = self.0.lock();
        json!({"file":s.file,"active":s.active,"saved":s.saved,"limit_reached":s.limit_kind.is_some(),
            "limit_kind":s.limit_kind,"frames_written":s.frames_written,"error":s.error,"dropped":s.dropped,
            "skipped_frames":s.skipped,"bytes":s.bytes})
    }
}

struct Sample {
    event: Value,
    frame: Option<Frame>,
}

struct Channel {
    status: Status,
    tx: SyncSender<Sample>,
    step: f64,
}

impl Channel {
    fn submit(&self, event: Value, image: Option<&Frame>) {
        let mut state = self.status.0.lock();
        if !state.active || state.limit_kind.is_some() {
            return;
        }
        let stamp = event["time"].as_f64().unwrap_or_default();
        let frame = if let Some(frame) = image
            && stamp >= state.next_frame
        {
            state.next_frame = stamp + self.step;
            if state.frames_pending < 2 {
                Some(frame.clone())
            } else {
                state.skipped += 1;
                None
            }
        } else {
            None
        };
        let sampled = frame.is_some();
        match self.tx.try_send(Sample { event, frame }) {
            Ok(()) => state.frames_pending += u32::from(sampled),
            Err(TrySendError::Full(_)) => {
                state.dropped += 1;
                state.skipped += u64::from(sampled);
            }
            Err(TrySendError::Disconnected(_)) => {}
        }
    }
}

pub struct Recorder {
    channel: Arc<Channel>,
    task: Option<thread::JoinHandle<()>>,
}

impl Recorder {
    pub fn new(paths: &Paths, device: &mut Device, settings: Arc<Settings>) -> Result<Self> {
        let stamp = Utc::now().format("%Y%m%dT%H%M%S.%6fZ");
        let file = format!("trace-{stamp}-{}.zip", Uuid::new_v4().simple());
        let start = now();
        let status = Status(Arc::new(Mutex::new(State {
            file,
            active: true,
            next_frame: start,
            ..State::default()
        })));
        let (tx, rx) = mpsc::sync_channel(32);
        let channel = Arc::new(Channel {
            status: status.clone(),
            tx,
            step: 1. / settings.record_fps as f64,
        });
        let folder = paths.recordings();
        let task = thread::Builder::new()
            .name("diagnostic-recording".into())
            .spawn(move || {
                let result = writer::write(&folder, &settings, start, rx, &status);
                let mut s = status.0.lock();
                s.active = false;
                if let Err(e) = result {
                    s.error = Some(e.to_string());
                }
            })?;
        let inputs = Arc::downgrade(&channel);
        device.observer = Some(Arc::new(move |backend, command| {
            if let Some(inputs) = inputs.upgrade() {
                inputs.submit(
                    json!({
                        "type": "input",
                        "time": now(),
                        "backend": backend,
                        "command": command,
                        "status": "submitted",
                    }),
                    None,
                );
            }
        }));
        Ok(Self {
            channel,
            task: Some(task),
        })
    }

    pub fn status(&self) -> Status {
        self.channel.status.clone()
    }
    pub fn submit(&self, event: Value, image: Option<&Frame>) {
        self.channel.submit(event, image);
    }
    pub fn accepting(&self) -> bool {
        let s = self.channel.status.0.lock();
        s.active && s.limit_kind.is_none()
    }

    pub fn close(&mut self, error: Option<&str>) {
        if let Some(task) = self.task.take() {
            let message = error.map(|s| s.chars().take(4000).collect::<String>());
            let event = json!({"type":"end","time":now(),"error":message});
            let _ = self.channel.tx.send(Sample { event, frame: None });
            if task.join().is_err() {
                let mut s = self.channel.status.0.lock();
                s.active = false;
                s.error = Some("The recording stopped unexpectedly.".into());
            }
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.close(None);
    }
}

#[cfg(test)]
mod tests;
