use super::status::Session;
use crate::{
    android::Device,
    cancel::{Cancelled, now},
    combat::Touch,
    menu::{Gesture, HOLD_SECONDS, Input},
    settings::{MENU_MAX_AGE, Point},
};
use anyhow::Result;
use std::time::Duration;

pub(super) struct LobbyInput<'a> {
    touch: &'a mut dyn Touch,
    session: &'a Session,
    device: &'a Device,
    menu: Device,
    focused: Option<bool>,
    complete: bool,
}

impl<'a> LobbyInput<'a> {
    pub fn new(
        touch: &'a mut dyn Touch,
        session: &'a Session,
        device: &'a Device,
        stamp: f64,
        complete: bool,
    ) -> Self {
        let mut menu = device.clone();
        menu.cancel = device.cancel.until(move || now() - stamp >= MENU_MAX_AGE);
        Self {
            touch,
            session,
            device,
            menu,
            focused: None,
            complete,
        }
    }

    fn tap_reward(&mut self, point: Point) -> Result<Option<f64>> {
        let mut finished = None;
        for _ in 0..8 {
            if !self.enabled()? {
                break;
            }
            if self.touch.supports_hold() {
                self.touch.hold(point, [0.; 2])?;
                let wait = self.device.cancel.wait(Duration::from_millis(50));
                self.touch.release()?;
                wait?;
            } else {
                self.touch.press(point, 0.05)?;
            }
            finished = Some(now());
            self.device.cancel.wait(Duration::from_millis(100))?;
        }
        Ok(finished)
    }

    fn hold_reward(&mut self, point: Point) -> Result<Option<f64>> {
        let end = now() + HOLD_SECONDS;
        let mut next = 0.;
        let mut pressed = false;
        while now() < end {
            self.device.cancel.check()?;
            if now() >= next {
                if !self.device.visible(&self.session.settings.package)? || now() >= end {
                    break;
                }
                next = now() + 0.5;
            }
            self.device.cancel.check()?;
            self.touch.hold(point, [0.; 2])?;
            pressed = true;
            self.device.cancel.wait(Duration::from_millis(200))?;
        }
        Ok(pressed.then(now))
    }
}

impl Input for LobbyInput<'_> {
    fn enabled(&mut self) -> Result<bool> {
        if self.menu.cancel.stopped() {
            return Ok(false);
        }
        if let Some(ok) = self.focused {
            return Ok(ok);
        }
        let focused = match self.menu.visible(&self.session.settings.package) {
            Err(e) if e.is::<Cancelled>() && !self.device.cancel.stopped() => false,
            result => result?,
        };
        self.focused = Some(focused);
        Ok(focused && !self.menu.cancel.stopped())
    }
    fn tap(&mut self, p: Point) -> Result<()> {
        self.menu.cancel.check()?;
        self.touch.tap(p, None)
    }
    fn text(&mut self, s: &str) -> Result<()> {
        self.menu.text(s)
    }
    fn enter(&mut self) -> Result<()> {
        self.menu.enter()
    }
    fn keyboard(&mut self) -> Result<bool> {
        self.menu.keyboard(&self.session.settings.package)
    }
    fn reward(&mut self, action: Gesture) -> Result<Option<f64>> {
        if action != Gesture::Release {
            self.menu.cancel.check()?;
        }
        let point = match action {
            Gesture::Drop(p) => return self.tap_reward(p),
            Gesture::Hold(p) => p,
            Gesture::Swipe(from, to) => {
                self.touch.swipe(from, to, 150)?;
                return Ok(Some(now()));
            }
            Gesture::Claw {
                point: p,
                remaining,
            } => {
                if self.touch.supports_hold() {
                    self.touch.hold(p, [0.; 2])?;
                } else {
                    self.touch.press(p, remaining.min(1.5))?;
                }
                return Ok(Some(now()));
            }
            Gesture::Release => {
                self.touch.release()?;
                return Ok(Some(now()));
            }
        };
        self.session.notify(
            "Opening Starr Drop",
            Some(if self.complete {
                "returning-lobby"
            } else {
                "menu"
            }),
        );
        if !self.touch.supports_hold() {
            self.touch.press(point, HOLD_SECONDS)?;
            return Ok(Some(now()));
        }
        let result = self.hold_reward(point);
        self.touch.release()?;
        result
    }
    fn confirmed(&mut self, id: &str) -> bool {
        self.session.confirmed(id)
    }
    fn sent_at(&self) -> Option<f64> {
        Some(now())
    }
    fn history_busy(&mut self) {
        self.session
            .notify("Waiting to save match history", Some("saving"));
    }
}
