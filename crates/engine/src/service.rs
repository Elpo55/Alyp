use crate::{cancel::Cancel, files, paths::Paths};
use anyhow::{Result, bail, ensure};
use parking_lot::{Mutex, RwLock};
use serde::Serialize;
use serde_json::{Value, json};
use std::io::{BufRead, Read, Write};
use std::sync::Arc;

const MAX_REQUEST: usize = 16 << 20;

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum Response {
    Ok(Value),
    Error(String),
}

pub struct Service {
    pub paths: Paths,
    pub language: crate::i18n::Locale,
    shutdown: Cancel,
    benchmark: crate::diagnostics::Benchmark,
    history: crate::history::History,
    profile: Arc<RwLock<Arc<str>>>,
    sessions: Mutex<crate::session::Sessions>,
    bots: Mutex<crate::bots::Bots>,
}

impl Service {
    pub fn new(paths: Paths) -> Self {
        let language = crate::i18n::Locale::default();
        Self {
            history: crate::history::History::new(paths.history.clone(), language.clone()),
            language,
            paths,
            shutdown: Cancel::default(),
            benchmark: Default::default(),
            profile: Arc::new(RwLock::new(Arc::from(""))),
            sessions: Mutex::default(),
            bots: Mutex::default(),
        }
    }

    pub fn with_goal_listener(mut self, notify: impl Fn(&Value) + Send + Sync + 'static) -> Self {
        let listener: crate::session::GoalListener = Arc::new(notify);
        self.sessions.get_mut().on_goal = Some(listener.clone());
        self.bots.get_mut().on_goal = Some(listener);
        self
    }

    pub fn update_profile(&self, profile: &str) {
        *self.profile.write() = Arc::from(profile);
    }

    pub fn close(&self) {
        self.shutdown.stop();
        self.bots.lock().close();
        self.sessions.lock().close();
    }

    pub fn dispatch(&self, cmd: &str, data: &Value) -> Result<Value> {
        self.shutdown.check()?;
        ensure!(data.is_object(), "Invalid request");
        match cmd {
            "bots" | "botStart" | "botStop" => {
                self.bots
                    .lock()
                    .request(&self.paths, cmd, data, &self.profile, &self.language)
            }
            "completedSession" if !self.bots.lock().idle() => Ok(Value::Null),
            "start" | "pause" | "stop" | "confirmSelection" | "state" | "completedSession" => {
                let mut sessions = self.sessions.lock();
                if cmd == "start" {
                    self.benchmark.stop(None);
                }
                sessions.dispatch(&self.paths, cmd, data)
            }
            "deviceBenchmark" => self.benchmark.run(data, &self.shutdown, || {
                let state = self.sessions.lock().dispatch(&self.paths, "state", data)?;
                ensure!(
                    state["active"] != true,
                    "Stop the session before benchmarking."
                );
                Ok(())
            }),
            "cancelBenchmark" => {
                let id = data["id"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("Missing benchmark ID"))?;
                self.benchmark.stop(Some(id));
                Ok(Value::Null)
            }
            "inferenceDevices" => crate::runtime::available(&self.shutdown),
            "devices" | "connect" => {
                let adb = crate::android::Adb::new(&self.paths)?;
                let cancel = &self.shutdown;
                let preferred = data["serial"].as_str().unwrap_or_default();
                let states = if cmd == "connect" {
                    let address = data["address"].as_str().unwrap_or_default();
                    let (_, states) = adb.connect(address, cancel)?;
                    adb.choices(states, address, cancel)?
                } else if data["discover"] == false {
                    adb.choices(adb.states(2, cancel)?, preferred, cancel)?
                } else {
                    adb.discover(preferred, data["background"] != true, cancel)?
                };
                Ok(serde_json::to_value(states)?)
            }
            "historyPage" | "events" | "trophyHistory" | "exportHistory" | "exportLogs"
            | "importPylaHistory" => self.history.request(cmd, data),
            "importPylaStyle" => crate::strategy::import(std::path::Path::new(
                data["path"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("Missing playstyle path"))?,
            )),
            "importPylaQueue" => crate::settings::import_pyla_queue(std::path::Path::new(
                data["path"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("Missing queue path"))?,
            )),
            "save" | "calibrate" => {
                let mut settings = crate::settings::Settings::parse(
                    data["profile"]
                        .as_str()
                        .ok_or_else(|| anyhow::anyhow!("Missing profile"))?,
                )?;
                if cmd == "calibrate" {
                    settings.calibrate(&data["points"])?;
                }
                Ok(settings
                    .save(data["path"].as_str().map(std::path::Path::new))?
                    .into())
            }
            "dataDirectory" => Ok(json!(files::folder(&self.paths.history)?)),
            "recordingsDirectory" => Ok(json!(files::folder(&self.paths.recordings())?)),
            "botProfile" => {
                self.update_profile(data["profile"].as_str().unwrap_or_default());
                Ok(true.into())
            }
            _ => bail!("Unknown command"),
        }
    }

    fn request(&self, line: &[u8]) -> Result<Value> {
        let request: Value = serde_json::from_slice(line)?;
        self.dispatch(request["cmd"].as_str().unwrap_or_default(), &request)
    }

    pub fn serve(&self, mut input: impl BufRead, mut output: impl Write) -> Result<()> {
        let mut line = Vec::new();
        loop {
            line.clear();
            let size = input
                .by_ref()
                .take(MAX_REQUEST as u64 + 2)
                .read_until(b'\n', &mut line)?;
            if size == 0 {
                return Ok(());
            }
            let content = line.strip_suffix(b"\n").unwrap_or(&line);
            let content = content.strip_suffix(b"\r").unwrap_or(content);
            let response = if content.len() > MAX_REQUEST {
                if !line.ends_with(b"\n") {
                    input.skip_until(b'\n')?;
                }
                Response::Error("Request too large".to_owned())
            } else {
                match self.request(content) {
                    Ok(value) => Response::Ok(value),
                    Err(error) => Response::Error(error.to_string()),
                }
            };
            if line.capacity() > 1024 * 1024 {
                line = Vec::new();
            }
            serde_json::to_writer(&mut output, &response)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Read};

    #[test]
    fn oversized_and_malformed_commands_do_not_desynchronize_the_stream() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let service = Service::new(Paths {
            root: root.into(),
            workspace: root.join("workspace"),
            history: root.join("history"),
        });
        let input = std::io::repeat(b'x')
            .take(MAX_REQUEST as u64 + 256)
            .chain(Cursor::new(b"\n{invalid}\n{\"cmd\":\"botProfile\"}\r\n"));
        let mut output = Vec::new();
        service.serve(std::io::BufReader::new(input), &mut output)?;
        let rows = serde_json::Deserializer::from_slice(&output)
            .into_iter::<Value>()
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0], json!({"error":"Request too large"}));
        assert!(rows[1]["error"].is_string());
        assert_eq!(rows[2], json!({"ok":true}));
        Ok(())
    }
}
