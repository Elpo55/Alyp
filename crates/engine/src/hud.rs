use crate::{
    frame::Frame,
    settings::{Point, Region},
    vision::Detection,
};

const SCALE: i32 = 4096;

const fn divisors(n: i32) -> [i32; 256] {
    let mut table = [0; 256];
    let mut i = 1;
    while i < 256 {
        let whole = n / i;
        let rem = 2 * (n % i);
        table[i as usize] = whole + (rem > i || rem == i && whole % 2 == 1) as i32;
        i += 1;
    }
    table
}

const SAT: [i32; 256] = divisors(255 * SCALE);
const HUE: [i32; 256] = divisors(30 * SCALE);

#[derive(Clone, Copy)]
pub struct Hsv(pub i32, pub i32, pub i32, pub i32, pub i32, pub i32);

impl Hsv {
    #[inline]
    pub fn matches(self, p: &[u8]) -> bool {
        let (b, g, r) = (p[0] as i32, p[1] as i32, p[2] as i32);
        let v = b.max(g).max(r);
        if v < self.4 || v > self.5 {
            return false;
        }
        let d = v - b.min(g).min(r);
        let s = (d * SAT[v as usize] + SCALE / 2) / SCALE;
        if s < self.2 || s > self.3 {
            return false;
        }
        let sector = if v == r {
            g - b
        } else if v == g {
            b - r + 2 * d
        } else {
            r - g + 4 * d
        };
        let mut h = sector * HUE[d as usize] + SCALE / 2;
        if h < 0 {
            h += 180 * SCALE;
        }
        h >= self.0 * SCALE && h < (self.1 + 1) * SCALE
    }
}

pub fn charged(frame: &Frame, [x, y]: Point, [low, high]: [i32; 2]) -> bool {
    let x = (x.clamp(0., 1.) * frame.w as f64) as usize;
    let y = (y.clamp(0., 1.) * frame.h as f64) as usize;
    let r = ((0.035 * frame.h as f64).round_ties_even() as usize).max(2);
    let (left, right) = (x.saturating_sub(r), (x + r + 1).min(frame.w));
    let (top, bottom) = (y.saturating_sub(r), (y + r + 1).min(frame.h));
    let color = Hsv(low, high, 120, 255, 125, 255);
    let mut remaining = (right - left) * (bottom - top);
    let needed = (remaining as f64 * 0.23) as usize + 1;
    let mut n = 0;
    for y in top..bottom {
        n += frame.row(y)[3 * left..3 * right]
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|&p| color.matches(p))
            .count();
        remaining -= right - left;
        if n >= needed {
            return true;
        }
        if n + remaining < needed {
            return false;
        }
    }
    false
}

pub fn possession(frame: &Frame) -> bool {
    let stride = ((frame.h as f64 / 180.).round_ties_even() as usize).max(1);
    let blue = Hsv(82, 111, 65, 255, 145, 255);
    let coverage = |left: f64, top: f64, right: f64, bottom: f64| {
        let x = |v: f64| (frame.w as f64 * v).round_ties_even() as usize;
        let y = |v: f64| (frame.h as f64 * v).round_ties_even() as usize;
        let mut n = 0;
        let mut total = 0;
        for row in (y(top)..y(bottom)).step_by(stride) {
            for pixel in frame.row(row)[3 * x(left)..3 * x(right)]
                .as_chunks::<3>()
                .0
                .iter()
                .step_by(stride)
            {
                total += 1;
                n += blue.matches(pixel) as usize;
            }
        }
        n as f64 / total.max(1) as f64
    };
    let band = |top, bottom, min, combined| {
        let left = coverage(0.007, top, 0.045, bottom);
        if left < min {
            return false;
        }
        let right = coverage(0.955, top, 0.993, bottom);
        right >= min && left + right >= combined
    };
    band(0.74, 0.98, 0.24, 0.72) && band(0.08, 0.32, 0.22, 0.44)
}

pub fn gas(frame: &Frame, player: &Detection, far: bool) -> Option<Point> {
    let step = if far { 2 } else { 1 };
    let (w, h) = (frame.w.div_ceil(step), frame.h.div_ceil(step));
    let scale = (w as f64 / 1920.).min(h as f64 / 1080.);
    let [x1, _, x2, y2] = player.bounds;
    let px = ((x1 + x2) * w as f64 / 2.).round_ties_even() as usize;
    let py = (y2 * h as f64 - 53. * scale).round_ties_even() as usize;
    let radius = ((212. * step as f64 * scale).round_ties_even() as usize).max(1);
    let (x0, y0) = (px.saturating_sub(radius), py.saturating_sub(radius));
    let (x1, y1) = ((px + radius).min(w), (py + radius).min(h));
    if x0 >= x1 || y0 >= y1 {
        return None;
    }
    let color = Hsv(30, 57, 90, 114, 221, 235);
    let (mut left, mut top, mut total) = (0, 0, 0);
    for y in y0..y1 {
        let line = frame.row(y * step);
        let mut n = 0;
        for x in x0..x1 {
            let i = x * step * 3;
            if (219..=235).contains(&line[i + 1]) && color.matches(&line[i..i + 3]) {
                left += (x < px) as usize;
                n += 1;
            }
        }
        if y < py {
            top += n;
        }
        total += n;
    }
    if total == 0 {
        return None;
    }
    let diff = |before: usize, split: usize, len: usize, cross: usize| {
        if split == 0 || split >= len {
            return 0.;
        }
        let density = |n: usize, d: usize| {
            let v = n as f64 / (d * cross) as f64;
            if v > 7000. / (2. * 212. * 212.) {
                v
            } else {
                0.
            }
        };
        density(total - before, len - split) - density(before, split)
    };
    let dx = diff(left, px - x0, x1 - x0, y1 - y0);
    let dy = diff(top, py - y0, y1 - y0, x1 - x0);
    let length = dx.hypot(dy);
    if length == 0. {
        return None;
    }
    Some([
        player.point[0] + radius as f64 * dx / (length * w as f64),
        player.point[1] + radius as f64 * dy / (length * h as f64),
    ])
}

struct Stats {
    n: usize,
    mean: [f64; 3],
    varied: bool,
}

fn sample(frame: &Frame, [l, t, r, b]: Region, mut visit: impl FnMut(&[u8])) {
    let x = |u: f64| (frame.w as f64 * u) as usize;
    let y = |v: f64| (frame.h as f64 * v) as usize;
    for j in (y(t)..y(b)).step_by(8) {
        for p in frame.row(j)[3 * x(l)..3 * x(r)]
            .as_chunks::<3>()
            .0
            .iter()
            .step_by(8)
        {
            visit(p);
        }
    }
}

fn stats(frame: &Frame, region: Region) -> Stats {
    let mut n = 0;
    let mut sums = [0_u64; 3];
    let mut squares = [0_u64; 3];
    sample(frame, region, |p| {
        n += 1;
        for i in 0..3 {
            let v = p[i] as u64;
            sums[i] += v;
            squares[i] += v * v;
        }
    });
    let factor = 1. / n.max(1) as f64;
    let mean = sums.map(|v| v as f64 * factor);
    let varied = (0..3).any(|i| squares[i] as f64 * factor - mean[i] * mean[i] > 25.);
    Stats { n, mean, varied }
}

pub fn connection_panel(frame: &Frame) -> bool {
    let center = [0.48, 0.43, 0.66, 0.60];
    let middle = stats(frame, center);
    if middle.n == 0 || middle.mean.iter().any(|v| !(12.0..=58.0).contains(v)) {
        return false;
    }
    if middle.varied {
        let right = stats(frame, [0.67, 0.53, 0.73, 0.59]);
        if right.n == 0 || right.varied {
            return false;
        }
        let mean = right.mean.map(f64::round_ties_even);
        let mut count = 0;
        sample(frame, center, |p| {
            if (0..3).all(|i| (p[i] as f64 - mean[i]).abs() <= 6.) {
                count += 1;
            }
        });
        if (count as f64) < 0.85 * middle.n as f64 {
            return false;
        }
    }
    let top = stats(frame, [0.48, 0.26, 0.66, 0.34]);
    top.n != 0 && (0..3).any(|i| (middle.mean[i] - top.mean[i]).abs() >= 8.)
}
