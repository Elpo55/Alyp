use super::{
    focus::Focus,
    game::{Game, Sample},
    status::Session,
};
use crate::{
    android::{Adb, AndroidTouch, Device, Frames, transport_lost},
    cancel::{Cancelled, now},
    combat::Touch,
    frame::{Frame, Rect},
    paths::Paths,
    recording::Recorder,
    settings::Settings,
};
use anyhow::{Result, bail, ensure};
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

const IDLE_RELEASE: f64 = 30.;
const NEVER: f64 = f64::NEG_INFINITY;

struct Display {
    size: [usize; 2],
    initial: Option<(f64, Frame)>,
    touch: Option<AndroidTouch>,
    frames: Option<Frames>,
    started: f64,
    last: f64,
}

impl Display {
    fn touch(
        paths: &Paths,
        device: Device,
        settings: &Settings,
        [w, h]: [usize; 2],
    ) -> Result<AndroidTouch> {
        let rect = Rect::from_region(w, h, settings.viewport);
        let touch = AndroidTouch::new(paths, device, rect, &settings.input)?;
        ensure!(
            touch.supports_hold() || settings.queue.iter().all(|e| e.hold_seconds == 0.),
            "Charged attacks require multitouch input. Use automatic or bridge input."
        );
        Ok(touch)
    }

    fn load(
        &mut self,
        paths: &Paths,
        active: &Device,
        session: &Session,
        game: &mut Game,
    ) -> Result<()> {
        let size = self.size;
        let settings = &session.settings;
        if settings.input == "shell" {
            return game.load(paths, session);
        }
        let mut device = active.clone();
        let setup = active.cancel.child();
        device.cancel = setup.clone();
        self.touch = Some(std::thread::scope(|scope| -> Result<_> {
            let touch = std::thread::Builder::new()
                .name("touch-setup".into())
                .spawn_scoped(scope, move || Self::touch(paths, device, settings, size))?;
            if let Err(error) = game.load(paths, session) {
                setup.stop();
                return Err(error);
            }
            touch
                .join()
                .map_err(|_| anyhow::anyhow!("Touch setup failed"))?
        })?);
        Ok(())
    }

    fn connect(&mut self, paths: &Paths, active: &Device, session: &Session) -> Result<()> {
        let settings = &session.settings;
        if self.touch.as_ref().is_none_or(AndroidTouch::interrupted) {
            self.touch = Some(Self::touch(paths, active.clone(), settings, self.size)?);
        }
        active.cancel.check()?;
        if self.frames.is_none() {
            let initial = self
                .initial
                .take()
                .filter(|(t, _)| now() - t < settings.max_frame_age);
            self.frames = Some(Frames::new(
                paths,
                active.clone(),
                settings,
                self.size,
                initial,
            )?);
            self.started = now();
            self.last = 0.;
        }
        Ok(())
    }

    fn reset(&mut self, game: &mut Game) -> Result<()> {
        if let Some(touch) = &mut self.touch {
            game.controls.reset(touch)?;
        }
        self.frames = None;
        self.initial = None;
        game.reset_capture();
        Ok(())
    }

    fn mismatched(&self, frame: &Frame, backend: &str) -> bool {
        let [w, h] = self.size;
        (frame.ratio() - w as f64 / h as f64).abs() > 0.035
            || backend == "snapshot" && [frame.w, frame.h] != self.size
    }
}

struct Runner<'a> {
    paths: &'a Paths,
    session: &'a Session,
    device: Device,
    active: Device,
    recorder: Option<Recorder>,
    game: Option<Game>,
    display: Option<Display>,
    idle_since: Option<f64>,
    idle_state: Option<&'static str>,
    focus: Focus,
    background_since: Option<f64>,
    recovery_at: f64,
    restarted: bool,
    mismatched: Option<[[usize; 2]; 2]>,
    reconnect_by: Option<f64>,
    deadline: Arc<AtomicU64>,
    limit: f64,
}

pub(super) fn run(paths: &Paths, session: &Session) -> Result<()> {
    let settings = &session.settings;
    let limit = if settings.minutes > 0. {
        now() + settings.minutes * 60.
    } else {
        f64::INFINITY
    };
    let deadline = Arc::new(AtomicU64::new(limit.to_bits()));
    let clock = deadline.clone();
    let end = session
        .stop
        .until(move || now() >= f64::from_bits(clock.load(Ordering::Acquire)));
    let mut device = Device::select(Adb::new(paths)?, Some(&session.serial), end)?;
    let recorder = if settings.record_trace {
        let recorder = Recorder::new(paths, &mut device, settings.clone())?;
        session.recording(recorder.status());
        Some(recorder)
    } else {
        None
    };
    let mut active = device.clone();
    let paused = session.paused.clone();
    let restart = session.restart.clone();
    active.cancel = device
        .cancel
        .until(move || paused.load(Ordering::Acquire) || restart.load(Ordering::Acquire));
    let mut runner = Runner {
        focus: Focus::new(active.clone(), settings.package.clone())?,
        paths,
        session,
        device,
        active,
        recorder,
        game: None,
        display: None,
        idle_since: None,
        idle_state: None,
        background_since: None,
        recovery_at: NEVER,
        restarted: false,
        mismatched: None,
        reconnect_by: None,
        deadline,
        limit,
    };
    let result = runner.run();
    runner.display = None;
    if let Some(recorder) = &mut runner.recorder {
        let msg = result
            .as_ref()
            .err()
            .filter(|e| !e.is::<Cancelled>())
            .map(ToString::to_string);
        recorder.close(msg.as_deref());
    }
    result
}

impl Runner<'_> {
    fn run(&mut self) -> Result<()> {
        while !self.device.cancel.stopped() {
            let step = self.step();
            if let Some(until) = self.game.as_ref().and_then(Game::return_deadline) {
                self.deadline
                    .store(self.limit.min(until).to_bits(), Ordering::Release);
            }
            match step {
                Ok(None) => return Ok(()),
                Ok(Some(next)) => {
                    if next > 0. {
                        let delay = Duration::from_secs_f64((next - now()).max(0.));
                        let _ = if self.session.paused() {
                            self.device.cancel.wait(delay)
                        } else {
                            self.active.cancel.wait(delay)
                        };
                    }
                }
                Err(e) if e.is::<Cancelled>() => {
                    if self.device.cancel.stopped() {
                        break;
                    }
                }
                Err(e) => {
                    if self.device.cancel.stopped() {
                        break;
                    }
                    self.reconnect(e)?;
                }
            }
        }
        if !self.session.stop.stopped() {
            if self
                .game
                .as_ref()
                .is_some_and(|g| g.menu.matches.complete())
            {
                self.session.notify(
                    "Queue complete. Lobby not confirmed.",
                    Some("complete-away"),
                );
            } else if now() >= self.limit {
                self.session
                    .notify("Session time limit reached", Some("time-limit"));
            }
        }
        Ok(())
    }

    fn step(&mut self) -> Result<Option<f64>> {
        let paused = self.session.paused();
        let package = &self.session.settings.package;
        let manual = self.session.restart.swap(false, Ordering::AcqRel);
        if manual || !paused && self.game.as_ref().is_some_and(|g| g.menu.restart_requested) {
            if !manual && !self.active.visible(package)? {
                self.game.as_mut().unwrap().menu.reset_lobby();
                self.focus.invalidate();
                return Ok(Some(0.));
            }
            self.reset_display();
            if let Some(game) = &mut self.game {
                game.reset_game("Waiting for lobby after restarting Brawl Stars");
            }
            self.session
                .notify("Restarting Brawl Stars", Some("waiting-game"));
            self.device.open_game(package, true)?;
            return Ok(Some(0.));
        }
        let at = now();
        if paused {
            self.focus.invalidate();
            return self.idle(at, true);
        }
        if !self.focus.visible(&self.active.cancel)? {
            self.background_since.get_or_insert(at);
            return self.idle(at, false);
        }
        self.background_since = None;
        if self.display.is_none() {
            if self.idle_state != Some("landscape") {
                self.session
                    .notify("Checking Android display", Some("starting"));
            }
            let stamp = now();
            let first = self.active.screenshot(30)?;
            if first.w <= first.h {
                self.idle_since.get_or_insert(at);
                self.check_idle(at);
                if self.idle_state != Some("landscape") {
                    self.session
                        .notify("Rotate the device to landscape", Some("waiting-game"));
                }
                self.idle_state = Some("landscape");
                return Ok(Some(now() + 1.));
            }
            let size = [first.w, first.h];
            let initial = (self.session.settings.capture != "video").then_some((stamp, first));
            self.display = Some(Display {
                size,
                initial,
                touch: None,
                frames: None,
                started: 0.,
                last: 0.,
            });
        }
        if let Some(since) = self.idle_since.take()
            && let Some(game) = &mut self.game
            && let Some(start) = &mut game.menu.matches.start
        {
            *start += at - since;
        }
        self.idle_state = None;
        if self.game.as_ref().is_none_or(|g| !g.loaded()) {
            self.session.notify("Loading models", Some("starting"));
            self.active.cancel.check()?;
            if self.game.is_none() {
                self.game = Some(Game::new(self.paths, self.session, &self.active.cancel)?);
            }
            self.active.cancel.check()?;
            self.display.as_mut().unwrap().load(
                self.paths,
                &self.active,
                self.session,
                self.game.as_mut().unwrap(),
            )?;
            self.active.cancel.check()?;
            if !self.focus.visible(&self.active.cancel)? {
                return Ok(Some(0.));
            }
        }
        self.capture()
    }

    fn capture(&mut self) -> Result<Option<f64>> {
        let game = self.game.as_mut().unwrap();
        let display = self.display.as_mut().unwrap();
        display.connect(self.paths, &self.active, self.session)?;
        let frames = display.frames.as_mut().unwrap();
        let (stamp, raw) = match frames.next(display.last) {
            Ok(image) => image,
            Err(e) if e.is::<Cancelled>() => {
                display.frames = None;
                return Err(e);
            }
            Err(e) => {
                if self.session.settings.capture != "auto"
                    || self.restarted
                    || self.active.transport()? != "device"
                {
                    return Err(e);
                }
                display.reset(game)?;
                self.restarted = true;
                self.focus.invalidate();
                self.session
                    .notify("Restarting Android capture", Some("recovering-capture"));
                return Ok(Some(0.));
            }
        };
        let counters = frames.counters();
        self.restarted = false;
        self.reconnect_by = None;
        display.last = stamp;
        if display.mismatched(&raw, counters.backend) {
            display.reset(game)?;
            let mismatch = [display.size, [raw.w, raw.h]];
            ensure!(
                self.mismatched != Some(mismatch),
                "The capture dimensions still differ from the Android display. Check the emulator display settings."
            );
            self.mismatched = Some(mismatch);
            game.menu.reset_lobby();
            self.reset_display();
            self.idle_since = Some(now());
            return Ok(Some(0.));
        }
        self.mismatched = None;
        if !self.focus.visible(&self.active.cancel)? {
            return Ok(Some(0.));
        }
        game.process(Sample {
            raw,
            stamp,
            capture_started: display.started,
            counters,
            session: self.session,
            device: &self.active,
            touch: display.touch.as_mut().unwrap(),
            recorder: self.recorder.as_ref(),
        })
    }

    fn reset_display(&mut self) {
        self.display = None;
        self.restarted = false;
        self.focus.invalidate();
    }

    fn check_idle(&mut self, at: f64) {
        if self
            .idle_since
            .is_some_and(|start| at - start >= IDLE_RELEASE)
            && let Some(game) = &mut self.game
            && game.loaded()
        {
            self.display = None;
            game.release(self.session);
        }
    }

    fn emit(&self, message: &str, phase: &'static str) {
        if let Some(r) = &self.recorder {
            r.submit(json!({"type":"state","time":now(),"state":message}), None);
        }
        self.session.notify(message, Some(phase));
    }

    fn idle(&mut self, at: f64, paused: bool) -> Result<Option<f64>> {
        self.idle_since.get_or_insert(at);
        let state = if paused {
            "Paused"
        } else {
            "Brawl Stars is in the background"
        };
        if self.idle_state != Some(state) {
            if let Some(game) = &mut self.game {
                game.menu.reset_lobby();
                if let Some(display) = &mut self.display {
                    display.reset(game)?;
                }
            }
            self.restarted = false;
            self.idle_state = Some(state);
            self.emit(state, if paused { "paused" } else { "waiting-game" });
        }
        self.check_idle(at);
        if !paused
            && self.session.settings.recover_game
            && self.background_since.is_some_and(|t| at - t >= 5.)
            && at - self.recovery_at >= 60.
        {
            self.recovery_at = at;
            match self
                .active
                .reopen_if_stopped(&self.session.settings.package)
            {
                Ok(true) => {
                    if let Some(g) = &mut self.game {
                        g.reset_game("Waiting for lobby after reopening Brawl Stars");
                    }
                    self.session
                        .notify("Reopening Brawl Stars", Some("waiting-game"));
                }
                Ok(false) => (),
                Err(e) if e.is::<Cancelled>() => return Err(e),
                Err(_) => self
                    .session
                    .notify("Could not reopen Brawl Stars", Some("waiting-game")),
            }
        }
        Ok(Some(now() + if paused { 0.15 } else { 0.35 }))
    }

    fn reconnect(&mut self, error: anyhow::Error) -> Result<()> {
        let seconds = self.session.settings.reconnect_seconds;
        if seconds == 0
            || self.device.transport().is_ok_and(|s| s == "device")
                && !transport_lost(&error, &self.device.serial)
        {
            return Err(error);
        }
        self.reset_display();
        let start = now();
        let deadline = *self.reconnect_by.get_or_insert(start + seconds as f64);
        self.emit("Waiting for the selected Android device", "reconnecting");
        let mut probe = self.device.clone();
        probe.cancel = probe.cancel.until(move || now() >= deadline);
        while !probe.cancel.stopped() {
            if let Ok(state) = probe.transport()
                && (state == "device"
                    || matches!(state.as_str(), "missing" | "offline")
                        && probe.reconnect().unwrap_or(false)
                        && probe.transport().is_ok_and(|s| s == "device"))
                && !probe.cancel.stopped()
            {
                self.idle_state = None;
                self.background_since = self.background_since.map(|_| now());
                self.game = self.game.take().map(Game::reconnect);
                self.session
                    .notify("Android device reconnected", Some("starting"));
                return Ok(());
            }
            if now() - start >= IDLE_RELEASE
                && let Some(game) = &mut self.game
                && game.loaded()
            {
                game.release(self.session);
            }
            let _ = probe.cancel.wait(Duration::from_secs(1));
        }
        if self.device.cancel.stopped() {
            return Ok(());
        }
        bail!("The selected Android device did not reconnect")
    }
}
