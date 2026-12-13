use super::gas;
use crate::{settings::Point, vision::Terrain};
use std::sync::Arc;

pub(super) type Cell = [usize; 2];
const HEIGHT: usize = 40;

fn cell([x, y]: Point, w: usize, h: usize) -> Cell {
    [
        ((x * w as f64) as usize).min(w - 1),
        ((y * h as f64) as usize).min(h - 1),
    ]
}

const fn wall(id: u8) -> bool {
    matches!(id, 1 | 3 | 4 | 5 | 6 | 13)
}

impl Terrain {
    pub fn clear(&self, from: Point, to: Point, contact: bool) -> bool {
        let [x, y] = cell(from, self.w, self.h);
        let [x1, y1] = cell(to, self.w, self.h);
        let (mut x, mut y) = (x as i32, y as i32);
        let (x1, y1) = (x1 as i32, y1 as i32);
        let (dx, dy) = ((x1 - x).abs(), (y1 - y).abs());
        let (sx, sy) = ((x1 - x).signum(), (y1 - y).signum());
        let blocked = |x: i32, y: i32| {
            let id = self.data[y as usize * self.w + x as usize];
            if contact {
                wall(id)
            } else {
                matches!(id, 1 | 5 | 6 | 13)
            }
        };
        let mut crossing = dy - dx;
        while x != x1 || y != y1 {
            match crossing.cmp(&0) {
                std::cmp::Ordering::Equal => {
                    if blocked(x + sx, y) || blocked(x, y + sy) {
                        return false;
                    }
                    x += sx;
                    y += sy;
                    crossing += 2 * (dy - dx);
                }
                std::cmp::Ordering::Less => {
                    x += sx;
                    crossing += 2 * dy;
                }
                std::cmp::Ordering::Greater => {
                    y += sy;
                    crossing -= 2 * dx;
                }
            }
            if blocked(x, y) {
                return false;
            }
        }
        true
    }
}

#[derive(Default, Clone, Copy)]
struct Tile {
    wall: f32,
    cost: f32,
}

const TABLE: [Tile; 256] = {
    let mut table = [Tile { wall: 0., cost: 1. }; 256];
    let mut i = 0;
    while i < 256 {
        if wall(i as u8) {
            table[i].wall = 1.;
        }
        i += 1;
    }
    table[11].cost = 2.;
    table[12].cost = 8.;
    table[255].cost = 3.;
    table
};

impl Tile {
    fn add(&mut self, other: Self, area: f32) {
        self.wall += other.wall * area;
        self.cost += other.cost * area;
    }
}

struct Area {
    start: usize,
    end: usize,
    lead: f32,
    middle: f32,
    tail: f32,
}

impl Area {
    fn axis(src: usize, dst: usize) -> Vec<Self> {
        let scale = 1. / (dst as f64 / src as f64);
        (0..dst)
            .map(|i| {
                let left = i as f64 * scale;
                let right = (left + scale).min(src as f64);
                let span = scale.min(src as f64 - left);
                let overlap = |x: usize| right.min(x as f64 + 1.) - left.max(x as f64);
                let mut start = (left as usize).min(src - 1);
                let mut end = (right as usize).min(src - 1);
                if start < end && overlap(start) <= 1e-3 {
                    start += 1;
                }
                if start < end && overlap(end) <= 1e-3 {
                    end -= 1;
                }
                Self {
                    start,
                    end,
                    lead: (overlap(start) / span) as f32,
                    middle: (1. / span) as f32,
                    tail: (overlap(end) / span) as f32,
                }
            })
            .collect()
    }
    fn weight(&self, x: usize) -> f32 {
        if x == self.start {
            self.lead
        } else if x == self.end {
            self.tail
        } else {
            self.middle
        }
    }
    fn sum(&self, row: &[u8]) -> Tile {
        let mut t = Tile::default();
        t.add(TABLE[row[self.start] as usize], self.lead);
        if self.end > self.start {
            for &id in &row[self.start + 1..self.end] {
                t.add(TABLE[id as usize], self.middle);
            }
            t.add(TABLE[row[self.end] as usize], self.tail);
        }
        t
    }
}

#[derive(Default)]
pub(super) struct Reduction {
    dimensions: [usize; 3],
    avoid_gas: bool,
    horizontal: Vec<Area>,
    vertical: Vec<Area>,
    row: Vec<Tile>,
    tiles: Vec<Tile>,
    costs: Vec<f32>,
    last: Option<Terrain>,
    grid: Option<Arc<Grid>>,
}

impl Reduction {
    pub fn grid(&mut self, terrain: &Terrain, ratio: f64, avoid_gas: bool) -> Arc<Grid> {
        let w = ((40. * ratio).round_ties_even() as usize).clamp(12, 1024);
        let dimensions = [terrain.w, terrain.h, w];
        if dimensions != self.dimensions {
            self.dimensions = dimensions;
            self.horizontal = Area::axis(terrain.w, w);
            self.vertical = Area::axis(terrain.h, HEIGHT);
            self.row.resize(w, Tile::default());
            self.tiles.resize(w * HEIGHT, Tile::default());
            self.costs.resize(w * HEIGHT, 0.);
        } else if self.avoid_gas == avoid_gas
            && self
                .last
                .as_ref()
                .is_some_and(|last| Arc::ptr_eq(&last.data, &terrain.data))
        {
            return self.grid.as_ref().unwrap().clone();
        }
        self.reduce(terrain, w);
        self.avoid_gas = avoid_gas;
        let clearance = if avoid_gas {
            gas::clearance(terrain, w, HEIGHT)
        } else {
            Vec::new()
        };
        for (cost, distance) in self.costs.iter_mut().zip(&clearance) {
            if *cost > 0. {
                *cost += match distance {
                    0 => 10.,
                    1 => 5.,
                    2 => 2.,
                    3 => 1.,
                    _ => 0.,
                };
            }
        }
        self.last = Some(terrain.clone());
        if let Some(grid) = &self.grid
            && grid.costs == self.costs
            && grid.clearance == clearance
        {
            return grid.clone();
        }
        let grid = Arc::new(Grid {
            w,
            h: HEIGHT,
            costs: self.costs.clone(),
            clearance,
        });
        self.grid = Some(grid.clone());
        grid
    }

    fn reduce(&mut self, mask: &Terrain, w: usize) {
        if mask.w.is_multiple_of(w) && mask.h.is_multiple_of(HEIGHT) {
            let (cols, rows) = (mask.w / w, mask.h / HEIGHT);
            let scale = 1. / (cols * rows) as f32;
            for (i, tile) in self.tiles.iter_mut().enumerate() {
                let start = (i / w) * rows * mask.w + (i % w) * cols;
                let mut sum = Tile::default();
                for y in 0..rows {
                    let x = start + y * mask.w;
                    for &id in &mask.data[x..x + cols] {
                        sum.add(TABLE[id as usize], 1.);
                    }
                }
                *tile = Tile {
                    wall: sum.wall * scale,
                    cost: sum.cost * scale,
                };
            }
        } else {
            let mut cached = usize::MAX;
            for (area, sums) in self.vertical.iter().zip(self.tiles.chunks_exact_mut(w)) {
                sums.fill(Tile::default());
                for sy in area.start..=area.end {
                    if cached != sy {
                        let source = &mask.data[sy * mask.w..(sy + 1) * mask.w];
                        for (t, col) in self.row.iter_mut().zip(&self.horizontal) {
                            *t = col.sum(source);
                        }
                        cached = sy;
                    }
                    let weight = area.weight(sy);
                    for (dst, src) in sums.iter_mut().zip(&self.row) {
                        dst.add(*src, weight);
                    }
                }
            }
        }
        let wall = |i: usize| self.tiles[i].wall > 0.25;
        for (i, cost) in self.costs.iter_mut().enumerate() {
            let x = i % w;
            let blocked = wall(i)
                || i >= w && wall(i - w)
                || i + w < self.tiles.len() && wall(i + w)
                || x > 0 && wall(i - 1)
                || x + 1 < w && wall(i + 1);
            *cost = if blocked {
                0.
            } else {
                self.tiles[i].cost.max(1.)
            };
        }
    }
}

#[derive(Debug)]
pub(super) struct Grid {
    pub w: usize,
    pub h: usize,
    pub costs: Vec<f32>,
    pub clearance: Vec<u8>,
}

impl Grid {
    pub fn cell(&self, p: Point) -> Cell {
        cell(p, self.w, self.h)
    }
    pub fn index(&self, [x, y]: Cell) -> usize {
        y * self.w + x
    }
    pub fn cost(&self, p: Cell) -> f32 {
        self.costs[self.index(p)]
    }
    pub fn center(&self, [x, y]: Cell) -> Point {
        [
            (x as f64 + 0.5) / self.w as f64,
            (y as f64 + 0.5) / self.h as f64,
        ]
    }
    pub fn changed(&self, other: &Self) -> bool {
        self.w != other.w
            || self.h != other.h
            || self
                .costs
                .iter()
                .zip(&other.costs)
                .filter(|(a, b)| a != b)
                .nth(self.costs.len() * 12 / 100)
                .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn corner_and_water() {
        let mut m = Terrain {
            w: 2,
            h: 2,
            data: Arc::new(vec![0, 1, 0, 0]),
        };
        assert!(!m.clear([0., 0.], [1., 1.], false));
        Arc::make_mut(&mut m.data)[1] = 3;
        assert!(m.clear([0., 0.], [1., 1.], false));
        assert!(!m.clear([0., 0.], [1., 1.], true));
    }
    #[test]
    fn footprints_and_reuse() {
        let mut mask = Terrain {
            w: 80,
            h: 40,
            data: Arc::new(vec![0; 3200]),
        };
        Arc::make_mut(&mut mask.data)[81] = 1;
        let mut cache = Reduction::default();
        let g = cache.grid(&mask, 2., true);
        assert_eq!(g.cost([0, 1]), 0.);
        assert_eq!(g.cost([2, 2]), 1.);
        assert!(Arc::ptr_eq(&g, &cache.grid(&mask, 2., true)));
        Arc::make_mut(&mut mask.data)[81] = 12;
        assert_eq!(cache.grid(&mask, 2., true).cost([1, 1]), 8.);
    }
}
