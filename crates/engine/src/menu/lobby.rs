use super::Screen;
use crate::{
    ocr::{
        Word,
        words::{self, find},
    },
    settings::Point,
};
use anyhow::{Result, bail};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Home,
    List,
    Confirm,
    Search,
    Filtered,
    Return,
}

#[derive(Clone, Debug)]
pub struct Action {
    pub state: String,
    pub point: Option<Point>,
    pub text: Option<String>,
}

impl Action {
    pub fn status(label: impl Into<String>) -> Self {
        Self {
            state: label.into(),
            point: None,
            text: None,
        }
    }
    pub fn sends_input(&self) -> bool {
        self.point.is_some() || self.text.is_some()
    }
}

#[derive(Clone)]
pub struct Lobby {
    pub phase: Phase,
    pub selected: String,
    pending: String,
    pub at: f64,
    phase_since: f64,
    target: String,
    selection_started: Option<f64>,
}

impl Default for Lobby {
    fn default() -> Self {
        Self {
            phase: Phase::Home,
            selected: String::new(),
            pending: String::new(),
            at: f64::NEG_INFINITY,
            phase_since: 0.,
            target: String::new(),
            selection_started: None,
        }
    }
}

pub fn home(words: &[Word]) -> Option<Point> {
    find(words, &["play", "jouer"], [0.53, 0.62, 1., 1.]).map(|w| w.point)
}

impl Lobby {
    pub fn selecting(&self) -> bool {
        self.phase != Phase::Home
    }
    pub fn returned(&mut self, desired: &str, now: f64) {
        if self.phase == Phase::Return && self.pending == desired && now - self.phase_since <= 18. {
            self.selected = std::mem::take(&mut self.pending);
            self.phase = Phase::Home;
            self.selection_started = None;
        }
    }
    pub fn collection_open(&mut self) {
        self.selected.clear();
        if self.phase == Phase::Return {
            self.pending.clear();
            self.phase = Phase::List;
        }
    }
    pub fn confirmation(&self, words: &[Word], desired: &str, header: bool) -> Option<Point> {
        if header || !matches!(self.phase, Phase::Home | Phase::Confirm) {
            return None;
        }
        let button = find(
            words,
            &["select", "selectionner", "choisir"],
            [0., 0.65, 0.42, 1.],
        )?;
        (words::brawler(words, desired, [0., 0.02, 0.85, 0.48], false).is_some()
            || self.phase == Phase::Confirm
                && words::brawler(words, desired, [0.04, 0.12, 0.45, 0.27], true).is_some())
        .then_some(button.point)
    }
    pub fn action(&mut self, now: f64, state: &str, point: Option<Point>) -> Action {
        self.at = now;
        Action {
            state: state.into(),
            point,
            text: None,
        }
    }
    fn switch(&mut self, phase: Phase, now: f64) {
        self.phase = phase;
        self.phase_since = now;
    }
    fn card(&mut self, now: f64, name: &str, word: &Word) -> Action {
        self.switch(Phase::Confirm, now);
        self.selected.clear();
        self.action(now, name, Some(word.point))
    }

    pub fn dismiss(&mut self, words: &[Word], now: f64, known: bool) -> Action {
        if now - self.at < 1.2 {
            return Action::status("Waiting");
        }
        if (known
            || words::result(words, false).is_some()
            || find(words, &["play again", "rejouer"], words::ALL).is_some())
            && let Some(w) = find(words, &words::DISMISS, [0., 0.5, 1., 1.])
        {
            return self.action(now, "Dismiss results", Some(w.point));
        }
        Action::status("Reading menu")
    }

    pub fn act(
        &mut self,
        words: &[Word],
        name: &str,
        now: f64,
        outcome: bool,
        mut template: impl FnMut(&str) -> Result<Option<Screen>>,
        keyboard: impl FnOnce() -> Result<bool>,
    ) -> Result<Action> {
        if self.target != name {
            self.target = name.into();
            self.selection_started = None;
            self.phase = Phase::Home;
            self.pending.clear();
        }
        if self.selected != name && self.selection_started.is_some_and(|t| now - t >= 35.) {
            bail!("Could not select {name}. Return to the brawler lobby and try again.");
        }
        if now - self.at < 1.2 {
            return Ok(Action::status("Waiting"));
        }
        if !matches!(self.phase, Phase::Home | Phase::List) && now - self.phase_since > 18. {
            self.phase = Phase::Home;
            self.pending.clear();
        }
        if !outcome && let Some(play) = home(words) {
            if !name.is_empty() && self.selected != name {
                self.selection_started.get_or_insert(now);
                if self.phase == Phase::List && now - self.phase_since < 3. {
                    return Ok(Action::status("Opening brawlers"));
                }
                if let Some(button) = find(words, &words::COLLECTION, [0., 0.18, 0.4, 0.8]) {
                    self.switch(Phase::List, now);
                    let [x, y] = button.point;
                    return Ok(self.action(
                        now,
                        "Choose a brawler",
                        Some([x, (y - 0.045).max(0.18)]),
                    ));
                }
                return Ok(Action::status("Brawlers button not found"));
            }
            self.phase = Phase::Home;
            return Ok(self.action(now, "Start match", Some(play)));
        }
        if !name.is_empty() && !outcome {
            let header = words::collection(words);
            if let Some(button) = self.confirmation(words, name, header) {
                self.pending = name.into();
                self.switch(Phase::Return, now);
                self.selection_started.get_or_insert(now);
                return Ok(self.action(now, "Confirm brawler", Some(button)));
            }
            let retry = self.phase == Phase::Confirm && now - self.phase_since >= 2.4;
            if (matches!(self.phase, Phase::Home | Phase::List) || retry)
                && (header || template("collection")?.is_some())
            {
                self.phase = Phase::List;
                self.selection_started.get_or_insert(now);
                if let Some(card) = words::brawler(words, name, [0.02, 0.16, 0.98, 0.95], false) {
                    return Ok(self.card(now, name, card));
                }
                let point = match find(words, &words::SEARCH, [0.55, 0., 1., 0.15]) {
                    Some(button) => Some(button.point),
                    None => template("search")?.and_then(|s| s.point),
                };
                if point.is_some() {
                    self.switch(Phase::Search, now);
                    return Ok(self.action(now, "Search for brawler", point));
                }
            }
            if self.phase == Phase::Search {
                let field = find(words, &words::SEARCH, [0., 0., 1., 0.18]);
                let keys = find(
                    words,
                    &["space", "espace", "english us", "francais"],
                    [0.2, 0.75, 0.8, 1.],
                )
                .is_some()
                    && find(words, &["123", "done", "ok", "search"], [0., 0.75, 1., 1.]).is_some();
                if keys
                    || field.is_some() && !header && template("collection")?.is_none()
                    || keyboard()?
                {
                    self.switch(Phase::Filtered, now);
                    let mut action = self.action(now, "Enter name", None);
                    action.text = Some(name.into());
                    return Ok(action);
                }
            }
            if self.phase == Phase::Filtered
                && let Some(card) = words::brawler(words, name, [0.02, 0.16, 0.98, 0.85], false)
            {
                return Ok(self.card(now, name, card));
            }
        }
        let action = self.dismiss(words, now, outcome);
        if action.point.is_none() && self.phase == Phase::Confirm {
            return Ok(Action::status(format!("Verifying {name}")));
        }
        Ok(action)
    }
}
