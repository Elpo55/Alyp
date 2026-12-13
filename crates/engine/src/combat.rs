use crate::{
    hud,
    settings::{Controls, Point},
    strategy::{Decision, Tick, super_target},
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub trait Touch {
    fn backend(&self) -> &'static str;
    fn supports_hold(&self) -> bool;
    fn movement(&mut self, direction: Option<Point>, origin: Point) -> Result<()>;
    fn tap(&mut self, point: Point, aim: Option<Point>) -> Result<()>;
    fn swipe(&mut self, from: Point, to: Point, ms: u64) -> Result<()>;
    fn hold(&mut self, point: Point, aim: Point) -> Result<bool>;
    fn release(&mut self) -> Result<()>;
    fn reset(&mut self) -> Result<()>;
    fn press(&mut self, point: Point, seconds: f64) -> Result<()>;
}

#[derive(Default)]
pub struct SimulatedTouch {
    pub actions: Vec<Value>,
}

impl Touch for SimulatedTouch {
    fn backend(&self) -> &'static str {
        "simulation"
    }
    fn supports_hold(&self) -> bool {
        true
    }
    fn movement(&mut self, direction: Option<Point>, origin: Point) -> Result<()> {
        if let Some(dir) = direction {
            self.actions.push(json!({"move":dir,"origin":origin}));
        }
        Ok(())
    }
    fn tap(&mut self, point: Point, aim: Option<Point>) -> Result<()> {
        self.actions.push(json!({"tap":point,"aim":aim}));
        Ok(())
    }
    fn swipe(&mut self, from: Point, to: Point, ms: u64) -> Result<()> {
        self.actions.push(json!({"swipe":[from,to],"ms":ms}));
        Ok(())
    }
    fn hold(&mut self, point: Point, aim: Point) -> Result<bool> {
        self.actions.push(json!({"hold":point,"aim":aim}));
        Ok(true)
    }
    fn release(&mut self) -> Result<()> {
        self.actions.push(json!({"release_attack":true}));
        Ok(())
    }
    fn reset(&mut self) -> Result<()> {
        self.actions.push(json!({"cancel_controls":true}));
        Ok(())
    }
    fn press(&mut self, point: Point, seconds: f64) -> Result<()> {
        self.actions.push(if seconds < 0.1 {
            json!({"tap":point,"seconds":seconds})
        } else {
            json!({"hold":point,"seconds":seconds})
        });
        Ok(())
    }
}

pub struct Combat {
    points: Controls,
    cooldowns: BTreeMap<&'static str, f64>,
    last_action: f64,
    held: Option<(f64, f64)>,
    pub direction: Option<Point>,
}

const CHARGED: [(&str, [i32; 2]); 3] = [
    ("hypercharge", [130, 168]),
    ("super", [17, 35]),
    ("gadget", [39, 90]),
];

fn super_aim(tick: &Tick) -> Option<Point> {
    super_target(
        tick.objects,
        tick.terrain?,
        tick.frame.ratio(),
        tick.entry,
        tick.showdown,
    )
}

impl Combat {
    pub fn new(points: &Controls) -> Self {
        Self {
            points: points.clone(),
            cooldowns: BTreeMap::new(),
            last_action: f64::NEG_INFINITY,
            held: None,
            direction: None,
        }
    }

    pub fn active(&self) -> bool {
        self.direction.is_some() || self.held.is_some()
    }

    pub fn reset(&mut self, touch: &mut dyn Touch) -> Result<()> {
        self.held = None;
        self.direction = None;
        touch.reset()
    }

    fn suspend(&mut self, touch: &mut dyn Touch) -> Result<&'static str> {
        self.reset(touch)?;
        Ok("Input suspended")
    }

    fn idle(&self) -> &'static str {
        if self.direction.is_some() {
            "Moving"
        } else {
            "Waiting"
        }
    }

    pub fn apply(
        &mut self,
        touch: &mut dyn Touch,
        decision: &Decision,
        tick: &Tick,
        fresh: impl Fn() -> bool,
    ) -> Result<&'static str> {
        if !fresh() {
            return self.suspend(touch);
        }
        touch.movement(decision.direction, self.points["move"])?;
        self.direction = decision.direction;
        if !fresh() {
            return self.suspend(touch);
        }
        let now = tick.now;
        let entry = tick.entry;
        let attack = self.points["attack"];
        if let Some(actions) = &decision.script_actions {
            return self.script_actions(touch, decision, tick, actions, fresh);
        }
        if let Some((since, last)) = self.held {
            let Some(aim) = decision
                .aim
                .filter(|_| decision.ability == Some("attack") && now - last <= 0.8)
            else {
                self.reset(touch)?;
                return Ok("Charge cancelled");
            };
            let sent = touch.hold(attack, aim)?;
            if !fresh() {
                return self.suspend(touch);
            }
            if sent {
                self.held = Some((since, now));
            }
            if now - since < entry.hold_seconds {
                return Ok("Charging attack");
            }
            touch.release()?;
            self.held = None;
            self.last_action = now;
            return if fresh() {
                Ok("attack")
            } else {
                self.suspend(touch)
            };
        }
        if now - self.last_action <= 0.28 {
            return Ok(self.idle());
        }
        let mut ability = decision.ability;
        let mut special = None;
        for (key, hues) in CHARGED {
            if decision.holding_ball
                || !entry.abilities.iter().any(|a| a == key)
                || self.cooldowns.get(key).is_some_and(|&until| now < until)
            {
                continue;
            }
            if key == "super" {
                special = super_aim(tick);
                if special.is_none() {
                    continue;
                }
            } else if decision.ability.is_none()
                || matches!(decision.target_label, Some("box" | "enemy_spawnable"))
            {
                continue;
            }
            if hud::charged(tick.frame, self.points[key], hues) {
                ability = Some(key);
                break;
            }
        }
        if !fresh() {
            return self.suspend(touch);
        }
        let Some(ability) = ability else {
            return Ok(self.idle());
        };
        if ability == "attack" && entry.hold_seconds > 0. {
            ensure!(
                touch.supports_hold(),
                "Charged attacks require multitouch input. Use automatic or bridge input."
            );
            touch.hold(
                attack,
                decision
                    .aim
                    .ok_or_else(|| anyhow::anyhow!("Missing charge direction"))?,
            )?;
            if !fresh() {
                return self.suspend(touch);
            }
            self.held = Some((now, now));
            return Ok("Charging attack");
        }
        let aim = match ability {
            "super" => special,
            "attack" | "pass" => decision.aim,
            _ => None,
        };
        touch.tap(
            if ability == "pass" {
                attack
            } else {
                self.points[ability]
            },
            aim,
        )?;
        if !matches!(ability, "attack" | "pass") {
            self.cooldowns.insert(ability, now + 2.);
        }
        self.last_action = now;
        if fresh() {
            Ok(ability)
        } else {
            self.suspend(touch)
        }
    }

    fn script_actions(
        &mut self,
        touch: &mut dyn Touch,
        decision: &Decision,
        tick: &Tick,
        actions: &[String],
        fresh: impl Fn() -> bool,
    ) -> Result<&'static str> {
        let now = tick.now;
        let mut result = self.idle();
        for action in actions {
            if !fresh() {
                return self.suspend(touch);
            }
            match action.as_str() {
                "release" => {
                    if self.held.is_some() {
                        touch.release()?;
                        self.held = None;
                        result = "attack";
                    }
                }
                "hold" => {
                    ensure!(
                        touch.supports_hold(),
                        "This playstyle needs multitouch for charged attacks."
                    );
                    let aim = decision.aim.or(decision.direction).unwrap_or([0., -1.]);
                    if touch.hold(self.points["attack"], aim)? {
                        self.held = Some((self.held.map_or(now, |(t, _)| t), now));
                        result = "Charging attack";
                    }
                }
                _ => {
                    let Some(key) = ["attack", "super", "gadget", "hypercharge"]
                        .into_iter()
                        .find(|k| *k == action)
                    else {
                        bail!("Unknown combat action");
                    };
                    if key != "attack"
                        && (!tick.entry.abilities.contains(action)
                            || decision.target_label == Some("enemy_spawnable"))
                    {
                        continue;
                    }
                    if self.cooldowns.get(key).is_some_and(|&until| now < until) {
                        continue;
                    }
                    let aim = match key {
                        "super" => super_aim(tick),
                        "attack" => decision.aim,
                        _ => None,
                    };
                    touch.tap(self.points[key], aim)?;
                    self.cooldowns
                        .insert(key, now + if key == "attack" { 0.28 } else { 0.8 });
                    result = key;
                }
            }
        }
        if fresh() {
            Ok(result)
        } else {
            self.suspend(touch)
        }
    }
}

#[cfg(test)]
mod tests;
