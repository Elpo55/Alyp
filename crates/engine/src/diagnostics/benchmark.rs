use crate::{
    android::{Adb, Device, Frames},
    cancel::{Cancel, Cancelled},
    child::{Lines, companion, receive},
    paths::Paths,
    runtime::{Runtime, select_runtime},
    settings::Settings,
    vision::Vision,
};
use anyhow::{Context, Result, bail, ensure};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    sync::Arc,
    time::{Duration, Instant},
};

fn millis(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 10000.).round() / 10.
}

fn round_trip(device: &Device) -> Option<f64> {
    let mut samples = [0.; 3];
    for time in &mut samples {
        let start = Instant::now();
        let reply = device.run(&["exec-out", "echo", "alyp"], 2).ok()?;
        if reply.trim_ascii() != b"alyp" {
            return None;
        }
        *time = millis(start);
    }
    samples.sort_by(f64::total_cmp);
    Some(samples[1])
}

pub fn measure(paths: &Paths, serial: &str, settings: Settings) -> Result<Value> {
    measure_with(paths, serial, settings, Cancel::default())
}

fn measure_with(paths: &Paths, serial: &str, settings: Settings, cancel: Cancel) -> Result<Value> {
    let settings = Arc::new(settings);
    cancel.check()?;
    let mut device = Device::select(Adb::new(paths)?, Some(serial), cancel.clone())?;
    let visible = device.visible(&settings.package)?;
    let adb_ms = round_trip(&device);
    cancel.check()?;
    let shape = if settings.capture != "snapshot" && settings.capture_max_dimension != 0 {
        let f = device.screenshot(10)?;
        [f.w, f.h]
    } else {
        [0, 0]
    };
    let start = Instant::now();
    device.cancel = cancel.until(move || start.elapsed() >= Duration::from_secs(10));
    let mut stream = Frames::new(paths, device, &settings, shape, None)?;
    let (mut stamp, mut frame) = stream.next(-1.).context("No first frame from Android")?;
    let first = millis(start);
    let mut sample = Instant::now();
    let mut counters = stream.counters();
    let mut initial = counters.used;
    let mut elapsed = Duration::ZERO;
    while sample.elapsed() < Duration::from_secs(2) {
        match stream.next(stamp) {
            Ok(next) => (stamp, frame) = next,
            Err(e) if e.is::<Cancelled>() => break,
            Err(e) => return Err(e),
        }
        let current = stream.counters();
        if current.backend != counters.backend {
            sample = Instant::now();
            initial = current.used;
        }
        counters = current;
        elapsed = sample.elapsed();
    }
    drop(stream);
    cancel.check()?;
    let count = counters.used.saturating_sub(initial);
    let fps = (count > 0 && !elapsed.is_zero())
        .then(|| (count as f64 * 10. / elapsed.as_secs_f64()).round() / 10.);
    let cuda = select_runtime(paths, &settings, &cancel)?;
    let runtime = Runtime::load(paths, false)?;
    let frame = frame.crop(settings.viewport);
    cancel.check()?;
    let load = Instant::now();
    let mut model = Vision::live(paths, &runtime, &settings, cuda, &cancel, false)?;
    cancel.check()?;
    model.analyze(&frame, settings.confidence, false, None)?;
    let ready = millis(load);
    let mut times = Vec::with_capacity(30);
    let start = Instant::now();
    for _ in 0..30 {
        cancel.check()?;
        model.invalidate();
        let before = Instant::now();
        model.analyze(&frame, settings.confidence, false, None)?;
        times.push(millis(before));
        if times.len() >= 5 && start.elapsed() >= Duration::from_secs(3) {
            break;
        }
    }
    times.sort_by(f64::total_cmp);
    let median = (times[(times.len() - 1) / 2] + times[times.len() / 2]) * 0.5;
    Ok(json!({
        "serial":serial,
        "visible":visible, "adb_ms":adb_ms,
        "width":frame.w, "height":frame.h,
        "capture":counters.backend, "capture_fps":fps,
        "first_frame_ms":first,
        "provider":model.provider().name(),
        "load_ms":ready,
        "samples":times.len(),
        "median_ms":(median*10.).round()/10.,
        "p95_ms":times[(times.len()*95).div_ceil(100) - 1],
        "target_fps":settings.combat_fps,
    }))
}

pub fn measure_from_input(paths: &Paths) -> Result<()> {
    let request = receive(16 << 20)?;
    let cancel = Cancel::default();
    let stop = cancel.clone();
    std::thread::Builder::new()
        .name("benchmark-control".into())
        .spawn(move || {
            let _ = std::io::stdin().read(&mut [0]);
            stop.stop();
        })?;
    let run = || {
        let serial = request["serial"]
            .as_str()
            .context("Select a device first")?;
        let settings = Settings::parse(request["profile"].as_str().context("Missing profile")?)?;
        measure_with(paths, serial, settings, cancel)
    };
    let reply = match run() {
        Ok(value) => json!({"result":value}),
        Err(e) => json!({"error":format!("{e:#}")}),
    };
    writeln!(std::io::stdout().lock(), "{reply}")?;
    Ok(())
}

#[derive(Default)]
struct State {
    current: Option<(String, Cancel)>,
    cancelled: Option<String>,
}

#[derive(Default)]
pub(crate) struct Benchmark(Mutex<State>);

impl Benchmark {
    pub fn stop(&self, id: Option<&str>) {
        let mut state = self.0.lock();
        if let Some((key, cancel)) = &state.current
            && id.is_none_or(|id| id == key)
        {
            cancel.stop();
        } else if let Some(id) = id.filter(|s| s.len() <= 64) {
            state.cancelled = Some(id.into());
        }
    }

    pub fn run(
        &self,
        request: &Value,
        shutdown: &Cancel,
        check: impl FnOnce() -> Result<()>,
    ) -> Result<Value> {
        let id = request["id"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 64)
            .context("Invalid benchmark ID")?;
        let serial = request["serial"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("Select a device first")?;
        let profile = request["profile"].as_str().context("Missing profile")?;
        let stop = shutdown.child();
        {
            let mut state = self.0.lock();
            if state.cancelled.as_deref() == Some(id) {
                state.cancelled = None;
                return Err(Cancelled.into());
            }
            ensure!(
                state
                    .current
                    .as_ref()
                    .is_none_or(|(_, task)| task.stopped()),
                "A benchmark is already running."
            );
            state.current = Some((id.into(), stop.clone()));
        }
        let result = check().and_then(|_| Self::request(serial, profile, &stop));
        let mut state = self.0.lock();
        if state.current.as_ref().is_some_and(|(key, _)| key == id) {
            state.current = None;
        }
        result
    }

    fn request(serial: &str, profile: &str, stop: &Cancel) -> Result<Value> {
        stop.check()?;
        let mut job = Lines::spawn(
            companion("Alyp")?.arg("device-benchmark").arg("--pipe"),
            65536,
        )?;
        job.send(json!({"serial": serial, "profile": profile}))?;
        let start = Instant::now();
        loop {
            if stop.stopped() || start.elapsed() >= Duration::from_secs(90) {
                job.close(Duration::from_secs(2));
                stop.check()?;
                bail!("Android benchmark timed out.");
            }
            if let Some(reply) = job.poll(Duration::from_millis(50))? {
                stop.check()?;
                if let Some(error) = reply["error"].as_str() {
                    bail!("{error}");
                }
                return reply
                    .get("result")
                    .cloned()
                    .context("Invalid benchmark report");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_checks_never_start_a_worker_or_block_the_next_test() {
        let benchmark = Benchmark::default();
        let shutdown = Cancel::default();
        let request = |id: &str| json!({"serial":"fixture","profile":"","id":id});
        benchmark.stop(Some("early"));
        assert!(
            benchmark
                .run(&request("early"), &shutdown, || panic!())
                .unwrap_err()
                .is::<Cancelled>()
        );
        let cancelled = benchmark.run(&request("first"), &shutdown, || {
            benchmark.stop(Some("other"));
            let second = benchmark.run(&request("second"), &shutdown, || panic!());
            assert!(second.unwrap_err().to_string().contains("already running"));
            benchmark.stop(Some("first"));
            let retry = benchmark.run(&request("third"), &shutdown, || {
                benchmark.stop(None);
                Ok(())
            });
            assert!(retry.unwrap_err().is::<Cancelled>());
            Ok(())
        });
        assert!(cancelled.unwrap_err().is::<Cancelled>());
        assert!(benchmark.0.lock().current.is_none());
    }
}
