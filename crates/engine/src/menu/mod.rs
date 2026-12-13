mod correlation;
mod lobby;
mod progress;
mod projection;
mod rewards;
mod templates;

use crate::{
    frame::Frame,
    history::matches::Matches,
    hud::Hsv,
    ocr::{Reader, Word, words},
    settings::{DUO, Point, Region, SOLO, TRIO},
    vision::Detection,
};
use anyhow::Result;
pub use lobby::{Action, Lobby, Phase};
pub use rewards::Gesture;
use rewards::Reward;
use serde::Serialize;
use std::{sync::Arc, time::Instant};
pub use templates::{Screen, Templates};

pub const HOLD_SECONDS: f64 = 8.;
const MENU_INTERVAL: f64 = 0.65;
const INTRO_INTERVAL: f64 = 0.2;
const NEVER: f64 = f64::NEG_INFINITY;
const BACK: Point = [100. / 1920., 60. / 1080.];
const PROCEED: Point = [1660. / 1920., 980. / 1080.];

pub trait Input {
    fn enabled(&mut self) -> Result<bool>;
    fn tap(&mut self, p: Point) -> Result<()>;
    fn text(&mut self, s: &str) -> Result<()>;
    fn enter(&mut self) -> Result<()>;
    fn keyboard(&mut self) -> Result<bool>;
    fn reward(&mut self, action: Gesture) -> Result<Option<f64>>;
    fn confirmed(&mut self, id: &str) -> bool;
    fn sent_at(&self) -> Option<f64>;
    fn history_busy(&mut self) {}
}

pub trait Recognition {
    fn read(&mut self, image: &Frame) -> Result<Arc<[Word]>>;
    fn trophies(&mut self, image: &Frame, region: Region) -> Result<Option<u64>>;
}

impl Recognition for Reader {
    fn read(&mut self, image: &Frame) -> Result<Arc<[Word]>> {
        Reader::read(self, image)
    }
    fn trophies(&mut self, image: &Frame, region: Region) -> Result<Option<u64>> {
        Reader::trophies(self, image, region)
    }
}

#[derive(Clone, Debug, Serialize, serde::Deserialize)]
pub struct Selection {
    pub id: String,
    pub brawler: String,
}

struct Intro {
    pending: bool,
    clear: Option<f64>,
    last: f64,
    retry: bool,
}

impl Default for Intro {
    fn default() -> Self {
        Self {
            pending: false,
            clear: None,
            last: NEVER,
            retry: false,
        }
    }
}

pub struct Menu<R = Reader> {
    pub reader: R,
    pub matches: Matches,
    pub lobby: Lobby,
    templates: Templates,
    pub game_mode: String,
    pub showdown_hud: bool,
    intro: Intro,
    pub in_lobby: bool,
    pub friendly_match: bool,
    pub blocked: bool,
    pub last_read: f64,
    pub ocr_ms: Option<f64>,
    pub reconnecting: bool,
    pub restart_requested: bool,
    pub player_phase: Option<&'static str>,
    pub selection: Option<Selection>,
    pub match_requested: bool,
    pub state: String,
    pub action: Option<Action>,
    pub outcome: Option<String>,
    pub trophy_sample: Option<(usize, Option<u64>)>,
    pub rematch: Option<(usize, f64)>,
    after_match: Option<(i64, f64, Option<u64>)>,
    reward: Reward,
    screen: Option<Screen>,
    screen_at: f64,
    result_scan_at: f64,
    next_scan: f64,
    next_capture: f64,
    next_login_retry: f64,
    last_progress: Option<f64>,
    last_player: Option<f64>,
    result_seen: f64,
    result_since: Option<f64>,
    rematch_started: Option<f64>,
    idle_at: f64,
    idle_checks: u32,
    manual_index: Option<usize>,
}

impl<R: Recognition> Menu<R> {
    pub(crate) fn release_templates(&mut self) {
        self.clear_reward();
        self.templates.clear();
        self.screen_at = NEVER;
        self.result_scan_at = NEVER;
        self.screen = None;
    }

    pub(crate) fn reconnected(self) -> Self {
        Self::new(self.reader, self.matches, self.templates)
    }

    pub fn new(reader: R, matches: Matches, templates: Templates) -> Self {
        Self {
            game_mode: matches.settings.game_mode.clone(),
            reader,
            matches,
            templates,
            lobby: Lobby::default(),
            showdown_hud: false,
            intro: Intro::default(),
            in_lobby: false,
            friendly_match: false,
            blocked: false,
            last_read: NEVER,
            ocr_ms: None,
            reconnecting: false,
            restart_requested: false,
            player_phase: None,
            selection: None,
            match_requested: false,
            state: "Reading menu".into(),
            action: None,
            outcome: None,
            trophy_sample: None,
            rematch: None,
            after_match: None,
            reward: Reward::Idle,
            screen: None,
            screen_at: NEVER,
            result_scan_at: NEVER,
            next_scan: NEVER,
            next_capture: NEVER,
            next_login_retry: NEVER,
            last_progress: None,
            last_player: None,
            result_seen: NEVER,
            result_since: None,
            rematch_started: None,
            idle_at: NEVER,
            idle_checks: 0,
            manual_index: None,
        }
    }

    pub fn reset_lobby(&mut self) {
        self.clear_reward();
        self.showdown_hud = false;
        self.blocked = false;
        self.lobby = Lobby::default();
        self.intro = Intro::default();
        self.last_player = None;
        self.player_phase = None;
        self.last_progress = None;
        self.screen = None;
        self.screen_at = NEVER;
        self.result_scan_at = NEVER;
        self.idle_at = NEVER;
        self.idle_checks = 0;
        self.result_since = None;
        self.rematch_started = None;
        self.restart_requested = false;
        self.selection = None;
        self.trophy_sample = None;
        self.rematch = None;
        self.after_match = None;
        self.manual_index = None;
    }

    pub fn waiting_for_selection(&self) -> bool {
        !self.matches.complete()
            && self.matches.entry().manual_selection
            && self.manual_index != Some(self.matches.progress.index)
    }

    fn showdown(&self) -> bool {
        matches!(self.game_mode.as_str(), SOLO | DUO | TRIO)
            || self.game_mode == "auto" && self.showdown_hud
    }

    pub fn in_showdown(&mut self, objects: &[Detection]) -> bool {
        let seen = |label: &str| objects.iter().any(|o| o.label == label);
        if self.game_mode == "auto" && seen("power_cube") && seen("player") && !seen("ball") {
            self.showdown_hud = true;
        }
        self.showdown()
    }

    fn read(&mut self, frame: &Frame) -> Result<Arc<[Word]>> {
        let start = Instant::now();
        let words = self.reader.read(frame)?;
        self.ocr_ms = Some((start.elapsed().as_secs_f64() * 100000.).round() / 100.);
        Ok(words)
    }

    fn count(&mut self, frame: &Frame, words: &[Word]) -> Result<Option<u64>> {
        let region = self.matches.settings.trophy_region;
        if let Some(value) = words::trophies(words, region) {
            return Ok(Some(value));
        }
        let start = Instant::now();
        let value = self.reader.trophies(frame, region)?;
        *self.ocr_ms.get_or_insert(0.) += (start.elapsed().as_secs_f64() * 100000.).round() / 100.;
        Ok(value)
    }

    fn note_intro(&mut self, words: &[Word]) -> bool {
        if self.game_mode == "auto" {
            let hud = words
                .iter()
                .filter(|w| w.point[0] < 0.35 && w.point[1] < 0.18)
                .map(|w| w.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            if [
                "teams left",
                "brawlers left",
                "equipes restantes",
                "survivants restants",
            ]
            .iter()
            .any(|s| hud.contains(s))
            {
                self.showdown_hud = true;
            }
        }
        if !words::intro(words) {
            return false;
        }
        if self.matches.settings.game_mode == "auto"
            && let Some(title) = title_at(words, [0.35, 0.35, 0.65, 0.58])
        {
            self.game_mode = title.into();
        }
        self.intro.pending = true;
        self.intro.clear = None;
        true
    }

    pub fn wait_for_intro(
        &mut self,
        frame: &Frame,
        stamp: f64,
        clock: impl FnOnce() -> f64,
    ) -> Result<bool> {
        if self.matches.start.is_some() || std::mem::take(&mut self.intro.retry) {
            return Ok(false);
        }
        if stamp - self.intro.last >= INTRO_INTERVAL {
            let words = self.read(frame)?;
            let found = self.note_intro(&words);
            let finished = clock();
            if !found
                && self.intro.pending
                && stamp - *self.intro.clear.get_or_insert(stamp) >= INTRO_INTERVAL
            {
                self.intro = Intro::default();
            }
            self.intro.last = finished;
            self.intro.retry =
                !self.intro.pending && finished - stamp >= self.matches.settings.max_frame_age;
        }
        Ok(self.intro.pending)
    }

    fn scan(&mut self, frame: &Frame, stamp: f64, playing: bool) -> Result<()> {
        if stamp <= self.screen_at {
            return Ok(());
        }
        let elapsed = stamp - self.screen_at;
        if playing && self.screen.is_none() && elapsed < 2. {
            if stamp - self.result_scan_at >= 0.3 {
                self.result_scan_at = stamp;
                self.screen = self.templates.find(frame, Some("result"))?;
                if self.screen.is_some() {
                    self.screen_at = stamp;
                }
            }
        } else if elapsed >= 0.5
            || self.reward.active()
            || self.screen_at < self.next_capture && stamp >= self.next_capture
            || self.screen.is_some() && stamp >= self.next_scan
        {
            self.screen = self.templates.find(frame, None)?;
            self.screen_at = stamp;
            self.result_scan_at = stamp;
        }
        Ok(())
    }

    fn playing(&self, stamp: f64) -> bool {
        self.matches.start.is_some()
            && self
                .last_player
                .is_some_and(|t| (0.0..0.5).contains(&(stamp - t)))
    }

    pub(crate) fn inspect<T>(
        &mut self,
        frame: &Frame,
        stamp: f64,
        connection: bool,
        pool: Option<&rayon::ThreadPool>,
        analyze: impl FnOnce() -> Result<T>,
    ) -> Result<Option<T>>
    where
        R: Send,
    {
        if let Some(pool) = pool
            && !connection
            && !self.matches.complete()
            && !self.lobby.selecting()
            && self.screen.is_none()
            && self.playing(stamp)
            && stamp - self.result_scan_at >= 0.3
        {
            let mut active = Ok(false);
            let result = pool.in_place_scope(|scope| {
                scope.spawn(|_| active = self.needs_vision(frame, stamp, false));
                analyze()
            });
            return if active? { result.map(Some) } else { Ok(None) };
        }
        self.needs_vision(frame, stamp, connection)?
            .then(analyze)
            .transpose()
    }

    pub(crate) fn needs_vision(
        &mut self,
        frame: &Frame,
        stamp: f64,
        connection: bool,
    ) -> Result<bool> {
        if self.matches.complete() || self.lobby.selecting() || connection {
            return Ok(false);
        }
        self.scan(frame, stamp, self.playing(stamp))?;
        Ok(self.screen.as_ref().is_none_or(|s| s.group == "showdown"))
    }

    fn classify(&mut self, frame: &Frame, stamp: f64) -> Result<Option<Screen>> {
        self.scan(frame, stamp, false)?;
        if let Some(s) = &self.screen
            && s.group == "showdown"
        {
            if self.friendly_match {
                return Ok(None);
            }
            if !self.matches.settings.press_showdown_exit {
                return Ok(Some(Screen {
                    group: "passive".into(),
                    label: "Waiting for Showdown to end".into(),
                    point: None,
                }));
            }
        }
        Ok(self.screen.clone())
    }

    fn idle(&mut self, frame: &Frame, now: f64, recognized: bool) -> usize {
        if recognized {
            self.idle_checks = 0;
            self.idle_at = now;
            return 0;
        }
        if now - self.idle_at < 2.8 {
            return 0;
        }
        self.idle_at = now;
        let (x0, x1) = (460 * frame.w / 1920, 1460 * frame.w / 1920);
        let (y0, y1) = (400 * frame.h / 1080, 675 * frame.h / 1080);
        let colors = [
            Hsv(0, 10, 0, 22, 0, 42),
            Hsv(0, 10, 0, 22, 0, 90),
            Hsv(0, 118, 0, 66, 0, 46),
        ];
        let mut counts = [0usize; 3];
        for y in y0..y1 {
            for p in frame.row(y)[3 * x0..3 * x1].as_chunks::<3>().0 {
                if p[1] > 90 {
                    continue;
                }
                for (n, c) in counts.iter_mut().zip(colors) {
                    *n += c.matches(p) as usize;
                }
            }
        }
        let matches = counts
            .iter()
            .filter(|&&n| n * 275 > (x1 - x0) * (y1 - y0) * 75)
            .count();
        if matches > 0 {
            self.idle_checks = self.idle_checks.saturating_add(1);
        } else {
            self.idle_checks = 0;
        }
        if self.idle_checks >= 3 { matches } else { 0 }
    }

    pub fn player_seen(&mut self, stamp: f64) {
        self.blocked = false;
        self.last_player = Some(stamp);
        self.last_progress = Some(stamp);
        self.idle_checks = 0;
        self.player_phase = None;
        self.result_seen = NEVER;
        self.result_since = None;
        self.rematch_started = None;
        self.trophy_sample = None;
        self.rematch = None;
        self.reconnecting = false;
    }
}

fn title_at(words: &[Word], area: Region) -> Option<&'static str> {
    let inside = words
        .iter()
        .filter(|w| w.inside(area))
        .cloned()
        .collect::<Vec<_>>();
    words::game_mode(&inside)
}
#[cfg(test)]
mod tests;
