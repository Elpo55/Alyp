use super::Device;
use crate::{
    cancel::{Cancel, now},
    child::{self, Process},
    frame::Frame,
    media::{self, H264, Scaler, VideoFrame},
    paths::Paths,
    settings::Settings,
};
use anyhow::{Result, bail, ensure};
use parking_lot::{Condvar, Mutex};
use std::{
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use wait_timeout::ChildExt;

const STARTUP: f64 = 5.;
const RETRY: u64 = 10;
const BACKOFF: u64 = 120;
const WAIT: Duration = Duration::from_millis(75);

#[derive(Default)]
struct Stream {
    process: Option<Process>,
    start: Option<f64>,
    latest: Option<(f64, VideoFrame)>,
    snapshot: Option<Cancel>,
    fallback: bool,
    received: bool,
    aborted: bool,
    decoded: u64,
    error: Option<String>,
    last: f64,
}

impl Stream {
    fn stamp(&mut self) -> f64 {
        self.last = now().max(self.last.next_up());
        self.last
    }
    fn abort(&mut self) {
        self.aborted = true;
        if let Some(process) = self.process.as_mut() {
            let _ = process.0.kill();
        }
    }
}

struct Channel {
    data: Mutex<Stream>,
    wake: Condvar,
    end: Cancel,
}

impl Channel {
    fn publish(&self, frame: VideoFrame) -> Result<()> {
        let mut data = self.data.lock();
        self.end.check()?;
        ensure!(!data.aborted, "Android video capture suspended");
        let stamp = data.stamp();
        data.latest = Some((stamp, frame));
        data.decoded += 1;
        data.received = true;
        data.fallback = false;
        if let Some(token) = data.snapshot.take() {
            token.stop();
        }
        self.wake.notify_one();
        Ok(())
    }

    fn video(
        &self,
        paths: &Paths,
        device: &Device,
        bitrate: u32,
        size: Option<[usize; 2]>,
    ) -> Result<bool> {
        self.data.lock().received = false;
        let mut parser = H264::new(paths)?;
        let mut command = device.command();
        command.args([
            "exec-out",
            "screenrecord",
            "--output-format=h264",
            "--bit-rate",
            &bitrate.to_string(),
        ]);
        if let Some([w, h]) = size {
            command.args(["--size", &format!("{w}x{h}")]);
        }
        self.end.check()?;
        let (process, mut pipe) = child::stream(command.arg("-"), false)?;
        {
            let mut data = self.data.lock();
            self.end.check()?;
            data.aborted = false;
            data.process = Some(process);
            data.start = Some(now());
        }
        let decoded = loop {
            match parser.read(&mut pipe, &self.end, |f| self.publish(f)) {
                Ok(true) if !self.end.stopped() => {}
                Ok(_) => break true,
                Err(_) => break false,
            }
        };
        let mut process = {
            let mut data = self.data.lock();
            data.start = None;
            data.process.take().unwrap()
        };
        let clean = decoded
            && process
                .0
                .wait_timeout(Duration::from_millis(200))?
                .is_some_and(|s| s.success());
        let data = self.data.lock();
        Ok(data.received && !data.aborted && clean)
    }

    fn capture(&self, paths: &Paths, device: &Device, settings: &Settings, [w, h]: [usize; 2]) {
        let auto = settings.capture == "auto";
        let mut size = media::dimensions(w, h, settings.capture_max_dimension as usize);
        let mut alternate = if size.is_some() {
            None
        } else {
            media::dimensions(w, h, 960)
        };
        let mut tried = false;
        let mut retry = RETRY;
        while !self.end.stopped() {
            let start = now();
            let clean = self.video(paths, device, settings.capture_bitrate, size);
            if self.end.stopped() {
                break;
            }
            let mut data = self.data.lock();
            let received = data.received;
            if matches!(clean, Ok(true)) {
                if auto {
                    data.fallback = true;
                    self.wake.notify_one();
                }
                retry = RETRY;
                tried = false;
                continue;
            }
            if received && now() - start >= RETRY as f64 {
                retry = RETRY;
            }
            if !received && size != alternate && !tried && clean.is_ok() {
                tried = true;
                std::mem::swap(&mut size, &mut alternate);
                continue;
            }
            if !auto {
                data.error = Some(match clean {
                    Err(e) => e.to_string(),
                    _ if received => "Android H.264 stream stopped".into(),
                    _ => "Android H.264 encoder produced no frames".into(),
                });
                self.wake.notify_one();
                return;
            }
            data.fallback = true;
            data.latest = None;
            self.wake.notify_one();
            drop(data);
            let delay = if received && retry == RETRY { 1 } else { retry };
            if self.end.wait(Duration::from_secs(delay)).is_err() {
                break;
            }
            retry = BACKOFF.min(retry * 2);
            if tried && !received {
                std::mem::swap(&mut size, &mut alternate);
            }
            tried = false;
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Counters {
    pub decoded: u64,
    pub captured: u64,
    pub used: u64,
    pub backend: &'static str,
}

pub struct Frames {
    device: Device,
    channel: Arc<Channel>,
    thread: Option<thread::JoinHandle<()>>,
    initial: Option<(f64, Frame)>,
    previous: Option<VideoFrame>,
    probe: Option<Vec<u8>>,
    scaler: Scaler,
    limit: usize,
    auto: bool,
    snapshots: u64,
    used: u64,
    backend: &'static str,
}

impl Frames {
    pub fn new(
        paths: &Paths,
        device: Device,
        settings: &Arc<Settings>,
        shape: [usize; 2],
        initial: Option<(f64, Frame)>,
    ) -> Result<Self> {
        device.cancel.check()?;
        let mode = settings.capture.as_str();
        let data = Stream {
            fallback: mode == "snapshot",
            last: initial.as_ref().map_or(0., |s| s.0),
            ..Default::default()
        };
        let channel = Arc::new(Channel {
            end: device.cancel.child(),
            data: Mutex::new(data),
            wake: Condvar::new(),
        });
        let thread = if mode == "snapshot" {
            None
        } else {
            let worker = channel.clone();
            let android = device.clone();
            let paths = paths.clone();
            let settings = settings.clone();
            Some(
                thread::Builder::new()
                    .name("android-video".into())
                    .spawn(move || worker.capture(&paths, &android, &settings, shape))?,
            )
        };
        Ok(Self {
            device,
            channel,
            thread,
            initial: if mode == "video" { None } else { initial },
            previous: None,
            probe: None,
            scaler: Scaler::default(),
            limit: settings.capture_max_dimension as usize,
            auto: mode == "auto",
            snapshots: 0,
            used: 0,
            backend: "",
        })
    }

    pub fn counters(&self) -> Counters {
        let decoded = self.channel.data.lock().decoded;
        Counters {
            decoded,
            captured: decoded + self.snapshots,
            used: self.used,
            backend: self.backend,
        }
    }

    fn video(&mut self, (time, frame): (f64, VideoFrame)) -> Result<(f64, Frame)> {
        let image = self.scaler.bgr(&frame, self.limit)?;
        self.previous = self.auto.then_some(frame);
        self.probe = None;
        self.backend = "video";
        self.used += 1;
        Ok((time, image))
    }

    fn check_stall(&mut self, image: &Frame) -> Result<()> {
        let Some(previous) = &self.previous else {
            return Ok(());
        };
        {
            let data = self.channel.data.lock();
            if !data.fallback
                || !data.received
                || data.aborted
                || data.process.is_none()
                || data.latest.is_some()
            {
                return Ok(());
            }
        }
        if self.probe.is_none() {
            self.probe = Some(self.scaler.resize(previous, [64, 36])?.copy_pixels());
        }
        let sample = image.area_sample(64, 36);
        let diff = self
            .probe
            .as_ref()
            .unwrap()
            .iter()
            .zip(&sample)
            .map(|(x, y)| x.abs_diff(*y) as usize)
            .sum::<usize>();
        if diff >= sample.len() * 8 {
            let mut data = self.channel.data.lock();
            if data.fallback && data.received && data.latest.is_none() {
                data.abort();
            }
        }
        Ok(())
    }

    pub fn next(&mut self, after: f64) -> Result<(f64, Frame)> {
        let mut data = self.channel.data.lock();
        let init = self.initial.take().filter(|(t, _)| *t > after);
        let timeout = if !self.auto {
            12.
        } else if data.received {
            1.
        } else {
            0.25
        };
        let deadline = Instant::now() + Duration::from_secs_f64(timeout);
        loop {
            self.channel.end.check()?;
            if let Some(error) = &data.error {
                bail!("{error}");
            }
            if !data.received && data.start.is_some_and(|t| now() - t >= STARTUP) && !data.aborted {
                data.abort();
            }
            if init.is_some()
                || data.latest.as_ref().is_some_and(|(t, _)| *t > after)
                || data.fallback
            {
                break;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                ensure!(self.auto, "No new Android frame");
                data.fallback = true;
                break;
            }
            self.channel.wake.wait_for(&mut data, remaining.min(WAIT));
        }
        if let Some((stamp, frame)) = init
            && data.latest.as_ref().is_none_or(|(t, _)| *t <= stamp)
        {
            self.snapshots += 1;
            self.used += 1;
            self.backend = "snapshot";
            return Ok((stamp, frame));
        }
        if let Some(latest) = data.latest.take().filter(|(t, _)| *t > after) {
            drop(data);
            return self.video(latest);
        }
        let stamp = data.stamp();
        let mut device = self.device.clone();
        if self.auto {
            device.cancel = self.channel.end.child();
            data.snapshot = Some(device.cancel.clone());
        }
        drop(data);
        let snapshot = device.screenshot(10);
        if snapshot.is_ok() {
            self.snapshots += 1;
        }
        if self.auto {
            let mut data = self.channel.data.lock();
            data.snapshot = None;
            self.channel.end.check()?;
            if let Some(latest) = data.latest.take().filter(|(t, _)| *t > after) {
                drop(data);
                return self.video(latest);
            }
        }
        let image = snapshot?;
        if self.auto {
            self.check_stall(&image)?;
        }
        self.used += 1;
        self.backend = "snapshot";
        Ok((stamp, image))
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        self.channel.end.stop();
        self.channel.data.lock().abort();
        self.channel.wake.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
