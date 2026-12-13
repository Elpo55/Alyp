use super::{
    input::LobbyInput,
    preview::Picture,
    status::{Report, Session, Timings},
    watch::Watch,
};
use crate::{
    android::{Counters, Device},
    cancel::{Cancel, now},
    combat::{Combat, Touch},
    frame::Frame,
    history::{self, matches::Matches},
    hud,
    menu::{Input, Menu, Templates},
    ocr::Reader,
    paths::Paths,
    recording::Recorder,
    runtime::{Provider, Runtime, select_runtime},
    settings::{BRAWL_BALL, MENU_MAX_AGE},
    strategy::{Strategy, Tick},
    vision::Vision,
};
use anyhow::Result;
use serde_json::json;
use std::time::Instant;

pub(super) struct Sample<'a> {
    pub raw: Frame,
    pub stamp: f64,
    pub capture_started: f64,
    pub counters: Counters,
    pub session: &'a Session,
    pub device: &'a Device,
    pub touch: &'a mut dyn Touch,
    pub recorder: Option<&'a Recorder>,
}

struct LobbyReturn {
    started: f64,
    last_reward: f64,
}

impl LobbyReturn {
    fn new(now: f64) -> Self {
        Self {
            started: now,
            last_reward: now,
        }
    }

    fn deadline(&self) -> f64 {
        (self.last_reward + 25.).min(self.started + 120.)
    }
}

pub(super) struct Game {
    runtime: Runtime,
    cuda: bool,
    vision: Option<Vision>,
    scan_pool: Option<rayon::ThreadPool>,
    provider: Option<Provider>,
    pub menu: Menu,
    pub controls: Combat,
    strategy: Strategy,
    watch: Watch,
    pub await_lobby: Option<&'static str>,
    returning: Option<LobbyReturn>,
}

fn elapsed(start: Instant) -> f64 {
    (start.elapsed().as_secs_f64() * 100000.).round_ties_even() / 100.
}

impl Game {
    pub fn new(paths: &Paths, session: &Session, cancel: &Cancel) -> Result<Self> {
        let settings = &session.settings;
        let mut matches = Matches::new(
            settings.clone(),
            history::open(&paths.history)?,
            Some(session.serial.clone()),
        )?;
        matches.on_goal = session.on_goal;
        let cuda = select_runtime(paths, settings, cancel)?;
        cancel.check()?;
        let runtime = Runtime::load(paths, false)?;
        let reader = Reader::new(runtime.clone(), settings.ocr_threads);
        let menu = Menu::new(reader, matches, Templates::new(&paths.assets())?);
        Ok(Self {
            runtime,
            cuda,
            vision: None,
            scan_pool: None,
            provider: None,
            menu,
            controls: Combat::new(&settings.controls),
            strategy: Strategy::default(),
            watch: Watch::default(),
            await_lobby: None,
            returning: None,
        })
    }

    pub fn return_deadline(&self) -> Option<f64> {
        self.returning.as_ref().map(LobbyReturn::deadline)
    }

    pub fn loaded(&self) -> bool {
        self.vision.is_some()
    }

    pub fn load(&mut self, paths: &Paths, session: &Session) -> Result<()> {
        let settings = &session.settings;
        let mut fallback;
        let requested = if settings.provider == "auto" && self.provider == Some(Provider::Cpu) {
            fallback = (**settings).clone();
            fallback.provider = "cpu".into();
            &fallback
        } else {
            settings.as_ref()
        };
        let load = || {
            Vision::live(
                paths,
                &self.runtime,
                requested,
                self.cuda,
                &session.stop,
                true,
            )
        };
        let vision = if self.provider.is_none()
            && !settings.low_memory_cpu
            && settings.threads > 1
            && crate::runtime::cpu_count() > 1
        {
            let provider = if self.cuda {
                Provider::Cuda
            } else {
                self.runtime.candidates(&requested.provider)?[0]
            };
            let reader = &mut self.menu.reader;
            std::thread::scope(|scope| {
                let _ = std::thread::Builder::new()
                    .name("ocr-setup".into())
                    .spawn_scoped(scope, move || reader.prepare(provider));
                load()
            })?
        } else {
            load()?
        };
        self.cuda = vision.provider() == Provider::Cuda;
        self.provider = Some(vision.provider());
        self.menu.reader.use_provider(vision.provider());
        session.notify(
            &format!("Vision ready ({})", vision.provider().name()),
            None,
        );
        let threads = crate::runtime::cpu_count();
        if !settings.low_memory_cpu
            && threads >= 4
            && (vision.provider() != Provider::Cpu || threads > settings.threads)
        {
            self.scan_pool = rayon::ThreadPoolBuilder::new()
                .num_threads(1)
                .thread_name(|_| "menu-scan".into())
                .build()
                .ok();
        }
        self.vision = Some(vision);
        Ok(())
    }

    pub fn release(&mut self, session: &Session) {
        self.vision = None;
        self.scan_pool = None;
        self.menu.reader.release();
        self.menu.release_templates();
        self.strategy = Strategy::default();
        session.compress();
    }

    pub fn reset_capture(&mut self) {
        self.menu.clear_reward();
        self.watch = Watch::default();
        self.strategy = Strategy::default();
        if let Some(vision) = &mut self.vision {
            vision.release(false);
        }
    }

    pub fn reset_game(&mut self, message: &'static str) {
        self.menu.matches.discard_battle();
        self.menu.reset_lobby();
        self.reset_capture();
        self.controls = Combat::new(&self.menu.matches.settings.controls);
        self.await_lobby = Some(message);
    }

    pub fn reconnect(mut self) -> Self {
        self.reset_game("Waiting for lobby after reconnect");
        self.menu = self.menu.reconnected();
        self
    }

    pub fn process(&mut self, sample: Sample<'_>) -> Result<Option<f64>> {
        let Sample {
            raw,
            stamp,
            capture_started,
            counters,
            session,
            device,
            touch,
            recorder,
        } = sample;
        let cycle_start = now();
        let settings = &session.settings;
        let menu = &mut self.menu;
        let vision = self.vision.as_mut().expect("models loaded before capture");
        let frame = raw.crop(settings.viewport);
        let menu_age = MENU_MAX_AGE.max(settings.max_frame_age);
        let stale = menu.matches.start.is_none() && cycle_start - stamp >= menu_age;
        let connection = !stale && !menu.lobby.selecting() && hud::connection_panel(&frame);
        let (objects, terrain, vision_ms) = if stale {
            Default::default()
        } else {
            menu.inspect(&frame, stamp, connection, self.scan_pool.as_ref(), || {
                let start = Instant::now();
                let (objects, terrain) =
                    vision.analyze(&frame, settings.confidence, true, Some(stamp))?;
                Ok((objects, terrain, Some(elapsed(start))))
            })?
            .unwrap_or_default()
        };
        let provider = vision.provider();
        if self.provider != Some(provider) {
            self.cuda = provider == Provider::Cuda;
            self.provider = Some(provider);
            menu.reader.use_provider(provider);
            let message = if provider == Provider::Cpu {
                "GPU inference unavailable. Switched to CPU.".to_owned()
            } else {
                format!("Switched to {}.", provider.name())
            };
            session.notify(&message, None);
        }
        device.cancel.check()?;
        let at = now();
        let fresh = || now() - stamp < settings.max_frame_age && !device.cancel.stopped();
        let index = menu.matches.progress.index.min(settings.queue.len() - 1);
        let entry = &settings.queue[index];
        let battle = objects.iter().any(|o| o.label == "player");
        if battle || stale || connection || at - stamp >= menu_age {
            menu.cancel_reward(touch)?;
        }
        if at - stamp >= menu_age
            || menu.matches.complete()
            || menu.waiting_for_selection()
            || menu.blocked
        {
            self.watch = Watch::default();
        } else if let Some(reason) = self.watch.check(&frame, stamp, battle, settings) {
            session.notify(reason, Some("waiting-game"));
            menu.restart_requested = true;
            return Ok(Some(0.));
        }
        let selection =
            menu.waiting_for_selection() && (menu.matches.start.is_none() || menu.reconnecting);
        let check_intro = battle
            && menu.matches.start.is_none()
            && !selection
            && self.await_lobby.is_none()
            && fresh();
        let intro = check_intro && menu.wait_for_intro(&frame, stamp, now)?;
        let blocked = intro || selection || self.await_lobby.is_some();
        let game_mode = menu.game_mode.clone();
        let tick = Tick {
            frame: &frame,
            objects: if blocked { &[] } else { &objects },
            terrain: if blocked { None } else { terrain.as_ref() },
            entry,
            settings,
            now: at,
            captured_at: stamp,
            showdown: battle && menu.in_showdown(&objects),
            ball: game_mode == BRAWL_BALL,
        };
        let decision_start = Instant::now();
        let decision = self.strategy.decide(&tick)?;
        let decision_ms = elapsed(decision_start);
        device.cancel.check()?;
        let state;
        let mut delivery = "Waiting";
        let phase;
        if !battle && self.controls.active() {
            self.controls.reset(touch)?;
        }
        if battle && selection {
            menu.selection = None;
            state = format!("Return to the lobby to confirm {}", entry.brawler);
            delivery = "Input suspended";
            phase = "waiting-lobby";
        } else if battle && let Some(message) = self.await_lobby {
            state = message.into();
            delivery = "Input suspended";
            phase = "waiting-lobby";
        } else if intro {
            state = "Waiting for match to start".into();
            phase = "match-intro";
        } else if stale || battle && menu.matches.start.is_none() && !fresh() {
            menu.selection = None;
            menu.trophy_sample = None;
            state = "Waiting for a fresh Android frame".into();
            delivery = "Input suspended";
            phase = "waiting-input";
        } else if battle {
            menu.matches
                .battle(at, &menu.lobby.selected, &menu.game_mode);
            menu.player_seen(stamp);
            state = decision.reason.clone();
            if fresh() {
                delivery = self.controls.apply(touch, &decision, &tick, fresh)?;
                self.strategy.movement(self.controls.direction, at);
            } else {
                delivery = "Input suspended";
                self.strategy.movement(None, at);
                self.controls.reset(touch)?;
            }
            phase = if delivery == "Input suspended" {
                "waiting-input"
            } else {
                "playing"
            };
        } else {
            let playing = menu.matches.start.is_some();
            let mut input = LobbyInput::new(touch, session, device, stamp, menu.matches.complete());
            let result = menu.evaluate(&frame, &mut input, at, stamp, connection);
            if menu.matches.complete() {
                let returning = self.returning.get_or_insert_with(|| {
                    vision.release(false);
                    LobbyReturn::new(at)
                });
                if menu.reward_input_sent() {
                    returning.last_reward = now();
                }
            } else if playing
                && menu.matches.start.is_none()
                && settings.low_memory_cpu
                && !menu.match_requested
            {
                vision.release(true);
            }
            let complete = result?;
            if menu.in_lobby && !menu.matches.complete() {
                vision.release(false);
                self.strategy.leave_match();
                if self.await_lobby.is_some() && input.enabled()? {
                    self.await_lobby = None;
                }
            }
            if complete {
                if let Some(r) = recorder {
                    r.submit(json!({"type":"frame","time":at,"captured":stamp,"entry":index+1,"game_mode":game_mode,
                        "state":"Queue complete","phase":"complete","decision":decision}),Some(&raw));
                }
                let report = Report {
                    goals: menu.matches.goals.clone(),
                    captured_at: stamp,
                    game_mode: menu.game_mode.clone(),
                    ..Report::default()
                };
                session.publish(
                    "Queue complete",
                    "complete",
                    None,
                    Picture {
                        frame,
                        objects,
                        path: Vec::new(),
                        aim: None,
                    },
                    report,
                );
                return Ok(None);
            }
            if menu.action.as_ref().is_some_and(|a| a.sends_input()) {
                delivery = "Menu input sent";
                if menu.match_requested && !device.cancel.stopped() {
                    vision.prepare_battle()?;
                }
            }
            state = menu.state.clone();
            phase = if menu.reconnecting {
                "reconnecting"
            } else if menu.matches.complete() {
                "returning-lobby"
            } else if menu.selection.is_some() {
                "selection"
            } else {
                menu.player_phase.unwrap_or("menu")
            };
        }
        let p = menu.matches.progress;
        let progress = if menu.matches.complete() {
            String::new()
        } else {
            format!(
                "Queue {}/{}, {} matches, {} wins",
                p.index + 1,
                settings.queue.len(),
                p.count,
                p.wins
            )
        };
        let sample_time = now();
        let timings = Timings {
            vision_ms,
            decision_ms,
            ocr_ms: if check_intro || !battle {
                menu.ocr_ms
            } else {
                None
            },
            arrival_age_ms: ((cycle_start - stamp) * 1000.).round_ties_even() as i64,
            capture: counters.backend,
            capture_size: [raw.w, raw.h],
            provider: vision.provider().name(),
            decoded: counters.decoded,
            captured: counters.captured,
            used: counters.used,
            sample_time,
            capture_started,
        };
        let report = Report {
            latency: (sample_time - stamp) * 1000.,
            captured_at: stamp,
            delivery,
            progress,
            timings: Some(timings),
            queue_index: (!menu.matches.complete()).then_some(p.index),
            trophies: menu.matches.trophies,
            goals: menu.matches.goals.clone(),
            game_mode: menu.game_mode.clone(),
            matches: Some(p.count),
            wins: Some(p.wins),
        };
        if let Some(r) = recorder
            && r.accepting()
        {
            r.submit(json!({"type":"frame","time":at,"captured":stamp,"entry":index+1,"game_mode":game_mode,
                "showdown_hud":menu.showdown_hud,"decision":decision,"objects":objects,"state":state,
                "phase":phase,"delivery":delivery,"provider":vision.provider().name()}),Some(&raw));
        }
        session.publish(
            &state,
            phase,
            menu.selection.clone(),
            Picture {
                frame,
                objects,
                path: decision.path,
                aim: decision.aim,
            },
            report,
        );
        if battle && at - menu.last_read >= 15. {
            menu.reader.suspend(settings.low_memory_cpu);
        }
        let fps = if battle && !intro || phase == "waiting-player" {
            settings.combat_fps
        } else if menu.opening_reward() {
            settings.menu_fps.max(5)
        } else {
            settings.menu_fps
        };
        Ok(Some(cycle_start + 1. / fps as f64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collecting_final_rewards_extends_the_lobby_wait_within_a_fixed_limit() {
        let mut returning = LobbyReturn::new(30.);
        assert_eq!(returning.deadline(), 55.);
        returning.last_reward = 50.;
        assert_eq!(returning.deadline(), 75.);
        returning.last_reward = 146.;
        assert_eq!(returning.deadline(), 150.);
    }
}
