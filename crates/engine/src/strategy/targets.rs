use super::{norm, relative, unit};
use crate::{
    settings::{Entry, Point},
    vision::{Detection, Terrain},
};

pub fn player(objects: &[Detection]) -> Option<&Detection> {
    objects
        .iter()
        .filter(|o| o.label == "player")
        .min_by(|a, b| b.score.total_cmp(&a.score))
}

fn intercept(offset: Point, velocity: Point, speed: f64, reach: f64) -> Option<Point> {
    let [x, y] = offset;
    let distance = norm(offset);
    if distance == 0. || speed <= 0. {
        return None;
    }
    let scale = speed.max(norm(velocity));
    let vx = velocity[0] / scale;
    let vy = velocity[1] / scale;
    let radial = (x * vx + y * vy) / distance;
    let lateral = (x * vy - y * vx) / distance;
    let speed = speed / scale;
    let squared = speed * speed - lateral * lateral;
    if squared < -1e-12 {
        return None;
    }
    let closing = squared.max(0.).sqrt() - radial;
    if closing <= 0. {
        return None;
    }
    let flight = distance / closing;
    if flight * speed > reach + 1e-9 {
        return None;
    }
    Some([x + vx * flight, y + vy * flight])
}

pub(super) struct Scene<'a> {
    pub objects: &'a [Detection],
    pub player: &'a Detection,
    pub mask: &'a Terrain,
    pub ratio: f64,
}

pub(super) struct Targets<'a> {
    pub selected: Option<&'a Detection>,
    pub aim: Option<Point>,
    pub threats: Vec<Point>,
    pub foe: Option<&'a Detection>,
    pub ally: Option<&'a Detection>,
    pub crate_pos: Option<Point>,
    pub ball_near: bool,
}

struct Candidate<'a> {
    actor: &'a Detection,
    offset: Point,
    distance: f64,
    rank: u8,
}

impl<'a> Scene<'a> {
    pub fn offset(&self, p: Point) -> Point {
        relative(p, self.player.point, self.ratio)
    }
    pub fn distance(&self, p: Point) -> f64 {
        norm(self.offset(p))
    }
    fn ball_near(&self, p: Point) -> bool {
        self.distance(p) < 0.065 && self.mask.clear(self.player.point, p, true)
    }

    pub fn select(
        &self,
        entry: &Entry,
        holding: bool,
        tracking: Option<(Point, f64)>,
    ) -> Targets<'a> {
        let origin = self.player.point;
        let danger = if entry.retreat_range > 0. {
            entry.retreat_range
        } else if entry.style == "survive" {
            entry.reach * 0.7
        } else {
            entry.reach * 0.45
        };
        let (mut foe, mut ally, mut crate_pos) = (None, None, None);
        let mut visible = Vec::with_capacity(self.objects.len());
        let mut ball_near = false;
        let mut tracked = None;
        let mut displacement = f64::INFINITY;
        for obj in self.objects {
            let rank = match obj.label {
                "enemy" => 0,
                "enemy_spawnable" => 1,
                "box" => 2,
                "teammate" | "teammate_indicator" => 3,
                "ball" => {
                    ball_near = ball_near || self.ball_near(obj.point);
                    continue;
                }
                _ => continue,
            };
            let offset = self.offset(obj.point);
            let distance = norm(offset);
            if let Some((previous, interval)) = tracking
                && rank == 0
            {
                let [x, y] = relative(obj.point, previous, self.ratio);
                let d = x.hypot(y);
                if d < displacement {
                    displacement = d;
                    tracked = Some((obj, interval, [x / interval, y / interval]));
                }
            }
            let nearest = match rank {
                3 => &mut ally,
                2 => &mut crate_pos,
                _ => &mut foe,
            };
            if nearest.is_none_or(|(d, _)| distance < d) {
                *nearest = Some((distance, obj));
            }
            if rank < 3
                && (distance <= entry.reach || rank != 2 && distance < danger)
                && (entry.lob || self.mask.clear(origin, obj.point, false))
            {
                visible.push(Candidate {
                    actor: obj,
                    offset,
                    distance,
                    rank,
                });
            }
        }
        visible.sort_by(|a, b| {
            a.rank
                .cmp(&b.rank)
                .then_with(|| a.distance.total_cmp(&b.distance))
        });
        let mut selected = None;
        let mut aim = None;
        if !holding {
            for c in visible.iter().filter(|c| c.distance <= entry.reach) {
                let first = selected.is_none();
                selected.get_or_insert(c.actor);
                aim = if let Some((actor, interval, velocity)) = tracked
                    && first
                    && std::ptr::eq(actor, c.actor)
                    && displacement > 0.
                    && displacement <= 0.45 * interval
                {
                    intercept(c.offset, velocity, entry.projectile_speed, entry.reach)
                        .filter(|[x, y]| {
                            let p = [origin[0] + x / self.ratio, origin[1] + y];
                            p.iter().all(|v| (0.0..=1.0).contains(v))
                                && (entry.lob || self.mask.clear(origin, p, false))
                        })
                        .and_then(unit)
                } else {
                    unit(c.offset)
                };
                if aim.is_some() {
                    selected = Some(c.actor);
                    break;
                }
            }
        }
        visible.retain(|c| c.rank != 2 && c.distance < danger);
        visible.sort_by(|a, b| a.distance.total_cmp(&b.distance));
        Targets {
            selected,
            aim,
            ball_near,
            threats: visible.into_iter().map(|c| c.actor.point).collect(),
            foe: foe.map(|(_, o)| o),
            ally: ally.map(|(_, o)| o),
            crate_pos: crate_pos.map(|(_, o)| o.point),
        }
    }

    pub fn contact(&self) -> Option<&'a Detection> {
        let mut balls = self.objects.iter().filter(|o| o.label == "ball");
        let p = balls.next()?.point;
        if balls.next().is_some() {
            return None;
        }
        let mut contacts = self.objects.iter().filter(|o| {
            matches!(o.label, "player" | "teammate" | "enemy")
                && norm(relative(p, o.point, self.ratio)) < 0.045
                && self.mask.clear(o.point, p, true)
        });
        let one = contacts.next()?;
        contacts.next().is_none().then_some(one)
    }

    pub fn pass(&self) -> Option<Point> {
        let enemies: Vec<_> = self
            .objects
            .iter()
            .filter(|o| o.label == "enemy")
            .map(|o| self.offset(o.point))
            .collect();
        let pressure = enemies
            .iter()
            .copied()
            .map(norm)
            .fold(f64::INFINITY, f64::min);
        if pressure >= 0.32 {
            return None;
        }
        let mut best = None;
        let mut score = (0., 0.);
        for ally in self.objects.iter().filter(|o| o.label == "teammate") {
            let [dx, dy] = self.offset(ally.point);
            let d = dx.hypot(dy);
            if !(0.12..=0.34).contains(&d) {
                continue;
            }
            let space = enemies
                .iter()
                .map(|[x, y]| (dx - x).hypot(dy - y))
                .fold(f64::INFINITY, f64::min);
            if space < (pressure + 0.075).max(0.18) || (space, -d) <= score {
                continue;
            }
            let (ux, uy) = (dx / d, dy / d);
            if enemies.iter().any(|[x, y]| {
                let proj = x * ux + y * uy;
                proj > 0. && proj < d && (x * uy - y * ux).abs() < 0.065
            }) || !self.mask.clear(self.player.point, ally.point, true)
            {
                continue;
            }
            score = (space, -d);
            best = Some([ux, uy]);
        }
        best
    }
}

pub fn super_target(
    objects: &[Detection],
    mask: &Terrain,
    ratio: f64,
    entry: &Entry,
    showdown: bool,
) -> Option<Point> {
    let player = player(objects)?;
    let scene = Scene {
        objects,
        player,
        mask,
        ratio,
    };
    let mut best = f64::INFINITY;
    let mut aim = None;
    for o in objects {
        if !showdown && o.label == "ball" && scene.ball_near(o.point) {
            return None;
        }
        if o.label != "enemy" {
            continue;
        }
        let offset = scene.offset(o.point);
        let d = norm(offset);
        if d <= 1e-5 || d > entry.super_reach || d >= best {
            continue;
        }
        if entry.super_lob || mask.clear(player.point, o.point, false) {
            aim = unit(offset);
            best = d;
        }
    }
    aim
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn in_range_intercept() {
        assert_eq!(intercept([0.3, 0.], [0., 0.], 0.7, 0.4), Some([0.3, 0.]));
        assert!(intercept([0.2, 0.], [1., 0.], 0.7, 0.45).is_none());
        assert!(intercept([0.2, 0.], [0., 0.2], 1., 0.45).unwrap()[1] > 0.);
    }
}
