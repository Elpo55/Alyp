use super::{Action, Frame, Hsv, Input, Menu, NEVER, Point, Recognition, Screen};
use crate::combat::Touch;
use anyhow::{Context, Result};

const CENTER: Point = [0.5, 0.5];
const PRESENT_TIMEOUT: f64 = 10.;
const CLAW_TIMEOUT: f64 = 12.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Gesture {
    Drop(Point),
    Hold(Point),
    Swipe(Point, Point),
    Claw { point: Point, remaining: f64 },
    Release,
}

#[derive(Clone, Copy)]
pub(super) enum Reward {
    Idle,
    Granted(f64),
    Present {
        center: Point,
        seen: f64,
        step: u8,
        turn: u8,
    },
    Claw {
        started: f64,
        seen: f64,
    },
    Capsule(u8),
}

impl Reward {
    pub(super) fn active(self) -> bool {
        matches!(
            self,
            Self::Present { .. } | Self::Claw { .. } | Self::Capsule(_)
        )
    }
}

fn covers(
    frame: &Frame,
    [left, top, right, bottom]: [usize; 4],
    color: Hsv,
    percent: usize,
) -> bool {
    let (x0, x1) = (left * frame.w / 1920, right * frame.w / 1920);
    let (y0, y1) = (top * frame.h / 1080, bottom * frame.h / 1080);
    let samples = (x1 - x0).div_ceil(4) * (y1 - y0).div_ceil(4);
    if samples == 0 {
        return false;
    }
    let mut needed = (samples * percent).div_ceil(100);
    let mut remaining = samples;
    for y in (y0..y1).step_by(4) {
        let row = &frame.row(y)[3 * x0..3 * x1];
        let count = row.chunks(12).filter(|pixel| color.matches(pixel)).count();
        if count >= needed {
            return true;
        }
        needed -= count;
        remaining -= row.len().div_ceil(12);
        if remaining < needed {
            return false;
        }
    }
    false
}

pub(super) fn buffie_scene(frame: &Frame) -> Option<&'static str> {
    let sky = Hsv(90, 110, 30, 160, 205, 255);
    let yellow = Hsv(18, 34, 120, 255, 170, 255);
    let middle = [700, 180, 1250, 560];
    if !covers(frame, [0, 0, 420, 330], sky, 80) || !covers(frame, [1500, 40, 1880, 330], sky, 80) {
        return None;
    }
    if covers(frame, middle, yellow, 25) {
        return Some("capsule");
    }
    if !covers(frame, middle, yellow, 10) && covers(frame, [0, 700, 1920, 1080], yellow, 15) {
        return Some("claw");
    }
    None
}

fn swipe(center: Point, direction: u8) -> Gesture {
    let half = match direction % 4 {
        0 => [0., -260. / 1080.],
        1 => [0., 260. / 1080.],
        2 => [260. / 1920., 0.],
        _ => [-260. / 1920., 0.],
    };
    Gesture::Swipe(
        [center[0] - half[0], center[1] - half[1]],
        [center[0] + half[0], center[1] + half[1]],
    )
}

impl<R: Recognition> Menu<R> {
    pub(crate) fn opening_reward(&self) -> bool {
        self.reward.active()
    }

    pub(crate) fn reward_input_sent(&self) -> bool {
        !matches!(self.reward, Reward::Idle)
            && self.action.as_ref().is_some_and(Action::sends_input)
    }

    pub(crate) fn clear_reward(&mut self) {
        if self.reward.active() {
            self.next_scan = NEVER;
            self.next_capture = NEVER;
            self.screen = None;
            self.screen_at = NEVER;
        }
        self.reward = Reward::Idle;
    }

    pub(crate) fn cancel_reward(&mut self, touch: &mut dyn Touch) -> Result<()> {
        if matches!(self.reward, Reward::Claw { .. }) {
            touch.release()?;
        }
        self.clear_reward();
        Ok(())
    }

    pub(super) fn open_reward(
        &mut self,
        frame: &Frame,
        input: &mut dyn Input,
        screen: Option<&Screen>,
        now: f64,
    ) -> Result<bool> {
        let group = screen.map_or("", |s| s.group.as_str());
        if let Reward::Claw { started, seen } = self.reward {
            let obscured = group.is_empty() && now - seen < 1.;
            if now - started >= CLAW_TIMEOUT
                || !(group == "claw" || obscured)
                || !input.enabled()?
            {
                let sent = input.reward(Gesture::Release)?;
                self.reward = Reward::Idle;
                self.next_scan = now + 0.1;
                self.next_capture = sent.unwrap_or(now);
                self.state = "Released Buffie reward".into();
                return Ok(true);
            }
            if obscured {
                self.next_scan = now + 0.15;
                return Ok(true);
            }
        }

        let continuing = matches!(self.reward, Reward::Present { seen, .. } if now - seen < PRESENT_TIMEOUT)
            && matches!(group, "" | "daily");
        if !matches!(group, "present" | "claw" | "capsule") && !continuing {
            if !matches!(self.reward, Reward::Granted(at) if group.is_empty() && now - at < 10.) {
                self.reward = Reward::Idle;
            }
            return Ok(false);
        }
        if group.is_empty() && self.idle(frame, now, false) > 0 {
            self.clear_reward();
            return Ok(false);
        }
        self.selection = None;
        self.trophy_sample = None;
        self.last_progress = Some(now);
        if !group.is_empty() {
            self.idle_checks = 0;
        }
        if !input.enabled()? {
            self.clear_reward();
            self.state = "Menu input suspended".into();
            return Ok(true);
        }
        let location = || {
            screen
                .and_then(|s| s.point)
                .context("Missing reward location")
        };
        let mut finished = None;
        let (point, wait) = match group {
            "claw" => {
                let started = match self.reward {
                    Reward::Granted(at) if now - at < 10. => now,
                    Reward::Present { seen, .. } if now - seen < PRESENT_TIMEOUT => now,
                    Reward::Claw { started, .. } => started,
                    _ => {
                        self.state = "Waiting for Buffie reward".into();
                        return Ok(true);
                    }
                };
                self.state = "Collecting Buffie reward".into();
                self.reward = Reward::Claw { started, seen: now };
                let point = location()?;
                finished = input.reward(Gesture::Claw {
                    point,
                    remaining: CLAW_TIMEOUT - (now - started),
                })?;
                (point, 0.15)
            }
            "capsule" => {
                let taps = match self.reward {
                    Reward::Capsule(n) => n,
                    _ => 0,
                };
                if taps >= 30 {
                    self.state = "Waiting for Buffie capsule".into();
                    return Ok(true);
                }
                self.state = "Opening Buffie capsule".into();
                self.reward = Reward::Capsule(taps + 1);
                let point = location()?;
                input.tap(point)?;
                (point, 0.4)
            }
            _ => {
                let (center, seen, step, turn) = match self.reward {
                    Reward::Present {
                        center,
                        seen,
                        step,
                        turn,
                    } => (center, seen, step, turn),
                    _ => (location()?, now, 0, 0),
                };
                let seen = if group == "present" { now } else { seen };
                self.state = "Opening Brawlidays present".into();
                if step == 6 && !group.is_empty() {
                    input.tap(CENTER)?;
                    self.reward = Reward::Present {
                        center,
                        seen,
                        step: 0,
                        turn: (turn + 1) % 4,
                    };
                    (CENTER, 0.3)
                } else {
                    let step = if step == 6 { 0 } else { step };
                    finished = input.reward(swipe(center, turn + step))?;
                    self.reward = Reward::Present {
                        center,
                        seen,
                        step: step + 1,
                        turn,
                    };
                    (center, 0.05)
                }
            }
        };
        let sent = finished.or_else(|| input.sent_at()).unwrap_or(now);
        self.next_scan = sent + wait;
        self.next_capture = sent;
        self.action = Some(Action {
            state: self.state.clone(),
            point: Some(point),
            text: None,
        });
        Ok(true)
    }
}
