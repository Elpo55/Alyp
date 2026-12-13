mod pipe;

use crate::cancel::Cancel;
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};
use wait_timeout::ChildExt;

pub(crate) fn receive(max: u64) -> Result<Value> {
    let mut line = Vec::new();
    std::io::stdin()
        .lock()
        .take(max)
        .read_until(b'\n', &mut line)?;
    ensure!(line.last() == Some(&b'\n'), "Incomplete worker request");
    Ok(serde_json::from_slice(&line)?)
}

pub(crate) fn command(path: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

pub(crate) fn companion(name: &str) -> Result<Command> {
    let current = std::env::current_exe()?;
    let folder = current.parent().context("Missing application folder")?;
    let folder = if folder.ends_with("deps") {
        folder.parent().unwrap_or(folder)
    } else {
        folder
    };
    let path = folder
        .join(name)
        .with_extension(std::env::consts::EXE_EXTENSION);
    ensure!(
        path.is_file(),
        "Missing {name}. Extract the whole Alyp archive before launching."
    );
    Ok(command(path))
}

pub(crate) struct Lines {
    pub child: Child,
    output: Receiver<Result<Value>>,
}

impl Lines {
    pub fn spawn(cmd: &mut Command, limit: u64) -> Result<Self> {
        Self::spawn_filtered(cmd, limit, |_| true)
    }

    pub fn spawn_filtered(
        cmd: &mut Command,
        limit: u64,
        forward: impl Fn(&Value) -> bool + Send + 'static,
    ) -> Result<Self> {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .with_context(|| {
                format!(
                    "Could not launch {}",
                    Path::new(cmd.get_program()).display()
                )
            })?;
        let mut stream = BufReader::new(child.stdout.take().unwrap());
        let (sender, output) = mpsc::sync_channel(4);
        thread::spawn(move || {
            let mut line = Vec::new();
            loop {
                line.clear();
                let result = (|| -> Result<Option<Value>> {
                    if stream.by_ref().take(limit).read_until(b'\n', &mut line)? == 0 {
                        return Ok(None);
                    }
                    ensure!(line.ends_with(b"\n"), "Worker response too large");
                    Ok(Some(serde_json::from_slice(&line)?))
                })();
                match result {
                    Ok(None) => break,
                    Ok(Some(v)) => {
                        if forward(&v) && sender.send(Ok(v)).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = sender.send(Err(e));
                        break;
                    }
                }
            }
        });
        Ok(Self { child, output })
    }
    pub fn send(&mut self, body: impl Serialize) -> Result<()> {
        let mut data = serde_json::to_vec(&body)?;
        data.push(b'\n');
        self.child
            .stdin
            .as_mut()
            .context("Worker input was closed")?
            .write_all(&data)?;
        Ok(())
    }
    pub fn close(&mut self, timeout: Duration) {
        self.child.stdin.take();
        let _ = self.child.wait_timeout(timeout);
    }
    pub fn recv(&mut self, timeout: Duration) -> Result<Value> {
        self.poll(timeout)?.context("Worker timed out")
    }
    pub fn poll(&mut self, timeout: Duration) -> Result<Option<Value>> {
        match self.output.recv_timeout(timeout) {
            Ok(v) => v.map(Some),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let status = self.child.try_wait()?.and_then(|s| s.code());
                if status == Some(65) {
                    bail!("Worker exceeded its memory limit");
                }
                bail!("Worker stopped unexpectedly")
            }
        }
    }
}

impl Drop for Lines {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Debug)]
pub struct Failure {
    pub code: Option<i32>,
    pub output: Vec<u8>,
    pub error: String,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.error.is_empty() {
            write!(
                f,
                "Command failed with exit code {}",
                self.code.unwrap_or(-1)
            )
        } else {
            f.write_str(self.error.lines().last().unwrap_or_default())
        }
    }
}
impl std::error::Error for Failure {}

fn drain(stream: impl Read + Send + 'static, limit: u64) -> Result<Receiver<Result<Vec<u8>>>> {
    let (tx, rx) = mpsc::sync_channel(1);
    thread::Builder::new().spawn(move || {
        let _ = tx.send((|| {
            let mut out = Vec::new();
            stream.take(limit + 1).read_to_end(&mut out)?;
            ensure!(out.len() <= limit as usize, "Command output too large");
            Ok(out)
        })());
    })?;
    Ok(rx)
}

pub(crate) struct Process(pub Child);

impl Drop for Process {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn spawn(cmd: &mut Command) -> Result<Process> {
    let child = cmd.spawn();
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    child.map(Process).with_context(|| {
        format!(
            "Could not launch {}",
            Path::new(cmd.get_program()).display()
        )
    })
}

pub(crate) fn stream(
    cmd: &mut Command,
    merge_stderr: bool,
) -> Result<(Process, impl Read + Send + 'static + use<>)> {
    let (pipe, writer) = pipe::open()?;
    if merge_stderr {
        cmd.stderr(writer.try_clone()?);
    }
    let process = spawn(cmd.stdout(writer))?;
    let reader = pipe.attach(&process.0)?;
    Ok((process, reader))
}

pub(crate) fn execute(cmd: &mut Command, timeout: Duration, cancel: &Cancel) -> Result<Vec<u8>> {
    cancel.check()?;
    let end = Instant::now() + timeout;
    let (out, stdout) = pipe::open()?;
    let (err, stderr) = pipe::open()?;
    let mut child = spawn(cmd.stdout(stdout).stderr(stderr))?;
    let output = drain(out.attach(&child.0)?, 128 * 1024 * 1024)?;
    let error = drain(err.attach(&child.0)?, 1024 * 1024)?;
    let step = || -> Result<Duration> {
        cancel.check()?;
        let left = end.saturating_duration_since(Instant::now());
        ensure!(
            !left.is_zero(),
            "Command timed out after {}s",
            timeout.as_secs_f64()
        );
        Ok(left.min(Duration::from_millis(75)))
    };
    let status = loop {
        if let Some(result) = child.0.wait_timeout(step()?)? {
            break result;
        }
    };
    let read = |rx: Receiver<Result<Vec<u8>>>| loop {
        match rx.recv_timeout(step()?) {
            Ok(value) => break value,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                break Err(anyhow::anyhow!("Could not read command output"));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    };
    let output = read(output)?;
    let errors = read(error)?;
    if !status.success() {
        return Err(Failure {
            code: status.code(),
            output,
            error: String::from_utf8_lossy(&errors).trim().into(),
        }
        .into());
    }
    Ok(output)
}
