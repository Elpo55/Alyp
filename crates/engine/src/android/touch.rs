use super::Device;
use crate::{
    cancel::{Cancelled, now},
    child::{self, Process},
    combat::Touch,
    frame::Rect,
    paths::Paths,
    settings::Point,
};
use anyhow::{Context, Result, bail, ensure};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::{
    process::Stdio,
    sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    thread,
    time::{Duration, Instant},
};
use wait_timeout::ChildExt;

const REMOTE: &str = "/data/local/tmp/alyp-touch.jar";
const STEP: Duration = Duration::from_millis(50);

fn disconnected() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "Android touch service stopped")
}

struct Bridge {
    process: Process,
    commands: Option<SyncSender<String>>,
    ack: Receiver<()>,
    last_move: Option<(Point, f64)>,
    attack: Option<([usize; 2], f64)>,
}

impl Bridge {
    fn connect(paths: &Paths, device: &Device) -> Result<Self> {
        let file = paths.assets().join("touch.jar");
        device.run(
            &[
                "push",
                file.to_str().context("Invalid touch service path")?,
                REMOTE,
            ],
            10,
        )?;
        device.cancel.check()?;
        let (mut process, reader) = child::stream(
            device
                .command()
                .args([
                    "shell",
                    "-T",
                    &format!("CLASSPATH={REMOTE}"),
                    "app_process",
                    "/",
                    "io.alyp.Touch",
                ])
                .stdin(Stdio::piped()),
            true,
        )?;
        let mut input = process.0.stdin.take().unwrap();
        let (tx, rx) = mpsc::sync_channel(1);
        thread::Builder::new().spawn(move || {
            let mut reader = BufReader::new(reader);
            let mut line = Vec::new();
            let mut first = None;
            loop {
                line.clear();
                match reader.by_ref().take(4097).read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => break,
                    _ => {
                        let s = String::from_utf8_lossy(&line);
                        if s.trim() == "READY" {
                            let _ = tx.send(Ok(()));
                            let _ = std::io::copy(&mut reader, &mut std::io::sink());
                            return;
                        }
                        if !s.trim().is_empty() {
                            first.get_or_insert_with(|| s.trim().to_owned());
                        }
                    }
                }
            }
            let _ = tx.send(Err(anyhow::anyhow!(
                "Touch service unavailable ({})",
                first.as_deref().unwrap_or("service exited")
            )));
        })?;
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            device.cancel.check()?;
            match rx.recv_timeout(STEP) {
                Ok(result) => {
                    result?;
                    break;
                }
                Err(RecvTimeoutError::Disconnected) => bail!("Android touch service stopped"),
                Err(RecvTimeoutError::Timeout) => ensure!(
                    Instant::now() < deadline,
                    "Android touch service did not become ready"
                ),
            }
        }
        let (tx, commands) = mpsc::sync_channel::<String>(1);
        let (status, ack) = mpsc::sync_channel(1);
        thread::Builder::new().spawn(move || {
            for mut command in commands {
                command.push('\n');
                if input.write_all(command.as_bytes()).is_err() || status.send(()).is_err() {
                    return;
                }
            }
        })?;
        Ok(Self {
            process,
            commands: Some(tx),
            ack,
            last_move: None,
            attack: None,
        })
    }

    fn send(&mut self, device: &Device, message: String) -> Result<()> {
        device.cancel.check()?;
        self.write(device, message)?;
        device.cancel.check()
    }

    fn write(&mut self, device: &Device, message: String) -> Result<()> {
        if self.process.0.try_wait()?.is_some() {
            return Err(disconnected().into());
        }
        let logged = device.observer.as_ref().map(|_| message.clone());
        self.commands
            .as_ref()
            .ok_or_else(disconnected)?
            .try_send(message)
            .map_err(|_| disconnected())?;
        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            let wait = STEP.min(deadline.saturating_duration_since(Instant::now()));
            match self.ack.recv_timeout(wait) {
                Ok(()) => break,
                Err(RecvTimeoutError::Disconnected) => return Err(disconnected().into()),
                Err(RecvTimeoutError::Timeout) => {
                    let stopped = device.cancel.stopped();
                    if stopped || Instant::now() >= deadline {
                        self.commands.take();
                        let _ = self.process.0.kill();
                        if stopped {
                            return Err(Cancelled.into());
                        }
                        bail!("Android touch service timed out")
                    }
                }
            }
        }
        if let (Some(observer), Some(message)) = (&device.observer, logged) {
            for line in message.lines() {
                observer("multitouch", line.into());
            }
        }
        Ok(())
    }

    fn movement(
        &mut self,
        device: &Device,
        rect: Rect,
        direction: Option<Point>,
        origin: Point,
    ) -> Result<()> {
        let at = now();
        if let Some((last, sent)) = self.last_move {
            if direction.is_none() || at - sent >= 0.85 {
                self.send(device, "up 0".into())?;
                self.last_move = None;
            } else if direction == Some(last) && at - sent < 0.35 {
                return Ok(());
            }
        }
        if let Some(dir) = direction {
            let start = if self.last_move.is_none() {
                format!("at 0 {}\n", pair(rect.pixels(origin)))
            } else {
                String::new()
            };
            let end = pair(offset(rect, origin, dir, 0.075));
            self.send(device, format!("{start}at 0 {end}"))?;
            self.last_move = Some((dir, at));
        }
        Ok(())
    }

    fn hold(&mut self, device: &Device, rect: Rect, point: Point, aim: Point) -> Result<bool> {
        let at = now();
        let position = offset(rect, point, aim, 0.09);
        if self
            .attack
            .is_some_and(|(previous, sent)| position == previous && at - sent < 0.35)
        {
            return Ok(false);
        }
        let start = if self.attack.is_none() {
            format!("at 1 {}\n", pair(rect.pixels(point)))
        } else {
            String::new()
        };
        self.send(device, format!("{start}at 1 {}", pair(position)))?;
        self.attack = Some((position, at));
        Ok(true)
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        if let Some(tx) = self.commands.take() {
            let _ = tx.try_send("reset".into());
        }
        let _ = self.process.0.wait_timeout(Duration::from_millis(200));
    }
}

fn pair([x, y]: [usize; 2]) -> String {
    format!("{x} {y}")
}
fn offset(rect: Rect, [x, y]: Point, [dx, dy]: Point, factor: f64) -> [usize; 2] {
    rect.pixels([
        x + dx * factor * rect.h as f64 / rect.w as f64,
        y + dy * factor,
    ])
}

pub struct AndroidTouch {
    rect: Rect,
    device: Device,
    bridge: Option<Bridge>,
    fallback: bool,
}

impl AndroidTouch {
    pub fn new(paths: &Paths, device: Device, rect: Rect, mode: &str) -> Result<Self> {
        let bridge = match mode {
            "shell" => None,
            "auto" | "bridge" => match Bridge::connect(paths, &device) {
                Ok(b) => Some(b),
                Err(e) if mode == "bridge" || e.is::<Cancelled>() => return Err(e),
                Err(_) => None,
            },
            _ => bail!("Invalid input mode"),
        };
        Ok(Self {
            rect,
            device,
            bridge,
            fallback: mode == "auto",
        })
    }
    pub(crate) fn interrupted(&self) -> bool {
        self.bridge.as_ref().is_some_and(|b| b.commands.is_none())
    }

    fn with_bridge<T>(
        &mut self,
        operation: impl FnOnce(&mut Bridge, &Device, Rect) -> Result<T>,
    ) -> Result<Option<T>> {
        let Some(bridge) = &mut self.bridge else {
            return Ok(None);
        };
        match operation(bridge, &self.device, self.rect) {
            Ok(value) => Ok(Some(value)),
            Err(e)
                if self.fallback
                    && e.downcast_ref::<io::Error>()
                        .is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe) =>
            {
                self.bridge = None;
                self.device.cancel.check()?;
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
    fn shell_swipe(&self, [x, y]: [usize; 2], [u, v]: [usize; 2], ms: u64) -> Result<()> {
        self.device.run(
            &[
                "shell",
                "input",
                "swipe",
                &x.to_string(),
                &y.to_string(),
                &u.to_string(),
                &v.to_string(),
                &ms.to_string(),
            ],
            10,
        )?;
        Ok(())
    }
}

impl Touch for AndroidTouch {
    fn backend(&self) -> &'static str {
        if self.bridge.is_some() {
            "multitouch"
        } else {
            "ADB gestures"
        }
    }
    fn supports_hold(&self) -> bool {
        self.bridge.is_some()
    }

    fn movement(&mut self, direction: Option<Point>, origin: Point) -> Result<()> {
        if self
            .with_bridge(|b, d, r| b.movement(d, r, direction, origin))?
            .is_none()
            && let Some(dir) = direction
        {
            self.shell_swipe(
                self.rect.pixels(origin),
                offset(self.rect, origin, dir, 0.075),
                140,
            )?;
        }
        Ok(())
    }

    fn tap(&mut self, p: Point, aim: Option<Point>) -> Result<()> {
        let [x, y] = self.rect.pixels(p);
        let end = aim.map(|dir| offset(self.rect, p, dir, 0.09));
        if self
            .with_bridge(|b, d, _| {
                let text = match end {
                    Some([a, c]) => format!("tap 1 {x} {y} {a} {c}"),
                    None => format!("tap 1 {x} {y}"),
                };
                b.send(d, text)
            })?
            .is_none()
        {
            if let Some(end) = end {
                self.shell_swipe([x, y], end, 60)?;
            } else {
                self.device.run(
                    &["shell", "input", "tap", &x.to_string(), &y.to_string()],
                    10,
                )?;
            }
        }
        Ok(())
    }
    fn swipe(&mut self, from: Point, to: Point, ms: u64) -> Result<()> {
        let start = self.rect.pixels(from);
        let end = self.rect.pixels(to);
        let Some(bridge) = &mut self.bridge else {
            return self.shell_swipe(start, end, ms);
        };
        let duration = Duration::from_millis(ms);
        let steps = ms.div_ceil(24).clamp(2, 60) as u32;
        let began = Instant::now();
        let drag = (|| {
            bridge.send(&self.device, format!("at 1 {}", pair(start)))?;
            for i in 1..=steps {
                self.device
                    .cancel
                    .wait((duration * i / steps).saturating_sub(began.elapsed()))?;
                let t = f64::from(i) / f64::from(steps);
                let p = std::array::from_fn(|j| from[j] + t * (to[j] - from[j]));
                bridge.send(&self.device, format!("at 1 {}", pair(self.rect.pixels(p))))?;
            }
            Ok(())
        })();
        let release = bridge.write(&self.device, "up 1".into());
        drag.and(release)
    }

    fn hold(&mut self, p: Point, aim: Point) -> Result<bool> {
        self.with_bridge(|b, d, r| b.hold(d, r, p, aim))?
            .context("Charged attacks require multitouch input. Use automatic or bridge input.")
    }
    fn release(&mut self) -> Result<()> {
        self.with_bridge(|b, d, _| {
            if b.attack.take().is_some() {
                b.write(d, "up 1".into())?;
            }
            Ok(())
        })?;
        Ok(())
    }
    fn reset(&mut self) -> Result<()> {
        self.with_bridge(|b, d, _| {
            b.last_move = None;
            b.attack = None;
            if b.commands.is_some() {
                b.write(d, "reset".into())?;
            }
            Ok(())
        })?;
        Ok(())
    }
    fn press(&mut self, p: Point, seconds: f64) -> Result<()> {
        let position = self.rect.pixels(p);
        self.shell_swipe(
            position,
            position,
            (seconds * 1000.).round_ties_even() as u64,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn touch_distances_use_viewport_height_and_clamp_to_visible_bounds() {
        let r = Rect::from_region(2400, 1080, [0.1, 0., 0.9, 1.]);
        assert_eq!(
            r,
            Rect {
                x: 240,
                y: 0,
                w: 1920,
                h: 1080
            }
        );
        assert_eq!(offset(r, [0.5, 0.5], [1., 0.], 0.075), [1280, 540]);
        assert_eq!(offset(r, [0.999, 0.01], [1., -1.], 0.09), [2159, 0]);
    }
}
