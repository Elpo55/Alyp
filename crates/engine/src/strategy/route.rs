use super::grid::{Cell, Grid};
use crate::{settings::Point, vision::Terrain};
use std::{cmp::Ordering, collections::BinaryHeap, sync::Arc};

const ANGLES: [Point; 8] = [
    [1., 0.],
    [0.707, 0.707],
    [0.707, -0.707],
    [0., 1.],
    [0., -1.],
    [-1., 0.],
    [-0.707, 0.707],
    [-0.707, -0.707],
];

#[derive(Clone, Copy, PartialEq)]
struct Node(f32, usize);

impl Eq for Node {}
impl PartialOrd for Node {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Node {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .0
            .total_cmp(&self.0)
            .then_with(|| other.1.cmp(&self.1))
    }
}

#[derive(Default)]
struct Search {
    score: Vec<f32>,
    parent: Vec<usize>,
    targets: Vec<bool>,
    open: BinaryHeap<Node>,
}

enum Goal<'a> {
    Any(&'a [Cell]),
    Closest(Cell),
    ClearGas,
}

impl Search {
    fn find(&mut self, grid: &Grid, start: Cell, goal: Goal<'_>) -> Vec<Cell> {
        let goals: &[Cell] = match &goal {
            Goal::Any([]) => return vec![],
            Goal::Any(cells) => cells,
            Goal::Closest(cell) => std::slice::from_ref(cell),
            Goal::ClearGas if grid.clearance.is_empty() => return vec![],
            Goal::ClearGas => &[],
        };
        let clear_gas = matches!(goal, Goal::ClearGas);
        let partial = matches!(goal, Goal::Closest(_));
        let (w, h) = (grid.w, grid.h);
        let size = w * h;
        let clearance = grid.gas_distance(start);
        let can_leave = clearance == 0;
        let minimum = if clear_gas {
            1
        } else {
            clearance.clamp(1, super::gas::MARGIN + 1)
        };
        let walkable = |i: usize| {
            grid.costs[i] >= 1. && (grid.clearance.is_empty() || grid.clearance[i] >= minimum)
        };
        let mut min = [w, h];
        let mut max = [0, 0];
        let many = goals.len() > 1;
        if many {
            self.targets.resize(size, false);
            self.targets.fill(false);
        }
        let mut single = usize::MAX;
        for &p in goals {
            let i = grid.index(p);
            if !partial && !walkable(i) && p != start {
                continue;
            }
            if start == p {
                return vec![start];
            }
            single = i;
            if many {
                self.targets[i] = true;
            }
            for k in 0..2 {
                min[k] = min[k].min(p[k]);
                max[k] = max[k].max(p[k]);
            }
        }
        if clear_gas {
            min = [0, 0];
            max = [w - 1, h - 1];
        } else if single == usize::MAX {
            return vec![];
        }
        let distance = |x: usize, y: usize| {
            let dx = x.abs_diff(x.clamp(min[0], max[0]));
            let dy = y.abs_diff(y.clamp(min[1], max[1]));
            dx.max(dy) as f32 + 0.41421356 * dx.min(dy) as f32
        };
        let origin = grid.index(start);
        self.score.resize(size, f32::INFINITY);
        self.score.fill(f32::INFINITY);
        self.score[origin] = 0.;
        self.parent.resize(size, usize::MAX);
        self.open.clear();
        self.open.push(Node(distance(start[0], start[1]), origin));
        let mut closest = origin;
        let mut remaining = usize::MAX;
        while let Some(Node(estimate, i)) = self.open.pop() {
            let (x, y) = (i % w, i / w);
            let current = self.score[i];
            if estimate > current + distance(x, y) {
                continue;
            }
            if clear_gas {
                if grid.clearance[i] > grid.clearance[closest] {
                    closest = i;
                    if grid.clearance[i] == super::gas::SAFE {
                        break;
                    }
                }
            } else if i == single || many && self.targets[i] {
                closest = i;
                break;
            }
            let in_gas = can_leave && grid.clearance[i] == 0;
            let allowed = |j| walkable(j) || in_gas && grid.costs[j] >= 1.;
            if partial {
                let d = x.abs_diff(min[0]).pow(2) + y.abs_diff(min[1]).pow(2);
                if d < remaining {
                    remaining = d;
                    closest = i;
                }
            }
            let mut visit = |nx: usize, ny: usize| {
                let j = ny * w + nx;
                if !allowed(j) {
                    return;
                }
                let scale = if nx != x && ny != y {
                    std::f32::consts::SQRT_2
                } else {
                    1.
                };
                let cost = current + scale * grid.costs[j];
                if cost < self.score[j] {
                    self.score[j] = cost;
                    self.parent[j] = i;
                    self.open.push(Node(cost + distance(nx, ny), j));
                }
            };
            let west = x > 0 && allowed(i - 1);
            let east = x + 1 < w && allowed(i + 1);
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                if ny != y && !allowed(ny * w + x) {
                    continue;
                }
                if west {
                    visit(x - 1, ny);
                }
                if ny != y {
                    visit(x, ny);
                }
                if east {
                    visit(x + 1, ny);
                }
            }
        }
        if !partial && closest == origin {
            return vec![];
        }
        let mut path = vec![];
        loop {
            path.push([closest % w, closest / w]);
            if closest == origin {
                break;
            }
            closest = self.parent[closest];
        }
        path.reverse();
        path
    }

    fn escape(
        &mut self,
        grid: &Grid,
        origin: Cell,
        enemy: Cell,
        goals: &[(Cell, bool)],
        others: &[Cell],
    ) -> Vec<Cell> {
        let clearance = |p: Cell| {
            let squared = |t: Cell| p[0].abs_diff(t[0]).pow(2) + p[1].abs_diff(t[1]).pow(2);
            let d = others
                .iter()
                .copied()
                .map(squared)
                .fold(squared(enemy), usize::min);
            (d as f64).sqrt()
        };
        let initial = clearance(origin);
        let mut best = vec![origin];
        let mut score = 0.;
        for &(goal, straight) in goals {
            let path = self.find(grid, origin, Goal::Closest(goal));
            let mut gain = 0.;
            let mut least = 0_f64;
            let mut penalty = 0.;
            for &p in path.iter().take(5).skip(1) {
                gain = clearance(p) - initial;
                least = least.min(gain);
                penalty += grid.cost(p) - 1.;
            }
            let value = (gain + 2. * least) as f32 - 0.2 * penalty;
            if value > score {
                score = value;
                best = path;
            }
            if straight && value >= 3. {
                break;
            }
        }
        best
    }
}

fn escape_goals(grid: &Grid, [x, y]: Cell, heading: Option<Point>) -> Vec<(Cell, bool)> {
    let [dx, dy] = heading.unwrap_or([0., 1.]);
    let radius = grid.h as f64 * 0.22;
    let mut goals = Vec::with_capacity(8);
    for (i, &[c, s]) in ANGLES
        .iter()
        .take(if heading.is_some() { 5 } else { 8 })
        .enumerate()
    {
        let gx = (x as f64 + radius * (dx * c - dy * s)).round_ties_even() as usize;
        let gy = (y as f64 + radius * (dy * c + dx * s)).round_ties_even() as usize;
        let goal = [gx.min(grid.w - 1), gy.min(grid.h - 1)];
        if goal != [x, y] && !goals.iter().any(|&(p, _)| p == goal) {
            goals.push((goal, i == 0));
        }
    }
    goals
}

pub(super) fn support_goals(
    player: Point,
    mates: &[Point],
    terrain: &Terrain,
    grid: &Grid,
    ratio: f64,
) -> Vec<Cell> {
    let mut goals = Vec::with_capacity(mates.len() * 5);
    for &mate in mates {
        let Some([dx, dy]) = super::unit(super::relative(player, mate, ratio)) else {
            continue;
        };
        for &[c, s] in &ANGLES[..5] {
            let x = mate[0] + 0.16 * (dx * c - dy * s) / ratio;
            let y = mate[1] + 0.16 * (dy * c + dx * s);
            if x <= 0. || x >= 1. || y <= 0. || y >= 1. {
                continue;
            }
            let p = grid.cell([x, y]);
            if grid.cost(p) > 0. && terrain.clear(grid.center(p), mate, true) {
                goals.push(p);
            }
        }
    }
    goals.sort_unstable();
    goals.dedup();
    goals
}

pub(super) type Path = Arc<[Cell]>;

#[derive(PartialEq)]
pub(super) enum Route {
    ClearGas,
    Nearest(Vec<Cell>),
    Move {
        target: Cell,
        alternatives: Vec<Cell>,
        opposite: Option<Cell>,
    },
    Escape {
        threat: Cell,
        heading: Option<Point>,
        others: Vec<Cell>,
        gas: bool,
    },
}

struct Cached {
    route: Route,
    origin: Cell,
    path: Path,
}

pub(super) struct Planner {
    pub grid: Arc<Grid>,
    search: Search,
    cache: [Option<Cached>; 3],
}

impl Planner {
    pub fn new(grid: Arc<Grid>) -> Self {
        Self {
            grid,
            search: Search::default(),
            cache: Default::default(),
        }
    }
    pub fn update(&mut self, grid: Arc<Grid>) {
        if !Arc::ptr_eq(&self.grid, &grid) {
            self.grid = grid;
            self.cache = Default::default();
        }
    }
    pub fn find(&mut self, start: Cell, route: Route) -> Path {
        let slot = match route {
            Route::Nearest(_) | Route::ClearGas => 0,
            Route::Move { .. } => 1,
            Route::Escape { .. } => 2,
        };
        if let Some(prev) = &self.cache[slot]
            && prev.origin == start
            && prev.route == route
        {
            return prev.path.clone();
        }
        let grid = &self.grid;
        let search = &mut self.search;
        let path: Path = match &route {
            Route::ClearGas => search.find(grid, start, Goal::ClearGas),
            Route::Nearest(goals) => search.find(grid, start, Goal::Any(goals)),
            Route::Move {
                target,
                alternatives,
                opposite,
            } => {
                let mut path = search.find(grid, start, Goal::Any(alternatives));
                if path.is_empty() {
                    path = search.find(grid, start, Goal::Closest(*target));
                }
                let safe = |path: &[Cell]| path.iter().skip(1).all(|p| grid.cost(*p) <= 1.);
                if let Some(other) = opposite
                    && (path.len() < 2 || path.last() != Some(target) || !safe(&path))
                {
                    let alternate = search.find(grid, start, Goal::Any(&[*other]));
                    if !alternate.is_empty() && safe(&alternate) {
                        path = alternate;
                    }
                }
                path
            }
            Route::Escape {
                threat,
                heading,
                others,
                gas,
            } => {
                let goals = escape_goals(grid, start, *heading);
                let mut path = search.escape(grid, start, *threat, &goals, others);
                if *gas && !others.is_empty() && path.len() == 1 {
                    path = search.escape(grid, start, *threat, &goals, &[]);
                }
                path
            }
        }
        .into();
        self.cache[slot] = Some(Cached {
            route,
            origin: start,
            path: path.clone(),
        });
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_corner_cutting_and_partial_paths() {
        let mut grid = Grid {
            w: 4,
            h: 3,
            costs: vec![1.; 12],
            clearance: Vec::new(),
        };
        grid.costs[1] = 0.;
        grid.costs[4] = 0.;
        let mut search = Search::default();
        assert_eq!(search.find(&grid, [0, 0], Goal::Closest([1, 1])), [[0, 0]]);
        assert!(
            search
                .find(&grid, [0, 0], Goal::Any(&[[1, 1], [3, 1]]))
                .is_empty()
        );
        grid.costs[4] = 1.;
        assert_eq!(
            search.find(&grid, [0, 0], Goal::Any(&[[1, 1], [3, 1]])),
            [[0, 0], [0, 1], [1, 1]]
        );
    }
}
