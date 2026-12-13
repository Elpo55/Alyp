use super::{
    Action, BACK, Gesture, Input, Intro, MENU_INTERVAL, Menu, NEVER, PROCEED, Phase, Recognition,
    Reward, Screen, Selection, lobby, title_at,
};
use crate::{
    frame::Frame,
    history::is_win,
    ocr::{Word, words},
    settings::{Point, TRIO, brawler_key},
};
use anyhow::Result;
use rusqlite::ErrorCode;
use uuid::Uuid;

fn save<T>(input: &mut dyn Input, mut operation: impl FnMut() -> Result<T>) -> Result<T> {
    match operation() {
        Err(e)
            if e.downcast_ref::<rusqlite::Error>().is_some_and(|e| {
                matches!(
                    e.sqlite_error_code(),
                    Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
                )
            }) =>
        {
            input.history_busy();
            operation()
        }
        result => result,
    }
}

impl<R: Recognition> Menu<R> {
    fn sent(&mut self, input: &dyn Input, now: f64) -> f64 {
        if let Some(sent) = input.sent_at() {
            self.next_capture = sent + 0.35;
            sent
        } else {
            now
        }
    }

    fn tap(&mut self, input: &mut dyn Input, point: Point, now: f64) -> Result<f64> {
        input.tap(point)?;
        self.action = Some(Action {
            state: self.state.clone(),
            point: Some(point),
            text: None,
        });
        Ok(self.sent(input, now))
    }

    fn dismiss(
        &mut self,
        input: &mut dyn Input,
        label: &str,
        point: Option<Point>,
        now: f64,
    ) -> Result<()> {
        self.selection = None;
        self.trophy_sample = None;
        self.state = label.into();
        if let Some(p) = point
            && now - self.lobby.at >= 1.
        {
            if !input.enabled()? {
                self.state = "Menu input suspended".into();
                return Ok(());
            }
            self.lobby.at = now;
            self.next_scan = now + 1.;
            self.tap(input, p, now)?;
        }
        Ok(())
    }

    fn handle_obstruction(
        &mut self,
        input: &mut dyn Input,
        screen: &Screen,
        now: f64,
    ) -> Result<bool> {
        match screen.group.as_str() {
            "drop" | "hold" => {
                self.state = screen.label.clone();
                if let Some(point) = screen.point
                    && now - self.lobby.at >= 1.
                    && input.enabled()?
                    && let Some(sent) = input.reward(if screen.group == "drop" {
                        Gesture::Drop(point)
                    } else {
                        Gesture::Hold(point)
                    })?
                {
                    self.reward = Reward::Granted(sent);
                    self.lobby.at = sent;
                    self.next_capture = sent + 0.35;
                    self.action = Some(Action {
                        state: self.state.clone(),
                        point: Some(point),
                        text: None,
                    });
                }
            }
            "exit" | "showdown" | "overlay" | "daily" | "passive" => {
                self.dismiss(input, &screen.label, screen.point, now)?;
                if screen.group == "daily" && self.action.is_some() {
                    self.reward = Reward::Granted(now);
                }
            }
            "collection" | "search"
                if self.matches.complete()
                    || self.reconnecting
                    || (!self.waiting_for_selection()
                        && self.matches.entry().brawler.is_empty()) =>
            {
                self.dismiss(input, "Close brawler selection", Some(BACK), now)?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn handle_login(
        &mut self,
        input: &mut dyn Input,
        retry: Option<Point>,
        now: f64,
    ) -> Result<()> {
        self.idle_checks = 0;
        self.trophy_sample = None;
        if !self.reconnecting {
            self.reset_lobby();
            self.reconnecting = true;
        }
        self.state = "Brawl Stars connection lost".into();
        if let Some(point) = retry
            && now >= self.next_login_retry
            && input.enabled()?
        {
            self.state = "Retrying Brawl Stars login".into();
            self.next_login_retry = self.tap(input, point, now)? + 5.;
        }
        Ok(())
    }

    fn progress_stalled(&mut self, group: &str, now: f64, input: &mut dyn Input) -> Result<bool> {
        if group == "result" {
            if now - *self.result_since.get_or_insert(now) >= 35. && input.enabled()? {
                self.restart_requested = true;
            }
        } else {
            self.result_since = None;
        }
        if !matches!(group, "" | "result" | "passive") {
            self.rematch_started = None;
        } else if self.rematch_started.is_some_and(|t| now - t >= 25.) && input.enabled()? {
            self.restart_requested = true;
        }
        Ok(self.restart_requested)
    }

    fn after_match(
        &mut self,
        frame: &Frame,
        words: &[Word],
        friendly: bool,
        previous: Option<(i64, f64, Option<u64>)>,
        input: &mut dyn Input,
        now: f64,
    ) -> Result<bool> {
        let Some((id, name)) = self.matches.pending_trophies.clone() else {
            return Ok(false);
        };
        if !self.in_lobby || self.lobby.selected.is_empty() {
            return Ok(false);
        }
        let key = brawler_key(&name);
        if friendly || brawler_key(&self.lobby.selected) != key {
            self.matches.pending_trophies = None;
            return Ok(false);
        }
        let count = self.count(frame, words)?;
        let first = previous
            .filter(|(match_id, ..)| *match_id == id)
            .map_or(now, |(_, start, _)| start);
        let sample = (id, first, count);
        if let Some(value) = count
            && previous == Some(sample)
            && input.enabled()?
        {
            save(input, || self.matches.confirm_trophies(value as i64))?;
            if !self.matches.complete() && brawler_key(&self.matches.entry().brawler) == key {
                self.trophy_sample = Some((self.matches.progress.index, count));
            }
        } else if now - first >= 3. {
            self.matches.pending_trophies = None;
        } else {
            self.after_match = Some(sample);
            self.state = "Reading post-match trophies".into();
            return Ok(true);
        }
        Ok(false)
    }

    fn manual_selection(&mut self, input: &mut dyn Input, allowed: bool, transition: bool) -> bool {
        let waiting = self.waiting_for_selection();
        if !(waiting && allowed && self.in_lobby) {
            self.selection = None;
        }
        if !waiting || transition {
            return false;
        }
        self.trophy_sample = None;
        let name = &self.matches.entry().brawler;
        self.state = format!("Select {name} in Brawl Stars");
        if !allowed || !self.in_lobby {
            return true;
        }
        let selection = self.selection.get_or_insert_with(|| Selection {
            id: Uuid::new_v4().simple().to_string(),
            brawler: name.clone(),
        });
        if !input.confirmed(&selection.id) {
            return true;
        }
        self.manual_index = Some(self.matches.progress.index);
        self.lobby.selected = name.clone();
        self.selection = None;
        false
    }

    fn check_goal(
        &mut self,
        frame: &Frame,
        words: &[Word],
        input: &mut dyn Input,
        allowed: bool,
        friendly: bool,
    ) -> Result<Option<bool>> {
        let entry = self.matches.entry();
        let targeted = entry.trophies > 0;
        let matching = entry.brawler.is_empty()
            || brawler_key(&self.lobby.selected) == brawler_key(&entry.brawler);
        if !self.in_lobby
            || friendly
            || !matching
            || !targeted && (entry.brawler.is_empty() || self.matches.trophy_recorded)
        {
            self.trophy_sample = None;
            return Ok(None);
        }
        let value = self.count(frame, words)?;
        let index = self.matches.progress.index;
        let sample = (index, value);
        if value.is_none() || self.trophy_sample != Some(sample) {
            self.trophy_sample = Some(sample);
            if targeted || value.is_some() {
                self.state = if value.is_none() {
                    "Cannot read trophies. Check the trophy counter region in Settings."
                } else {
                    "Reading trophies"
                }
                .into();
                return Ok(Some(false));
            }
        } else if allowed && input.enabled()? {
            let completed = save(input, || {
                self.matches.record_trophies(value.unwrap() as i64, true)
            })?;
            if index != self.matches.progress.index {
                self.trophy_sample = None;
                if completed {
                    self.state = "Queue complete".into();
                }
                return Ok(Some(completed));
            }
        }
        Ok(None)
    }

    fn execute(
        &mut self,
        frame: &Frame,
        words: &[Word],
        input: &mut dyn Input,
        context: Context<'_>,
    ) -> Result<()> {
        let Context {
            now,
            screen,
            transition,
            connection,
            home,
        } = context;
        let group = screen.map_or("", |s| s.group.as_str());
        let mut lobby = self.lobby.clone();
        let result = group == "result";
        let can_repeat = self
            .rematch
            .is_some_and(|(entry, _)| entry == self.matches.progress.index)
            && now - lobby.at >= if result { 3. } else { 1.2 };
        let again = if can_repeat && self.rematch.is_some_and(|(_, time)| now - time <= 8.) {
            words::find(words, &["play again", "rejouer"], [0., 0.5, 1., 1.])
        } else {
            None
        };
        let mut action = if can_repeat && (result || again.is_some()) {
            let point = if result {
                Some([1300. / 1920., 990. / 1080.])
            } else {
                again.map(|w| w.point)
            };
            lobby.action(now, "Play again after win", point)
        } else if result {
            if self.rematch_started.is_none() && now - lobby.at >= 3. {
                lobby.action(now, "Dismiss results", screen.and_then(|s| s.point))
            } else {
                Action::status("Dismiss results")
            }
        } else if self.matches.complete()
            || transition && self.outcome.is_none()
            || self.reconnecting
        {
            lobby.dismiss(words, now, transition)
        } else {
            let entry = self.matches.entry();
            let desired = if entry.manual_selection {
                ""
            } else {
                &entry.brawler
            };
            let missing = group == "lobby" && !home;
            let mut action = lobby.act(
                if missing { &[] } else { words },
                desired,
                now,
                self.outcome.is_some(),
                |group| self.templates.find(frame, Some(group)),
                || input.keyboard(),
            )?;
            if missing && let Some(s) = screen {
                action.state = s.label.clone();
            }
            action
        };
        if screen.is_none()
            && self.outcome.is_none()
            && !home
            && !self.lobby.selecting()
            && !connection
            && !action.sends_input()
            && self.last_progress.is_some_and(|t| now - t >= 8.)
        {
            self.last_progress = Some(now);
            action = lobby.action(now, "Continue after no detections", Some(PROCEED));
        }
        if action.sends_input() && !input.enabled()? {
            self.state = "Menu input suspended".into();
            return Ok(());
        }
        self.state = action.state.clone();
        if let Some(point) = action.point {
            input.tap(point)?;
            self.match_requested =
                matches!(self.state.as_str(), "Start match" | "Play again after win");
            if self.matches.settings.game_mode == "auto" && self.state == "Start match" {
                self.game_mode = title_at(words, [0.38, 0.8, 0.73, 1.])
                    .unwrap_or("auto")
                    .into();
            }
            if self.state == "Play again after win" {
                self.rematch = None;
                self.rematch_started = Some(now);
            }
        }
        if let Some(text) = action.text.as_deref() {
            input.text(text)?;
        }
        self.lobby = lobby;
        if action.text.is_some() && input.enabled()? {
            input.enter()?;
        }
        if action.sends_input() {
            self.sent(input, now);
        }
        self.action = Some(action);
        Ok(())
    }
}

struct Context<'a> {
    screen: Option<&'a Screen>,
    now: f64,
    transition: bool,
    connection: bool,
    home: bool,
}

impl<R: Recognition> Menu<R> {
    pub fn evaluate(
        &mut self,
        frame: &Frame,
        input: &mut dyn Input,
        now: f64,
        stamp: f64,
        connection: bool,
    ) -> Result<bool> {
        self.action = None;
        self.outcome = None;
        self.match_requested = false;
        self.in_lobby = false;
        self.intro.clear = None;
        if !connection
            && !self.reconnecting
            && !self.lobby.selecting()
            && self.matches.start.is_some()
            && self
                .last_player
                .is_some_and(|t| stamp > t && stamp - t < 0.18)
        {
            self.state = "Locating player".into();
            self.player_phase = Some("waiting-player");
            self.ocr_ms = None;
            return Ok(false);
        }
        if self.player_phase == Some("waiting-player") || connection && self.player_phase.is_some()
        {
            self.player_phase = None;
            self.state = "Reading menu".into();
        }
        if now < self.next_scan || stamp < self.next_capture {
            return Ok(false);
        }
        self.next_scan = now + MENU_INTERVAL;
        let previous = self.after_match.take();
        self.blocked = false;
        self.player_phase = None;
        let mut screen = if connection {
            None
        } else {
            self.classify(frame, stamp)?
        };
        let mut read = None;
        if screen
            .as_ref()
            .is_some_and(|s| s.group == "exit" && s.point == Some(BACK))
            && matches!(self.lobby.phase, Phase::Home | Phase::Confirm)
            && !self.matches.complete()
            && !self.reconnecting
            && !self.waiting_for_selection()
            && !self.matches.entry().brawler.is_empty()
        {
            self.last_read = now;
            let words = self.read(frame)?;
            if self
                .lobby
                .confirmation(
                    &words,
                    &self.matches.entry().brawler,
                    words::collection(&words),
                )
                .is_some()
            {
                screen = None;
            }
            read = Some(words);
        }
        let group = screen.as_ref().map_or("", |s| s.group.as_str());
        if !connection && self.open_reward(frame, input, screen.as_ref(), now)? {
            return Ok(false);
        }
        if self.progress_stalled(group, now, input)? {
            return Ok(false);
        }
        if self.last_progress.is_none() || screen.is_some() {
            self.last_progress = Some(now);
        }
        if let Some(s) = &screen {
            self.idle(frame, now, true);
            if self.handle_obstruction(input, s, now)? {
                return Ok(false);
            }
        }
        self.last_read = now;
        let words = match read {
            Some(w) => w,
            None => self.read(frame)?,
        };
        if let Some(retry) = words::login(&words) {
            self.handle_login(input, retry, now)?;
            return Ok(false);
        }
        if screen.is_none() {
            let attempts = self.idle(frame, now, !words.is_empty() && !connection);
            if attempts > 0 {
                self.state = "Reconnecting after idle".into();
                for _ in 0..attempts {
                    for [x, y] in [[463., 633.], [553., 628.], [565., 650.]] {
                        if !input.enabled()? {
                            return Ok(false);
                        }
                        self.tap(input, [x / 1920., y / 1080.], now)?;
                    }
                }
                self.last_progress = Some(now);
                self.next_capture = input.sent_at().unwrap_or(now) + 0.35;
                return Ok(false);
            }
        }
        let mut outcome = match &screen {
            Some(s) if group == "result" => Some(s.label.clone()),
            None => words::result(&words, self.showdown()),
            _ => None,
        };
        if screen.is_none() && outcome.is_none() && !self.reconnecting {
            if !connection
                && !self.matches.complete()
                && self.matches.start.is_none()
                && self.note_intro(&words)
            {
                self.last_progress = Some(now);
                self.state = "Waiting for match to start".into();
                self.player_phase = Some("match-intro");
                return Ok(false);
            }
            if self.matches.start.is_some() && words::respawn(&words) {
                self.last_progress = Some(now);
                self.state = "Waiting to respawn".into();
                self.player_phase = Some("respawning");
                return Ok(false);
            }
        }
        let home = matches!(group, "" | "lobby") && lobby::home(&words).is_some();
        self.in_lobby = home && outcome.is_none();
        if self.in_lobby {
            self.showdown_hud = false;
            self.last_progress = Some(now);
            self.intro = Intro::default();
        } else {
            self.trophy_sample = None;
            if outcome.is_none() && words::collection(&words) {
                self.lobby.collection_open();
                self.manual_index = None;
            }
        }
        let transition = outcome.is_some()
            || !self.in_lobby && self.matches.start.is_none() && now - self.result_seen <= 8.;
        if self.reconnecting {
            if self.in_lobby {
                self.reconnecting = false;
                self.matches.discard_battle();
            } else if !transition {
                self.state = "Reconnecting to Brawl Stars".into();
                return Ok(false);
            }
        }
        let played = self.matches.start.is_some();
        let mode = if outcome.is_some() && !self.in_lobby {
            words::showdown(&words)
        } else {
            None
        };
        if let Some(rank @ ("rank-1" | "rank-2" | "rank-3" | "rank-4")) = outcome.as_deref()
            && mode.unwrap_or(&self.game_mode) == TRIO
        {
            outcome = Some(format!("trio-{rank}"));
        }
        self.outcome = outcome;
        if self.in_lobby {
            self.result_seen = NEVER;
        } else if self.outcome.is_some() {
            self.result_seen = now;
        }
        let finished = self.matches.progress.index;
        if !self.matches.complete() && (self.outcome.is_some() || self.in_lobby) {
            save(input, || {
                self.matches.finish(
                    self.outcome.as_deref().unwrap_or("unknown"),
                    now,
                    mode.unwrap_or(""),
                )
            })?;
        }
        let friendly = self.in_lobby && words::friendly(&words);
        if self.in_lobby {
            self.friendly_match = friendly;
        }
        if self.after_match(frame, &words, friendly, previous, input, now)? {
            return Ok(false);
        }
        let returning = self.matches.complete();
        if returning && self.in_lobby {
            self.state = "Queue complete".into();
            return Ok(true);
        }
        let entry = self.matches.entry();
        self.blocked = friendly && entry.trophies > 0 && entry.matches == 0 && entry.wins == 0;
        if self.blocked {
            self.trophy_sample = None;
            self.selection = None;
            self.state =
                "Friendly battles do not award trophies. Use a match or win target.".into();
            return Ok(false);
        }
        if self.in_lobby || returning {
            self.rematch = None;
        } else if self.matches.settings.play_again_on_win
            && !self.reconnecting
            && self.outcome.as_deref().is_some_and(is_win)
            && played
            && finished == self.matches.progress.index
            && entry.trophies == 0
            && !self.waiting_for_selection()
            && self.matches.playing_requested()
        {
            self.rematch = Some((finished, now));
        }
        let allowed = input.enabled()?;
        if self.manual_selection(input, allowed, transition) {
            return Ok(false);
        }
        if !returning && allowed && self.in_lobby {
            self.lobby.returned(&self.matches.entry().brawler, now);
        }
        if let Some(done) = self.check_goal(frame, &words, input, allowed, friendly)? {
            return Ok(done);
        }
        if allowed {
            self.execute(
                frame,
                &words,
                input,
                Context {
                    now,
                    transition,
                    connection,
                    home,
                    screen: screen.as_ref(),
                },
            )?;
        } else {
            self.state = "Menu input suspended".into();
        }
        if returning {
            self.state = "Returning to lobby".into();
        } else if let Some(value) = &self.outcome {
            self.state = value.clone();
        }
        Ok(false)
    }
}
