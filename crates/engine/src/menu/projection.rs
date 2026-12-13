use crate::frame::Frame;
use std::collections::BinaryHeap;

#[derive(Default, Copy, Clone, Debug)]
struct Sum {
    channels: [i32; 3],
    squares: i64,
}

impl Sum {
    fn pixel(&mut self, p: &[u8]) {
        for (sum, &v) in self.channels.iter_mut().zip(p) {
            *sum += v as i32;
            self.squares += v as i64 * v as i64;
        }
    }

    fn merge(&mut self, top: Self) {
        self.squares += top.squares;
        for i in 0..3 {
            self.channels[i] += top.channels[i];
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Rect {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

impl Rect {
    fn area(self) -> f64 {
        (self.w * self.h) as f64
    }
    fn split(self, vertical: bool, k: usize) -> [Self; 2] {
        if vertical {
            [
                Self { w: k, ..self },
                Self {
                    x: self.x + k,
                    w: self.w - k,
                    ..self
                },
            ]
        } else {
            [
                Self { h: k, ..self },
                Self {
                    y: self.y + k,
                    h: self.h - k,
                    ..self
                },
            ]
        }
    }
}

pub(super) struct Integral {
    stride: usize,
    data: Vec<Sum>,
}

impl Integral {
    pub fn new(source: &Frame) -> Self {
        let stride = source.w + 1;
        let mut data = Vec::with_capacity(stride * (source.h + 1));
        data.resize(stride, Sum::default());
        for y in 0..source.h {
            let mut row = Sum::default();
            data.push(Sum::default());
            for p in source.row(y).as_chunks::<3>().0 {
                row.pixel(p);
                let mut sum = row;
                sum.merge(data[data.len() - stride]);
                data.push(sum);
            }
        }
        Self { stride, data }
    }
    #[inline]
    fn sums(&self, offset: usize, r: Rect) -> [i32; 3] {
        let a = offset + r.y * self.stride + r.x;
        let b = a + r.h * self.stride;
        let [ul, ur, bl, br] = [a, a + r.w, b, b + r.w].map(|i| self.data[i].channels);
        std::array::from_fn(|i| br[i] - bl[i] - ur[i] + ul[i])
    }
    fn variance(&self, offset: usize, r: Rect) -> f64 {
        let b = offset + r.h * self.stride;
        let sq =
            self.data[b + r.w].squares - self.data[b].squares - self.data[offset + r.w].squares
                + self.data[offset].squares;
        let sum = self.sums(offset, r);
        let centered = sum.into_iter().map(|x| (x as f64).powi(2)).sum::<f64>() / r.area();
        (sq as f64 - centered).max(0.)
    }
}

#[derive(Clone, Debug)]
struct Split {
    first: Rect,
    second: Rect,
    feature: [f64; 3],
    weights: [f64; 2],
    energy: f64,
}

impl PartialEq for Split {
    fn eq(&self, other: &Self) -> bool {
        self.energy == other.energy
    }
}
impl Eq for Split {}
impl PartialOrd for Split {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Split {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.energy.total_cmp(&other.energy)
    }
}

impl Split {
    fn best(pattern: &Integral, region: Rect) -> Option<Self> {
        let mut best = None;
        let mut gain = 0.;
        let total = pattern.sums(0, region);
        let area = region.area();
        for vertical in [true, false] {
            let size = if vertical { region.w } else { region.h };
            for k in 1..size {
                let [a, b] = region.split(vertical, k);
                let na = a.area();
                let nb = b.area();
                let sum = pattern.sums(0, a);
                let diff: [f64; 3] =
                    std::array::from_fn(|i| sum[i] as f64 / na - (total[i] - sum[i]) as f64 / nb);
                let energy = diff.iter().map(|x| x * x).sum::<f64>() * na * nb / area;
                if energy > gain {
                    let scale = (na * nb / area).sqrt();
                    best = Some(Self {
                        first: a,
                        second: b,
                        energy,
                        feature: diff.map(|v| v * scale),
                        weights: [scale / na, scale / nb],
                    });
                    gain = energy;
                }
            }
        }
        best
    }
    #[inline]
    fn project(&self, source: &Integral, offset: usize) -> (f64, f64) {
        let left = source.sums(offset, self.first);
        let right = source.sums(offset, self.second);
        let [a, b] = self.weights;
        let mut dot = 0.;
        let mut energy = 0.;
        for c in 0..3 {
            let v = left[c] as f64 * a - right[c] as f64 * b;
            dot += v * self.feature[c];
            energy += v * v;
        }
        (dot, energy)
    }
}

pub(super) struct Filter {
    bounds: Rect,
    splits: Vec<Split>,
    variance: f64,
    minimum: f64,
}

impl Filter {
    pub fn new(template: &Frame, threshold: f64) -> Self {
        let bounds = Rect {
            x: 0,
            y: 0,
            w: template.w,
            h: template.h,
        };
        let pixels = Integral::new(template);
        let variance = pixels.variance(0, bounds);
        let mut queue = BinaryHeap::new();
        queue.extend(Split::best(&pixels, bounds));
        let mut energy = 0.;
        let mut splits = Vec::new();
        let threshold = threshold - 0.001;
        while let Some(next) = queue.pop() {
            energy += next.energy;
            let (a, b) = (next.first, next.second);
            splits.push(next);
            if splits.len() == 128 || energy >= variance * 0.9 {
                break;
            }
            queue.extend(Split::best(&pixels, a));
            queue.extend(Split::best(&pixels, b));
        }
        Self {
            bounds,
            splits,
            variance,
            minimum: threshold * variance.sqrt(),
        }
    }
    pub fn moments(&self, pixels: &Integral, x: usize, y: usize) -> Option<([i32; 3], f64)> {
        let offset = y * pixels.stride + x;
        let mut image_energy = pixels.variance(offset, self.bounds);
        let norm = image_energy.sqrt();
        if norm < 1e-6 {
            return None;
        }
        let mut needed = norm * self.minimum;
        let mut template_energy = self.variance;
        for split in &self.splits {
            let (dot, energy) = split.project(pixels, offset);
            needed -= dot;
            image_energy -= energy;
            template_energy -= split.energy;
            if needed > 0. && needed * needed > image_energy.max(0.) * template_energy.max(0.) {
                return None;
            }
        }
        Some((pixels.sums(offset, self.bounds), norm))
    }
}
