mod gas;
mod grid;
mod route;
mod script;
mod targets;

use crate::{
    frame::Frame,
    hud,
    settings::{Entry, Point, Settings},
    vision::{Detection, Terrain},
};
use anyhow::Result;
use grid::{Cell, Grid, Reduction};
use route::{Path, Planner, Route};
pub(crate) use script::check_worker;
pub use script::import;
use std::sync::Arc;
use targets::{Scene, Targets};
pub use targets::{player, super_target};

#[derive(Default, Debug, serde::Serialize)]
pub struct Decision {
    pub reason: String,
    pub direction: Option<Point>,
    pub aim: Option<Point>,
    pub ability: Option<&'static str>,
    pub path: Vec<Point>,
    pub target_label: Option<&'static str>,
    pub holding_ball: bool,
    pub script_actions: Option<Vec<String>>,
}

fn norm([x, y]: Point) -> f64 {
    x.hypot(y)
}
fn relative([x, y]: Point, [px, py]: Point, ratio: f64) -> Point {
    [(x - px) * ratio, y - py]
}
fn unit([x, y]: Point) -> Option<Point> {
    let d = x.hypot(y);
    (d > 1e-5).then(|| [x / d, y / d])
}

pub struct Tick<'a> {
    pub frame: &'a Frame,
    pub objects: &'a [Detection],
    pub terrain: Option<&'a Terrain>,
    pub entry: &'a Entry,
    pub settings: &'a Settings,
    pub now: f64,
    pub captured_at: f64,
    pub showdown: bool,
    pub ball: bool,
}

#[derive(Default)]
pub struct Strategy {
    target: Option<(Detection, f64)>,
    possession: Option<f64>,
    movement: Movement,
    reduction: Reduction,
    planner: Option<Planner>,
    script: Option<script::Style>,
}

#[derive(Default)]
struct Movement {
    last: Option<f64>,
    reference: Option<(Point, Arc<Grid>)>,
    since: f64,
}

impl Movement {
    fn stalled(&mut self, grid: &Arc<Grid>, pos: Point, now: f64, retreat: bool) -> bool {
        let Some(last) = self.last else { return false };
        let changed = now - last > 0.75
            || self.reference.as_ref().is_none_or(|(p, prev)| {
                !Arc::ptr_eq(prev, grid) && prev.changed(grid) || norm(relative(pos, *p, 1.)) > 0.04
            });
        if changed {
            self.since = now;
            self.reference = Some((pos, grid.clone()));
        } else if !retreat && now - self.since > 2.4 {
            if now - self.since > 3.3 {
                self.since = now;
            }
            return true;
        }
        false
    }
}

struct Objective {
    target: Option<&'static str>,
    point: Option<Point>,
    path: Path,
    alongside: bool,
}

impl Objective {
    fn choose(scene: &Scene, planner: &mut Planner, origin: Cell) -> Option<Self> {
        let contact = scene.contact();
        let mut points = std::collections::BTreeMap::new();
        for obj in scene.objects {
            if obj.label == "power_cube" || obj.label == "ball" && contact.is_none() {
                let cell = planner.grid.cell(obj.point);
                if cell != origin {
                    points.insert(cell, obj);
                }
            }
        }
        if !points.is_empty() {
            let goals = points.keys().copied().collect();
            let path = planner.find(origin, Route::Nearest(goals));
            if let Some(obj) = path.last().and_then(|cell| points.get(cell)) {
                return Some(Self {
                    target: Some(obj.label),
                    point: Some(obj.point),
                    path,
                    alongside: false,
                });
            }
        }
        let carrier = contact?;
        let alongside = std::ptr::eq(carrier, scene.player);
        let mates = if alongside {
            scene
                .objects
                .iter()
                .filter(|o| o.label == "teammate")
                .map(|o| o.point)
                .collect()
        } else if carrier.label == "teammate" {
            vec![carrier.point]
        } else {
            return None;
        };
        if mates.is_empty() || mates.iter().any(|p| scene.distance(*p) <= 0.22) {
            return None;
        }
        let goals = route::support_goals(
            scene.player.point,
            &mates,
            scene.mask,
            &planner.grid,
            scene.ratio,
        );
        if goals.is_empty() {
            return None;
        }
        let path = planner.find(origin, Route::Nearest(goals));
        (!path.is_empty()).then_some(Self {
            target: None,
            point: None,
            path,
            alongside,
        })
    }
}

#[derive(Clone, Copy)]
struct Destination(Point, &'static str);

fn choose_destination(
    scene: &Scene,
    targets: &Targets,
    tick: &Tick,
    aim: Option<Point>,
    holding: bool,
    objective: Option<&Objective>,
) -> Destination {
    let [x, y] = scene.player.point;
    let ratio = scene.ratio;
    let style = tick.entry.style.as_str();
    if let Some([dx, dy]) = targets.threats.first() {
        return if holding {
            let shift = if x >= *dx { 0.24 } else { -0.24 };
            Destination([x + shift / ratio, y], "Protecting the ball")
        } else {
            Destination([2. * x - dx, 2. * y - dy], "Backing away")
        };
    }
    if holding {
        return Destination([0.5, 0.18], "Carrying the ball");
    }
    let approach = || {
        let opponent = targets
            .selected
            .filter(|o| aim.is_some() && o.label != "box");
        if let (Some(foe), Some([ax, ay])) = (opponent, aim)
            && scene.distance(foe.point) < tick.entry.reach * 0.9
        {
            let shift = if (tick.now / 1.4) as u64 % 2 == 1 {
                0.16
            } else {
                -0.16
            };
            return Some(Destination(
                [x - ay * shift / ratio, y + ax * shift],
                "Moving and firing",
            ));
        }
        opponent
            .or(targets.foe)
            .map(|foe| Destination(foe.point, "Closing distance"))
    };
    let explore = if tick.showdown && scene.distance([0.5, 0.5]) > 0.1 {
        [0.5, 0.5]
    } else {
        [
            if (tick.now / 5.) as u64 % 2 == 1 {
                0.35
            } else {
                0.65
            },
            0.24,
        ]
    };
    let explore = Destination(explore, "Exploring");
    let follow = |min: f64| {
        targets
            .ally
            .filter(|o| scene.distance(o.point) > min)
            .map(|o| Destination(o.point, "Moving toward an ally"))
    };
    let collect = objective.map(|goal| {
        let reason = if goal.alongside && style != "custom" {
            "Moving alongside teammate"
        } else {
            "Supporting ally near the ball"
        };
        Destination(goal.point.unwrap_or([x, y]), goal.target.unwrap_or(reason))
    });
    let boxes = targets
        .crate_pos
        .map(|p| Destination(p, "Moving toward a box"));
    if style == "custom" {
        for priority in &tick.settings.custom_priorities {
            let destination = match priority.as_str() {
                "hold" => break,
                "explore" => Some(explore),
                "opponents" => approach(),
                "allies" => follow(0.18),
                "objectives" => collect.or(boxes),
                _ => None,
            };
            if let Some(dest) = destination {
                return dest;
            }
        }
        return Destination([x, y], "Holding position");
    }
    collect
        .or_else(|| {
            if style == "support" {
                follow(0.22)
            } else {
                None
            }
        })
        .or_else(|| if style == "survive" { None } else { approach() })
        .or(boxes)
        .or_else(|| follow(0.18))
        .unwrap_or(explore)
}

fn escape(
    planner: &mut Planner,
    scene: &Scene,
    threats: &[Point],
    danger: Point,
    gas: bool,
) -> Path {
    let grid = &planner.grid;
    let origin = grid.cell(scene.player.point);
    let heading = unit(relative(scene.player.point, danger, scene.ratio));
    planner.find(
        origin,
        Route::Escape {
            threat: grid.cell(danger),
            heading,
            others: threats.iter().map(|p| grid.cell(*p)).collect(),
            gas,
        },
    )
}

fn movement_path(
    planner: &mut Planner,
    scene: &Scene,
    objective: Option<Objective>,
    dest: Destination,
    aim: Option<Point>,
) -> Path {
    let Destination(p, reason) = dest;
    if let Some(goal) = objective
        && (goal.point == Some(p)
            || matches!(
                reason,
                "Moving alongside teammate" | "Supporting ally near the ball"
            ))
    {
        return goal.path;
    }
    let grid = &planner.grid;
    let [x, y] = scene.player.point;
    let origin = grid.cell([x, y]);
    let target = grid.cell(p);
    let mut alternatives = vec![];
    if reason == "Closing distance" && aim.is_none() {
        alternatives.extend(
            scene
                .objects
                .iter()
                .filter(|o| matches!(o.label, "enemy" | "enemy_spawnable"))
                .map(|o| grid.cell(o.point))
                .filter(|&p| p != origin),
        );
        alternatives.sort_unstable();
        alternatives.dedup();
        if alternatives == [target] {
            alternatives.clear();
        }
    }
    let opposite = if reason == "Moving and firing" {
        let other = grid.cell([2. * x - p[0], 2. * y - p[1]]);
        (other != origin && grid.cost(other) == 1.).then_some(other)
    } else {
        None
    };
    planner.find(
        origin,
        Route::Move {
            target,
            alternatives,
            opposite,
        },
    )
}

fn cloud(scene: &Scene, frame: &Frame, gas: Option<Point>, step: Option<Point>) -> Option<Point> {
    if gas.is_none() && step.is_none() {
        return None;
    }
    let Some(far) = hud::gas(frame, scene.player, true) else {
        return gas;
    };
    let [x, y] = scene.player.point;
    if let Some(near) = gas {
        let dx = near[0] - x + 0.5 * (far[0] - x);
        let dy = near[1] - y + 0.5 * (far[1] - y);
        let d = scene.distance(near);
        let length = (dx * scene.ratio).hypot(dy);
        if length > d * 0.5 {
            return Some([x + dx * d / length, y + dy * d / length]);
        }
    } else if let Some([sx, sy]) = step {
        let [dx, dy] = scene.offset(far);
        if dx * sx + dy * sy > 0.5 * dx.hypot(dy) * sx.hypot(sy) {
            return Some(far);
        }
    }
    gas
}

fn step(path: &[Cell]) -> Option<Point> {
    let [a, b, ..] = path else { return None };
    Some([b[0] as f64 - a[0] as f64, b[1] as f64 - a[1] as f64])
}

impl Strategy {
    pub(crate) fn leave_match(&mut self) {
        if self.planner.is_some() || self.script.is_some() {
            *self = Self::default();
        }
    }

    pub fn movement(&mut self, direction: Option<Point>, now: f64) {
        if direction.is_none() || self.movement.last.is_none_or(|last| now - last > 0.75) {
            self.movement.reference = None;
        }
        self.movement.last = direction.map(|_| now);
    }

    pub fn decide(&mut self, tick: &Tick) -> Result<Decision> {
        if self.script.as_ref().is_some_and(|s| !s.matches(tick)) {
            self.script = None;
        }
        let (Some(actor), Some(mask)) = (player(tick.objects), tick.terrain) else {
            self.movement(None, tick.now);
            self.target = None;
            self.possession = None;
            return Ok(Decision {
                reason: "Player not detected".into(),
                ..Decision::default()
            });
        };
        let excluded = |o: &Detection| {
            if tick.ball {
                matches!(o.label, "power_cube" | "box")
            } else {
                tick.showdown && o.label == "ball"
            }
        };
        let filtered;
        let objects = if (tick.ball || tick.showdown) && tick.objects.iter().any(excluded) {
            filtered = tick
                .objects
                .iter()
                .filter(|o| !excluded(o))
                .copied()
                .collect::<Vec<_>>();
            filtered.as_slice()
        } else {
            tick.objects
        };
        let ratio = tick.frame.ratio();
        let scene = Scene {
            objects,
            player: actor,
            mask,
            ratio,
        };
        let now = tick.now;
        let stamp = tick.captured_at;
        let pos = actor.point;
        let glow = tick.ball && hud::possession(tick.frame);
        let holding = glow
            || tick.ball
                && self
                    .possession
                    .is_some_and(|last| (0.0..0.24).contains(&(stamp - last)))
                && !objects
                    .iter()
                    .any(|o| o.label == "ball" && scene.distance(o.point) > 0.11);
        if glow {
            self.possession = Some(stamp);
            if let Some(aim) = scene.pass() {
                self.target = None;
                return Ok(Decision {
                    reason: "Passing to an ally".into(),
                    aim: Some(aim),
                    ability: Some("pass"),
                    target_label: Some("teammate"),
                    holding_ball: true,
                    ..Default::default()
                });
            }
        } else if !holding {
            self.possession = None;
        }
        let avoid_gas = !tick.ball && (tick.showdown || tick.settings.game_mode == "auto");
        let grid = self.reduction.grid(mask, ratio, avoid_gas);
        let planner = self
            .planner
            .get_or_insert_with(|| Planner::new(grid.clone()));
        planner.update(grid.clone());
        let tracking = self.target.and_then(|(previous, at)| {
            let dt = stamp - at;
            (!holding
                && tick.entry.projectile_speed > 0.
                && previous.label == "enemy"
                && (0.01..=0.25).contains(&dt))
            .then_some((previous.point, dt))
        });
        let targets = scene.select(tick.entry, holding, tracking);
        self.target = targets.selected.map(|o| (*o, stamp));
        let origin = grid.cell(pos);
        let retreat = !targets.threats.is_empty();
        let near_gas = grid.gas_distance(origin) <= gas::MARGIN;
        let check_color = tick.showdown && grid.clearance.is_empty();
        let mut gas = if check_color {
            hud::gas(tick.frame, actor, false)
        } else {
            None
        };
        let mut decision = Decision {
            aim: targets.aim,
            ability: targets.aim.map(|_| "attack"),
            holding_ball: holding,
            target_label: targets.selected.map(|o| o.label),
            ..Default::default()
        };
        if !holding && let Some(name) = tick.entry.style.strip_prefix("pyla:") {
            if self.script.is_none() {
                self.script = Some(script::Style::new(tick, name)?);
            }
            let (movement, actions) = self.script.as_mut().unwrap().run(tick, &scene)?;
            decision.script_actions = Some(actions);
            if gas.is_none() && !near_gas {
                decision.reason = name.into();
                decision.direction = unit(movement);
                decision.ability = decision
                    .script_actions
                    .as_ref()
                    .unwrap()
                    .iter()
                    .any(|s| s == "attack")
                    .then_some("attack");
                return Ok(decision);
            }
        }
        if let Some(path) = near_gas
            .then(|| planner.find(origin, Route::ClearGas))
            .filter(|path| !path.is_empty())
        {
            decision.reason = "Avoiding Showdown gas".into();
            decision.direction = step(&path).and_then(unit);
            decision.path = path.iter().map(|&p| grid.center(p)).collect();
            return Ok(decision);
        }
        let objective = if !holding && !retreat && gas.is_none() {
            Objective::choose(&scene, planner, origin)
        } else {
            None
        };
        let mut dest = choose_destination(
            &scene,
            &targets,
            tick,
            decision.aim,
            holding,
            objective.as_ref(),
        );
        if targets.ball_near {
            decision.aim = None;
            decision.ability = None;
        }
        if decision.aim.is_none() {
            decision.target_label = None;
        }
        if self.movement.stalled(&grid, pos, now, retreat) {
            let x = if (now / 3.) as u64 % 2 == 1 {
                0.85
            } else {
                0.15
            };
            dest = Destination(
                [x, if holding { pos[1].min(0.45) } else { 0.72 }],
                "Getting unstuck",
            );
        }
        let mut path = if gas.is_some() {
            Arc::default()
        } else if retreat && !holding {
            escape(
                planner,
                &scene,
                &targets.threats[1..],
                targets.threats[0],
                false,
            )
        } else {
            movement_path(planner, &scene, objective, dest, decision.aim)
        };
        if check_color {
            gas = cloud(&scene, tick.frame, gas, step(&path));
        }
        if let Some(danger) = gas {
            path = escape(planner, &scene, &targets.threats, danger, true);
            dest.1 = "Avoiding Showdown gas";
        }
        decision.reason = dest.1.into();
        decision.direction = step(&path).and_then(unit);
        decision.path = path.iter().map(|&p| grid.center(p)).collect();
        Ok(decision)
    }
}
