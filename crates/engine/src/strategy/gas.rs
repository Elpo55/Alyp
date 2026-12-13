use super::grid::{Cell, Grid};
use crate::vision::{GAS, Terrain};

pub(super) const MARGIN: u8 = 4;
pub(super) const SAFE: u8 = MARGIN + 2;

fn sample(cell: usize, n: usize, extent: usize) -> [usize; 3] {
    [1, 3, 5].map(|i| (cell * 6 + i) * extent / (n * 6))
}

pub(super) fn clearance(mask: &Terrain, w: usize, h: usize) -> Vec<u8> {
    if !mask.data.contains(&GAS) {
        return Vec::new();
    }
    let columns: Vec<_> = (0..w).map(|x| sample(x, w, mask.w)).collect();
    let mut field = vec![SAFE; w * h];
    for y in 0..h {
        let rows = sample(y, h, mask.h).map(|j| mask.row(j));
        for (x, &[a, b, c]) in columns.iter().enumerate() {
            let count = rows
                .iter()
                .map(|row| (row[a] == GAS) as u8 + (row[b] == GAS) as u8 + (row[c] == GAS) as u8)
                .sum::<u8>();
            if count >= 3 {
                field[y * w + x] = 0;
            }
        }
    }
    let mut connected = false;
    for i in 0..field.len() {
        if field[i] != 0 {
            continue;
        }
        let x = i % w;
        if x > 0 && field[i - 1] == 0
            || x + 1 < w && field[i + 1] == 0
            || i >= w && field[i - w] == 0
            || i + w < field.len() && field[i + w] == 0
        {
            connected = true;
        } else {
            field[i] = SAFE;
        }
    }
    if !connected || !field.contains(&SAFE) {
        return Vec::new();
    }
    for i in 0..field.len() {
        if i >= w {
            field[i] = field[i].min(field[i - w] + 1);
        }
        if i % w > 0 {
            field[i] = field[i].min(field[i - 1] + 1);
        }
    }
    for i in (0..field.len()).rev() {
        if i + w < field.len() {
            field[i] = field[i].min(field[i + w] + 1);
        }
        if i % w + 1 < w {
            field[i] = field[i].min(field[i + 1] + 1);
        }
    }
    field
}

impl Grid {
    pub fn gas_distance(&self, cell: Cell) -> u8 {
        self.clearance
            .get(self.index(cell))
            .copied()
            .unwrap_or(SAFE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        frame::Frame,
        settings::Settings,
        strategy::{Decision, Planner, Reduction, Route, Strategy, Tick},
        vision::Detection,
    };
    use std::sync::Arc;

    fn terrain(tile: impl Fn(usize, usize) -> u8) -> Terrain {
        let data = (0..3200).map(|i| tile(i % 80, i / 80)).collect();
        Terrain {
            w: 80,
            h: 40,
            data: Arc::new(data),
        }
    }

    fn decide(map: &Terrain, pos: Cell, ball: bool, showdown: bool) -> Decision {
        let settings = Settings::default();
        let player = Detection {
            label: "player",
            point: [(pos[0] as f64 + 0.5) / 80., (pos[1] as f64 + 0.5) / 40.],
            bounds: [0.47, 0.4, 0.53, 0.58],
            score: 0.9,
        };
        let cube = Detection {
            label: "power_cube",
            point: [0.9, 0.5],
            ..player
        };
        Strategy::default()
            .decide(&Tick {
                frame: &Frame::bgr(640, 320, vec![0; 640 * 320 * 3]).unwrap(),
                objects: &[player, cube],
                terrain: Some(map),
                settings: &settings,
                entry: &settings.queue[0],
                now: 1.,
                captured_at: 1.,
                ball,
                showdown,
            })
            .unwrap()
    }

    #[test]
    fn moves_inward_on_either_side_of_the_gas_boundary_even_with_a_cube_in_view() {
        let map = terrain(|x, _| if x >= 43 { GAS } else { 0 });
        for x in [39, 42, 43, 50] {
            for mode in [false, true] {
                let plan = decide(&map, [x, 20], false, mode);
                assert_eq!(plan.reason, "Avoiding Showdown gas");
                assert!(plan.direction.unwrap()[0] < 0.);
                assert!(plan.path.last().unwrap()[0] < 38. / 80.);
            }
        }
        let plan = decide(&map, [42, 20], true, false);
        assert_ne!(plan.reason, "Avoiding Showdown gas");
    }

    #[test]
    fn narrow_safe_strip_is_preferred_over_reentering_gas() {
        let map = terrain(|x, y| match (x, y) {
            (20..=25, _) | (30..=35, _) | (60, 10) => GAS,
            _ => 0,
        });
        let grid = Reduction::default().grid(&map, 2., true);
        assert_eq!(grid.gas_distance([60, 10]), SAFE);
        let mut planner = Planner::new(grid.clone());
        let path = planner.find([26, 20], Route::ClearGas);
        assert_eq!(path.last(), Some(&[27, 20]));
        assert!(path.iter().all(|&p| grid.gas_distance(p) != 0));
        assert!(
            planner
                .find([24, 20], Route::Nearest(vec![[60, 20]]))
                .is_empty()
        );
    }

    #[test]
    fn keeps_moving_when_there_is_no_more_clearance_to_gain() {
        let map = terrain(|x, _| if (26..30).contains(&x) { 0 } else { GAS });
        let grid = Reduction::default().grid(&map, 2., true);
        let mut planner = Planner::new(grid.clone());
        assert!(planner.find([27, 16], Route::ClearGas).is_empty());
        let path = planner.find([27, 16], Route::Nearest(vec![[28, 29]]));
        assert_eq!(path.last(), Some(&[28, 29]));
        assert!(path.iter().all(|&p| grid.gas_distance(p) >= 2));
        let decision = decide(&map, [27, 16], false, true);
        assert!(decision.direction.is_some());
        assert!(
            decision
                .path
                .iter()
                .all(|&p| grid.gas_distance(grid.cell(p)) >= 2)
        );
        assert!(clearance(&terrain(|_, _| GAS), 80, 40).is_empty());
    }

    #[test]
    fn does_not_alternate_between_escaping_and_collecting_a_cube_at_the_edge() {
        let map = terrain(|x, _| if x >= 43 { GAS } else { 0 });
        let grid = Reduction::default().grid(&map, 2., true);
        let mut planner = Planner::new(grid.clone());
        let safe = [37, 20];
        let near = [40, 20];
        let path = planner.find(safe, Route::Nearest(vec![near, [25, 20]]));
        assert_eq!(path.last(), Some(&[25, 20]));
        let plan = decide(&map, safe, false, true);
        assert!(
            plan.path
                .iter()
                .all(|&p| grid.gas_distance(grid.cell(p)) > MARGIN)
        );
    }

    #[test]
    fn path_detours_around_the_gas_and_does_not_pass_through_a_wall() {
        let map = terrain(|x, y| {
            if (32..40).contains(&x) && y >= 10 {
                GAS
            } else {
                0
            }
        });
        let grid = Reduction::default().grid(&map, 2., true);
        let mut planner = Planner::new(grid.clone());
        let target = [51, 25];
        let path = planner.find([12, 25], Route::Nearest(vec![target]));
        assert_eq!(path.last(), Some(&target));
        assert!(path.iter().all(|&p| grid.gas_distance(p) > 0));
        assert!(
            planner
                .find([12, 25], Route::Nearest(vec![[34, 25]]))
                .is_empty()
        );

        let wall = terrain(|x, y| {
            if x >= 43 {
                GAS
            } else if x == 38 && y >= 12 {
                1
            } else {
                0
            }
        });
        let plan = decide(&wall, [41, 18], false, true);
        assert!(plan.direction.unwrap()[1] < 0.);
        for [x, y] in plan.path {
            assert_ne!(wall.at((x * 80.) as _, (y * 40.) as _), 1);
            assert!(x < 43. / 80.);
        }
    }

    #[test]
    fn a_single_noisy_cell_is_ignored_and_a_mode_change_resets_the_cached_grid() {
        let map = terrain(|x, y| if [x, y] == [50, 25] { GAS } else { 0 });
        assert!(clearance(&map, 80, 40).is_empty());
        let map = terrain(|_, y| if y < 13 { GAS } else { 0 });
        let mut cache = Reduction::default();
        assert_eq!(cache.grid(&map, 2., true).gas_distance([20, 12]), 0);
        assert_eq!(cache.grid(&map, 2., false).gas_distance([20, 12]), SAFE);
    }
}
