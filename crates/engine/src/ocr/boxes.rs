use anyhow::{Result, ensure};
use cv_core::Point;
use cv_imgproc::{box_points, min_area_rect};
use solidmesh_clipper::{JoinType, Point64, clipper_statics::offset_closed_polygons};

pub(super) type Quad = [[f64; 2]; 4];

#[derive(Clone, Copy)]
struct Span {
    start: usize,
    end: usize,
    id: usize,
}

fn components(pred: &[f32], w: usize) -> Vec<Vec<Point>> {
    let mut previous: Vec<Span> = vec![];
    let mut row: Vec<Span> = vec![];
    let mut active = vec![0u8; w];
    let mut bounds: Vec<Vec<Point>> = vec![];
    for (y, values) in pred.chunks_exact(w).enumerate() {
        let above = if y == 0 {
            values
        } else {
            &pred[(y - 1) * w..y * w]
        };
        for ((on, &a), &b) in active.iter_mut().zip(values).zip(above) {
            *on = (a > 0.3 || b > 0.3) as u8;
        }
        row.clear();
        let mut next = 0;
        let mut x = 0;
        while x < w {
            x += active[x..].iter().take_while(|v| **v == 0).count();
            if x == w {
                break;
            }
            let start = x;
            x += active[x..].iter().take_while(|v| **v != 0).count();
            let end = x.min(w - 1);
            if let Some(last) = row.last_mut()
                && start <= last.end + 1
            {
                last.end = end;
            } else {
                row.push(Span {
                    start,
                    end,
                    id: usize::MAX,
                });
            }
        }
        for j in 0..row.len() {
            let Span { start, end, .. } = row[j];
            while next < previous.len() && previous[next].end + 1 < start {
                next += 1;
            }
            let mut id = usize::MAX;
            let mut index = next;
            while index < previous.len() && previous[index].start <= end + 1 {
                let other = previous[index].id;
                if id == usize::MAX {
                    id = other;
                } else if other != id {
                    let more = std::mem::take(&mut bounds[other]);
                    bounds[id].extend(more);
                    for span in previous.iter_mut().chain(&mut row[..j]) {
                        if span.id == other {
                            span.id = id;
                        }
                    }
                }
                index += 1;
            }
            if id == usize::MAX {
                if bounds.len() >= 4096 {
                    return vec![];
                }
                id = bounds.len();
                bounds.push(Vec::new());
            }
            row[j].id = id;
            bounds[id].push(Point::new(start as i32, y as i32));
            bounds[id].push(Point::new(end as i32, y as i32));
        }
        std::mem::swap(&mut previous, &mut row);
    }
    bounds
}

fn ordered(mut pts: Quad) -> Quad {
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let [mut tl, mut bl, mut tr, mut br] = pts;
    if tl[1] > bl[1] {
        std::mem::swap(&mut tl, &mut bl);
    }
    if tr[1] > br[1] {
        std::mem::swap(&mut tr, &mut br);
    }
    [tl, tr, br, bl]
}

fn rectangle(points: &[Point], min_side: f64) -> Option<Quad> {
    if points.len() < 4 {
        return None;
    }
    let rect = min_area_rect(points).ok()?;
    if rect.size.0.min(rect.size.1) < min_side {
        return None;
    }
    Some(ordered(
        box_points(&rect).map(|(x, y)| [x as f32 as f64, y as f32 as f64]),
    ))
}

fn confident(pred: &[f32], w: usize, h: usize, quad: &Quad) -> bool {
    let top = quad.iter().map(|p| p[1] as i32).min().unwrap().max(0);
    let bottom = quad
        .iter()
        .map(|p| p[1] as i32)
        .max()
        .unwrap()
        .min(h as i32 - 1);
    if bottom < top {
        return false;
    }
    let mut spans = vec![(w as i32, -1); (bottom - top + 1) as usize];
    for i in 0..4 {
        let [mut x, mut y] = quad[i].map(|v| v as i32);
        let [mut x2, mut y2] = quad[(i + 1) % 4].map(|v| v as i32);
        if x > x2 {
            std::mem::swap(&mut x, &mut x2);
            std::mem::swap(&mut y, &mut y2);
        }
        let dx = x2 - x;
        let dy = (y2 - y).abs();
        let sy = (y2 - y).signum();
        let mut error = dx.max(dy) - 2 * dx.min(dy);
        for _ in 0..=dx.max(dy) {
            if (top..=bottom).contains(&y) {
                let span = &mut spans[(y - top) as usize];
                span.0 = span.0.min(x);
                span.1 = span.1.max(x);
            }
            if error < 0 {
                if dx >= dy {
                    y += sy;
                } else {
                    x += 1;
                }
                error += 2 * dx.max(dy);
            }
            if dx >= dy {
                x += 1;
            } else {
                y += sy;
            }
            error -= 2 * dx.min(dy);
        }
    }
    let mut total = 0.;
    let mut n = 0;
    for (i, (left, right)) in spans.into_iter().enumerate() {
        let (l, r) = (left.max(0), right.min(w as i32 - 1));
        if l > r {
            continue;
        }
        let offset = (top as usize + i) * w;
        total += pred[offset + l as usize..=offset + r as usize]
            .iter()
            .map(|v| *v as f64)
            .sum::<f64>();
        n += r - l + 1;
    }
    n > 0 && total >= n as f64 * 0.5
}

pub(super) fn length(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn expanded(q: Quad) -> Option<Quad> {
    let dx = length(q[0], q[1]);
    let dy = length(q[0], q[3]);
    let delta = 0.8 * dx * dy / (dx + dy);
    let shape = q
        .into_iter()
        .map(|[x, y]| Point64::new(x as i64, y as i64))
        .collect();
    let paths = offset_closed_polygons(&vec![shape], delta, JoinType::Round, 2., 0.25).ok()?;
    let points: Vec<_> = paths
        .into_iter()
        .flatten()
        .map(|p| Point::new(p.x as i32, p.y as i32))
        .collect();
    rectangle(&points, 5.)
}

pub(super) fn detect(
    pred: &[f32],
    w: usize,
    h: usize,
    width: usize,
    height: usize,
) -> Result<Vec<Quad>> {
    ensure!(
        w * h == pred.len() && w > 0 && h > 0,
        "Invalid OCR probability map"
    );
    let mut boxes = Vec::new();
    for component in components(pred, w)
        .iter()
        .rev()
        .filter(|c| !c.is_empty())
        .take(1000)
    {
        let Some(q) = rectangle(component, 3.) else {
            continue;
        };
        if !confident(pred, w, h, &q) {
            continue;
        }
        let Some(q) = expanded(q) else {
            continue;
        };
        let scale = |v: f64, from: usize, to: usize| {
            (v as f32 / from as f32 * to as f32)
                .round_ties_even()
                .clamp(0., (to - 1) as f32) as f64
        };
        let q = ordered(q.map(|[x, y]| [scale(x, w, width), scale(y, h, height)]));
        if length(q[0], q[1]) >= 4. && length(q[0], q[3]) >= 4. {
            boxes.push(q);
        }
    }
    boxes.sort_by(|a, b| {
        a[0][1]
            .total_cmp(&b[0][1])
            .then_with(|| a[0][0].total_cmp(&b[0][0]))
    });
    for i in 1..boxes.len() {
        for j in (1..=i).rev() {
            if (boxes[j][0][1] - boxes[j - 1][0][1]).abs() >= 10.
                || boxes[j][0][0] >= boxes[j - 1][0][0]
            {
                break;
            }
            boxes.swap(j, j - 1);
        }
    }
    Ok(boxes)
}
