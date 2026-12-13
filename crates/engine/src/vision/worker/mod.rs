mod memory;
#[cfg(test)]
mod tests;

use super::{
    inference::{Inference, Models, Native, Poses},
    model::{Input, MAP, Options, POSE},
    terrain::Terrain,
};
use crate::{
    cancel::Cancel,
    child::{self, Lines},
    frame::Rect,
    paths::Paths,
    runtime::{Provider, Runtime},
    settings::Settings,
};
use anyhow::{Context, Result, bail, ensure};
use memory::Buffer;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;

const LOADING: Duration = Duration::from_secs(40);
const INFERENCE: Duration = Duration::from_secs(4);

#[derive(Clone)]
pub(super) struct Launch {
    executable: PathBuf,
    cancel: Cancel,
}

impl Launch {
    pub fn new(cancel: &Cancel) -> Result<Self> {
        Ok(Self {
            executable: std::env::current_exe()?,
            cancel: cancel.clone(),
        })
    }
}

#[derive(Debug)]
pub(super) struct Disconnected;

impl std::fmt::Display for Disconnected {
    fn fmt(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result {
        out.write_str("The inference process stopped responding")
    }
}

impl std::error::Error for Disconnected {}

#[derive(Serialize, Deserialize)]
struct Setup {
    buffer: String,
    provider: String,
    threads: usize,
    half: bool,
    graph: bool,
    low_memory: bool,
}

#[derive(Serialize, Deserialize)]
enum Command {
    Prepare,
    Pose {
        view: Rect,
        threshold: f32,
        battle_only: bool,
        paired: bool,
    },
    Terrain {
        view: Rect,
    },
    Release {
        unload: bool,
    },
}

pub(super) struct Remote {
    lines: Lines,
    buffer: Buffer,
    cancel: Cancel,
    models: Models,
    warmed: bool,
    mapped: bool,
    failed: bool,
}

impl Remote {
    pub fn start(options: &Options, launch: &Launch) -> Result<Self> {
        launch.cancel.check()?;
        let id = Uuid::new_v4();
        let buffer = Buffer::open(id, true)?;
        let cmd = &mut child::command(&launch.executable);
        let lines = Lines::spawn(cmd.arg("inference-worker"), 4 << 20)?;
        let mut remote = Self {
            lines,
            buffer,
            cancel: launch.cancel.clone(),
            models: Models::default(),
            warmed: false,
            mapped: false,
            failed: false,
        };
        remote.call(
            Setup {
                buffer: id.to_string(),
                provider: options.provider.id().into(),
                threads: options.threads,
                half: options.half,
                graph: options.graph,
                low_memory: options.low_memory,
            },
            LOADING,
        )?;
        ensure!(!remote.models.entities.is_empty(), "Missing entity model");
        Ok(remote)
    }

    fn call(&mut self, command: impl Serialize, limit: Duration) -> Result<Value> {
        self.cancel.check()?;
        ensure!(!self.failed, Disconnected);
        self.lines.send(command).context(Disconnected)?;
        let started = Instant::now();
        loop {
            let time = limit.checked_sub(started.elapsed()).context(Disconnected)?;
            self.cancel.check()?;
            if let Some(mut reply) = self
                .lines
                .poll(time.min(Duration::from_millis(75)))
                .context(Disconnected)?
            {
                if let Some(message) = reply["error"].as_str() {
                    bail!("{message}");
                }
                if let Some(models) = reply.get_mut("models") {
                    self.models = serde_json::from_value(models.take())?;
                }
                return Ok(reply["result"].take());
            }
        }
    }
}

impl Inference for Remote {
    fn models(&self) -> &Models {
        &self.models
    }

    fn prepare(&mut self) -> Result<()> {
        if self.models.terrain.is_none() {
            self.call(Command::Prepare, LOADING)?;
        }
        Ok(())
    }

    fn release(&mut self, unload: bool) {
        if self.mapped || unload {
            self.failed = self.call(Command::Release { unload }, INFERENCE).is_err();
            self.mapped = false;
        }
    }

    fn pose(
        &mut self,
        [image, _]: [&Input; 2],
        threshold: f32,
        battle_only: bool,
        paired: bool,
    ) -> Result<Poses> {
        self.buffer.send(&image.bytes)?;
        let command = Command::Pose {
            view: image.view,
            threshold,
            battle_only,
            paired,
        };
        let limit = if self.warmed && self.models.terrain.is_some() {
            INFERENCE
        } else {
            LOADING
        };
        let response = self.call(command, limit)?;
        let result: Poses = serde_json::from_value(response)?;
        ensure!(
            result.tracked <= result.objects.len(),
            "Invalid detection count"
        );
        self.warmed = true;
        Ok(result)
    }

    fn terrain(&mut self, image: &Input) -> Result<Terrain> {
        self.buffer.send(&image.bytes)?;
        let view = image.view;
        self.call(
            Command::Terrain { view },
            if self.mapped { INFERENCE } else { LOADING },
        )?;
        let mut data = vec![0; view.w * view.h];
        self.buffer.receive(&mut data)?;
        self.mapped = true;
        Ok(Terrain {
            w: view.w,
            h: view.h,
            data: Arc::new(data),
        })
    }
}

fn send(value: &Value) -> Result<()> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    let mut out = io::stdout().lock();
    out.write_all(&bytes)?;
    out.flush()?;
    Ok(())
}

fn read(reader: &mut impl BufRead, line: &mut Vec<u8>) -> Result<bool> {
    line.clear();
    let len = reader.take(4096).read_until(b'\n', line)?;
    ensure!(
        len == 0 || line.last() == Some(&b'\n'),
        "Invalid inference request"
    );
    Ok(len > 0)
}

fn receive(buffer: &Buffer, input: &mut Input, view: Rect, (w, h): (usize, usize)) -> Result<()> {
    ensure!(
        view.w > 0
            && view.h > 0
            && view.x.saturating_add(view.w) <= w
            && view.y.saturating_add(view.h) <= h,
        "Invalid input crop"
    );
    input.bytes.resize(w * h * 3, 0);
    input.view = view;
    buffer.receive(&mut input.bytes)
}

fn serve(paths: &Paths) -> Result<()> {
    let mut reader = io::stdin().lock();
    let mut line = Vec::new();
    if !read(&mut reader, &mut line)? {
        return Ok(());
    }
    let setup: Setup = serde_json::from_slice(&line)?;
    let mut buffer = Buffer::open(Uuid::try_parse(&setup.buffer)?, false)?;
    let runtime = Runtime::load(paths, setup.provider == "cuda")?;
    let provider = runtime.candidates(&setup.provider)?[0];
    ensure!((1..=32).contains(&setup.threads), "Invalid thread budget");
    let settings = Settings {
        threads: setup.threads,
        gpu_fp16: setup.half,
        low_memory_cpu: setup.low_memory,
        ..Settings::default()
    };
    let mut options = Options::new(paths.assets().join("models"), &runtime, &settings, provider);
    options.graph = setup.graph && provider == Provider::Cuda;
    let mut engine = Native::new(options)?;
    send(&json!({ "models": engine.models() }))?;
    let mut image = Input::default();
    while read(&mut reader, &mut line)? {
        let had_map = engine.models().terrain.is_some();
        let result = match serde_json::from_slice::<Command>(&line)? {
            Command::Prepare => {
                engine.prepare()?;
                Value::Null
            }
            Command::Release { unload } => {
                engine.release(unload);
                image = Input::default();
                Value::Null
            }
            Command::Pose {
                view,
                threshold,
                battle_only,
                paired,
            } => {
                ensure!((0.0..=1.0).contains(&threshold), "Invalid threshold");
                receive(&buffer, &mut image, view, POSE)?;
                serde_json::to_value(engine.pose([&image; 2], threshold, battle_only, paired)?)?
            }
            Command::Terrain { view } => {
                receive(&buffer, &mut image, view, MAP)?;
                let terrain = engine.terrain(&image)?;
                buffer.send(&terrain.data)?;
                Value::Null
            }
        };
        let mut reply = json!({ "result": result });
        if had_map != engine.models().terrain.is_some() {
            reply["models"] = serde_json::to_value(engine.models())?;
        }
        send(&reply)?;
    }
    Ok(())
}

pub fn run_worker(paths: &Paths) -> Result<()> {
    if let Err(error) = serve(paths) {
        send(&json!({ "error": error.to_string() }))?;
    }
    Ok(())
}
