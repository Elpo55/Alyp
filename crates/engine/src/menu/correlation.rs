use super::projection::{Filter, Integral};
use crate::frame::Frame;
use wide::{i16x8, i32x4};

#[derive(Default, Clone, Copy)]
struct Stats {
    sum: [i64; 3],
    squares: i64,
}

impl Stats {
    fn pixel(&mut self, p: &[i16]) {
        for (sum, &v) in self.sum.iter_mut().zip(p) {
            *sum += v as i64;
            self.squares += v as i64 * v as i64;
        }
    }
    fn add(&mut self, rhs: Self) {
        self.squares += rhs.squares;
        for i in 0..3 {
            self.sum[i] += rhs.sum[i];
        }
    }
    fn sub(&mut self, rhs: Self) {
        self.squares -= rhs.squares;
        for i in 0..3 {
            self.sum[i] -= rhs.sum[i];
        }
    }
    fn variance(self, n: f64) -> f64 {
        (self.squares as f64 - self.means(self) / n).max(0.)
    }
    fn means(self, other: Self) -> f64 {
        self.sum
            .into_iter()
            .zip(other.sum)
            .map(|(x, y)| x as f64 * y as f64)
            .sum()
    }
    fn measure(data: &[i16]) -> Self {
        let mut result = Self::default();
        for p in data.as_chunks::<3>().0 {
            result.pixel(p);
        }
        result
    }
}

struct Pattern {
    w: usize,
    h: usize,
    data: Vec<i16>,
    stats: Stats,
    norm: f64,
}

impl Pattern {
    fn new(w: usize, h: usize, data: Vec<i16>) -> Self {
        let stats = Stats::measure(&data);
        let norm = stats.variance((w * h) as f64).sqrt();
        Self {
            w,
            h,
            data,
            stats,
            norm,
        }
    }
    fn score(&self, dot: f64, stats: Stats) -> f64 {
        let n = (self.w * self.h) as f64;
        let energy = stats.variance(n);
        if energy <= 1e-6 {
            return 0.;
        }
        let centered = dot - self.stats.means(stats) / n;
        centered / (self.norm * energy.sqrt())
    }
    fn exact(&self, frame: &Frame, x: usize, y: usize) -> f64 {
        let mut stats = Stats::default();
        let mut dot = 0i64;
        for (j, pixels) in self.data.chunks_exact(self.w * 3).enumerate() {
            let row = &frame.row(y + j)[x * 3..(x + self.w) * 3];
            let mut sum = [0_u32; 3];
            let (mut sq, mut cross) = (0u32, 0u32);
            for (p, t) in row.as_chunks::<3>().0.iter().zip(pixels.as_chunks::<3>().0) {
                for c in 0..3 {
                    let v = p[c] as u32;
                    sum[c] += v;
                    sq += v * v;
                    cross += v * t[c] as u32;
                }
            }
            dot += cross as i64;
            stats.add(Stats {
                sum: sum.map(i64::from),
                squares: sq as i64,
            });
        }
        self.score(dot as f64, stats)
    }
}

struct Bound {
    pattern: Pattern,
    step: usize,
    min: f64,
}

struct Sums {
    stride: usize,
    pixels: Vec<[i32; 3]>,
}

impl Sums {
    fn new(template: &Pattern) -> Self {
        let stride = template.w + 1;
        let mut pixels = vec![[0; 3]; stride * (template.h + 1)];
        for (y, row) in template.data.chunks_exact(template.w * 3).enumerate() {
            let mut sums = [0; 3];
            for (x, p) in row.as_chunks::<3>().0.iter().enumerate() {
                let i = (y + 1) * stride + x + 1;
                for c in 0..3 {
                    sums[c] += p[c] as i32;
                    pixels[i][c] = sums[c] + pixels[i - stride][c];
                }
            }
        }
        Self { stride, pixels }
    }

    fn tile(&self, x: usize, y: usize, s: usize) -> [i16; 3] {
        let a = y * self.stride + x;
        let b = a + s * self.stride;
        std::array::from_fn(|c| {
            (self.pixels[b + s][c] - self.pixels[b][c] - self.pixels[a + s][c] + self.pixels[a][c])
                as i16
        })
    }
}

impl Bound {
    fn new(template: &Pattern, threshold: f64) -> Option<Self> {
        let min = template.w.min(template.h);
        if min < 16 || template.norm == 0. {
            return None;
        }
        let sums = Sums::new(template);
        let tolerance = template.norm * (1. - (threshold - 0.01).powi(2)).sqrt();
        let mut step = (min / if threshold >= 0.9 { 10 } else { 16 }).clamp(2, 11);
        while step >= 2 {
            if let Some(bound) = Self::at_step(template, &sums, step, tolerance)
                && bound.min >= if step <= 3 { 0.225 } else { 0.30 }
            {
                return Some(bound);
            }
            step -= (step / 4).max(1);
        }
        None
    }

    fn at_step(template: &Pattern, sums: &Sums, s: usize, tolerance: f64) -> Option<Self> {
        let (w, h) = ((template.w + 1) / s - 1, (template.h + 1) / s - 1);
        let n = (w * h) as f64;
        let error = s as f64 * tolerance;
        let mut shifted = Vec::with_capacity(s * s);
        let mut mean = vec![0.; 3 * w * h];
        for dy in 0..s {
            for dx in 0..s {
                let mut data = Vec::with_capacity(3 * w * h);
                for y in 0..h {
                    for x in 0..w {
                        data.extend(sums.tile(x * s + dx, y * s + dy, s));
                    }
                }
                let pattern = Pattern::new(w, h, data);
                if pattern.norm <= error {
                    return None;
                }
                for (i, &v) in pattern.data.iter().enumerate() {
                    mean[i] += v as f64 - pattern.stats.sum[i % 3] as f64 / n;
                }
                shifted.push(pattern);
            }
        }
        let max = mean.iter().map(|x| x.abs()).fold(0., f64::max);
        if max == 0. {
            return None;
        }
        let pattern = Pattern::new(
            w,
            h,
            mean.into_iter()
                .map(|v| (v * 127. / max).round() as i16)
                .collect(),
        );
        if pattern.norm == 0. {
            return None;
        }
        let mut min = 1_f64;
        for other in shifted {
            let dot = other
                .data
                .iter()
                .zip(&pattern.data)
                .map(|(&x, &y)| x as i64 * y as i64)
                .sum::<i64>();
            let cos = pattern.score(dot as f64, other.stats).clamp(-1., 1.);
            let sin = error / other.norm;
            let lower = cos * (1. - sin * sin).sqrt() - sin * (1. - cos * cos).sqrt();
            min = min.min(lower);
        }
        Some(Self {
            pattern,
            step: s,
            min: min - 0.02,
        })
    }

    fn scan(&self, source: &Frame, mut visit: impl FnMut(usize, usize) -> bool) {
        let s = self.step;
        let (w, h) = (source.w / s, source.h / s);
        let p = &self.pattern;
        if w < p.w || h < p.h {
            return;
        }
        let mut reduced = vec![0i16; w * h * 3];
        let mut columns = vec![Stats::default(); w];
        for y in 0..h {
            let row = &mut reduced[y * w * 3..(y + 1) * w * 3];
            for j in 0..s {
                for (dst, block) in row
                    .as_chunks_mut::<3>()
                    .0
                    .iter_mut()
                    .zip(source.row(y * s + j).chunks_exact(s * 3))
                {
                    for v in block.as_chunks::<3>().0 {
                        for c in 0..3 {
                            dst[c] += v[c] as i16;
                        }
                    }
                }
            }
            for (col, pixel) in columns.iter_mut().zip(row.as_chunks::<3>().0) {
                col.pixel(pixel);
            }
            if y + 1 < p.h {
                continue;
            }
            let top = y + 1 - p.h;
            let mut stats = Stats::default();
            for c in &columns[..p.w - 1] {
                stats.add(*c);
            }
            for x in 0..=w - p.w {
                stats.add(columns[x + p.w - 1]);
                if stats.variance((p.w * p.h) as f64) > 1e-6 {
                    let mut dot = 0i64;
                    for (line, patch) in p
                        .data
                        .chunks_exact(p.w * 3)
                        .zip(reduced[top * w * 3..].chunks_exact(w * 3))
                    {
                        dot += product(line, &patch[3 * x..3 * (x + p.w)]);
                    }
                    if p.score(dot as f64, stats) >= self.min && visit(x * s, top * s) {
                        return;
                    }
                }
                stats.sub(columns[x]);
            }
            for (col, pixel) in columns
                .iter_mut()
                .zip(reduced[top * w * 3..].as_chunks::<3>().0)
            {
                let mut sample = Stats::default();
                sample.pixel(pixel);
                col.sub(sample);
            }
        }
    }
}

fn product(a: &[i16], b: &[i16]) -> i64 {
    let mut sum = i32x4::ZERO;
    let (x, xt) = a.as_chunks::<8>();
    let (y, yt) = b.as_chunks::<8>();
    for (p, q) in x.iter().zip(y) {
        sum += i16x8::from(*p).dot(i16x8::from(*q));
    }
    let lanes: [i32; 4] = sum.into();
    let tail = xt
        .iter()
        .zip(yt)
        .map(|(&a, &b)| a as i64 * b as i64)
        .sum::<i64>();
    lanes.into_iter().map(i64::from).sum::<i64>() + tail
}

pub(super) struct Template {
    pattern: Pattern,
    bound: Option<Bound>,
    filter: Filter,
    threshold: f64,
}

impl Template {
    pub fn new(image: Frame, threshold: f64) -> Self {
        let pattern = Pattern::new(
            image.w,
            image.h,
            image.copy_pixels().into_iter().map(i16::from).collect(),
        );
        let bound = Bound::new(&pattern, threshold);
        let filter = Filter::new(&image, threshold);
        Self {
            pattern,
            bound,
            filter,
            threshold,
        }
    }

    pub fn find(&self, image: &Frame, best: bool) -> Option<[usize; 2]> {
        let p = &self.pattern;
        if p.w > image.w || p.h > image.h || p.norm == 0. {
            return None;
        }
        let step = self.bound.as_ref().map_or(1, |b| b.step);
        let mut score = self.threshold;
        let mut point = None;
        let right = image.w - p.w;
        let bottom = image.h - p.h;
        let mut checked = 0;
        let mut integral = None;
        let mut expanded: Option<Vec<i16>> = None;
        let limit = (image.w * image.h / (p.w * p.h)).max(4);
        let mut inspect = |cx: usize, cy: usize| {
            for y in cy.saturating_sub(step - 1)..=cy.min(bottom) {
                for x in cx.saturating_sub(step - 1)..=cx.min(right) {
                    checked += 1;
                    let value = if checked > limit {
                        let Some((sum, norm)) = self.filter.moments(
                            integral.get_or_insert_with(|| Integral::new(image)),
                            x,
                            y,
                        ) else {
                            continue;
                        };
                        let source = expanded.get_or_insert_with(|| {
                            image.copy_pixels().into_iter().map(i16::from).collect()
                        });
                        let data = &source[y * image.w * 3..];
                        let mut dot = 0i64;
                        for (a, b) in p
                            .data
                            .chunks_exact(p.w * 3)
                            .zip(data.chunks_exact(image.w * 3))
                        {
                            dot += product(a, &b[3 * x..3 * (x + p.w)]);
                        }
                        let means = p
                            .stats
                            .sum
                            .into_iter()
                            .zip(sum)
                            .map(|(a, b)| a as f64 * b as f64)
                            .sum::<f64>();
                        (dot as f64 - means / (p.w * p.h) as f64) / (norm * p.norm)
                    } else {
                        p.exact(image, x, y)
                    };
                    if value > score {
                        score = value;
                        point = Some([x + p.w / 2, y + p.h / 2]);
                        if !best {
                            return true;
                        }
                    }
                }
            }
            false
        };
        if let Some(bound) = &self.bound {
            bound.scan(image, inspect);
        } else {
            'search: for y in 0..=bottom {
                for x in 0..=right {
                    if inspect(x, y) {
                        break 'search;
                    }
                }
            }
        }
        point
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    #[test]
    fn projections_agree_with_full_correlation_near_the_threshold() -> Result<()> {
        let mut seed = 413u32;
        let mut random = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 24) as u8
        };
        let mut guarded = false;
        let mut exact = false;
        for (w, h) in [(12, 14), (44, 37), (63, 54)] {
            let frame = Frame::bgr(
                w,
                h,
                (0..w * h)
                    .flat_map(|i| {
                        let v = ((i / w / 9 + i % w / 8) % 2) as u8 * 185;
                        [v + random() / 4, 255 - v - random() / 4, v + random() / 4]
                    })
                    .collect(),
            )?;
            for threshold in [0.75, 0.9] {
                let t = Template::new(frame.clone(), threshold);
                guarded |= t.bound.is_some();
                exact |= t.bound.is_none();
                for index in 0..15 {
                    let mix = (index + 1) as u16;
                    let width = w + 8;
                    let height = h + 7;
                    let x = index * 5 % 9;
                    let y = index * 3 % 8;
                    let mut pixels = (0..width * height * 3)
                        .map(|_| random())
                        .collect::<Vec<_>>();
                    for j in 0..h {
                        let start = ((j + y) * width + x) * 3;
                        for (dst, &src) in pixels[start..].iter_mut().zip(frame.row(j)) {
                            *dst =
                                ((u16::from(src) * (25 - mix) + u16::from(*dst) * mix) / 25) as u8;
                        }
                    }
                    let patch = Frame::bgr(width, height, pixels)?;
                    let (mut value, mut expected) = (threshold, None);
                    for row in 0..=height - h {
                        for col in 0..=width - w {
                            let score = t.pattern.exact(&patch, col, row);
                            if score > value {
                                value = score;
                                expected = Some([col + w / 2, row + h / 2]);
                            }
                        }
                    }
                    assert_eq!(t.find(&patch, true), expected, "{w} {threshold} {index}");
                    assert_eq!(t.find(&patch, false).is_some(), expected.is_some());
                }
            }
        }
        assert!(guarded && exact);
        Ok(())
    }
}
