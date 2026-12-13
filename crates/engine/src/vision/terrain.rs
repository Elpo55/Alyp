use crate::frame::Rect;
use anyhow::{Result, ensure};
use std::sync::Arc;

pub(crate) const GAS: u8 = 14;
const CLASSES: usize = GAS as usize + 1;
const LEGACY_CLASSES: usize = 14;
const W: usize = 104;
const H: usize = 60;
const SCALE: usize = 8;
const WIDTH: usize = W * SCALE;
const HEIGHT: usize = H * SCALE;
const UNKNOWN: u8 = 255;
const MIN: f32 = 0.55;
const MARGIN: f32 = 0.0001;
pub(super) fn valid_logits(shape: &[i64]) -> bool {
    [CLASSES, LEGACY_CLASSES]
        .into_iter()
        .any(|n| shape == [1, n as i64, H as i64, W as i64])
}

#[derive(Debug, Clone)]
pub struct Terrain {
    pub w: usize,
    pub h: usize,
    pub data: Arc<Vec<u8>>,
}

impl Terrain {
    pub fn from_mask(mask: &[u8], rect: Rect, (width, height): (usize, usize)) -> Result<Self> {
        ensure!(
            mask.len() == width * height && rect.x + rect.w <= width && rect.y + rect.h <= height,
            "Invalid terrain dimensions"
        );
        let mut data = Vec::with_capacity(rect.w * rect.h);
        if rect.w == width {
            data.extend_from_slice(&mask[rect.y * width..(rect.y + rect.h) * width]);
        } else {
            for y in rect.y..rect.y + rect.h {
                let start = y * width + rect.x;
                data.extend_from_slice(&mask[start..start + rect.w]);
            }
        }
        Ok(Self {
            w: rect.w,
            h: rect.h,
            data: Arc::new(data),
        })
    }
    pub fn at(&self, x: usize, y: usize) -> u8 {
        self.data[y * self.w + x]
    }
    pub fn row(&self, y: usize) -> &[u8] {
        &self.data[y * self.w..(y + 1) * self.w]
    }
}

#[inline]
fn classify<const N: usize>(scores: &[f32; N], min: f32) -> u8 {
    let others = (N - 1) as f32;
    let mut best = 0;
    let mut peak = scores[0];
    let mut runner = f32::NEG_INFINITY;
    for (i, &v) in scores.iter().enumerate().skip(1) {
        if v > peak {
            runner = peak;
            peak = v;
            best = i;
        } else if v > runner {
            runner = v;
        }
    }
    let clear_lead = (others * (MIN + 2. * MARGIN) / (1. - MIN - 2. * MARGIN)).ln();
    let close_lead = ((MIN - MARGIN) / (1. - MIN + MARGIN)).ln();
    if peak - runner >= clear_lead {
        return best as u8;
    }
    if peak - runner <= close_lead {
        return UNKNOWN;
    }
    let mut sum = 0.;
    for &v in scores {
        if v >= peak - 10. {
            sum += (v - peak).exp();
        }
    }
    if 1. / (sum + others * (-10_f32).exp()) > min + MARGIN {
        return best as u8;
    }
    if 1. / sum < min - MARGIN {
        return UNKNOWN;
    }
    let sum: f32 = scores.iter().map(|&v| (v - peak).exp()).sum();
    if 1. / sum >= min { best as u8 } else { UNKNOWN }
}

#[derive(Clone, Copy)]
struct Vertex<const N: usize> {
    values: [f32; N],
    label: u8,
}

struct Span {
    lo: usize,
    hi: usize,
    start: usize,
    end: usize,
}

impl Span {
    fn new(i: usize, length: usize) -> Self {
        Self {
            lo: i.saturating_sub(1),
            hi: i.min(length - 1),
            start: (i * SCALE).saturating_sub(SCALE / 2),
            end: (i * SCALE + SCALE / 2).min(length * SCALE),
        }
    }
    fn weight(&self, x: usize) -> f32 {
        if self.lo == self.hi {
            0.5
        } else {
            ((x - self.start) as f32 + 0.5) / SCALE as f32
        }
    }
}

pub fn project(logits: &[f32], output: &mut Vec<u8>) -> Result<()> {
    if logits.len() == CLASSES * W * H {
        project_mask::<CLASSES>(logits, output);
    } else {
        ensure!(
            logits.len() == LEGACY_CLASSES * W * H,
            "Unexpected terrain logits"
        );
        project_mask::<LEGACY_CLASSES>(logits, output);
    }
    Ok(())
}

fn project_mask<const N: usize>(logits: &[f32], output: &mut Vec<u8>) {
    output.resize(WIDTH * HEIGHT, UNKNOWN);
    let empty = Vertex {
        values: [0.; N],
        label: UNKNOWN,
    };
    let mut vertices = [[empty; W]; 2];
    for row in 0..=H {
        if row < H {
            for (i, v) in vertices[row % 2].iter_mut().enumerate() {
                v.values = std::array::from_fn(|k| logits[k * W * H + row * W + i]);
                v.label = classify(&v.values, MIN + MARGIN);
            }
        }
        let rows = Span::new(row, H);
        let top = &vertices[rows.lo % 2];
        let bottom = &vertices[rows.hi % 2];
        for col in 0..=W {
            let cols = Span::new(col, W);
            let (a, b, c, d) = (
                &top[cols.lo],
                &top[cols.hi],
                &bottom[cols.lo],
                &bottom[cols.hi],
            );
            let solid = a.label != UNKNOWN && [b, c, d].iter().all(|v| v.label == a.label);
            for y in rows.start..rows.end {
                let line = &mut output[y * WIDTH + cols.start..y * WIDTH + cols.end];
                if solid {
                    line.fill(a.label);
                    continue;
                }
                let v = rows.weight(y);
                let scores = |x: usize| -> [f32; N] {
                    let u = cols.weight(x);
                    let (wa, wb, wc, wd) = ((1. - u) * (1. - v), u * (1. - v), (1. - u) * v, u * v);
                    std::array::from_fn(|k| {
                        (a.values[k] * wa + b.values[k] * wb)
                            + (c.values[k] * wc + d.values[k] * wd)
                    })
                };
                let left = scores(cols.start);
                let right = scores(cols.end - 1);
                let first = classify(&left, MIN + MARGIN);
                let last = classify(&right, MIN + MARGIN);
                if first != UNKNOWN && first == last {
                    line.fill(first);
                    continue;
                }
                let end = line.len() - 1;
                line[0] = if first == UNKNOWN {
                    classify(&left, MIN)
                } else {
                    first
                };
                line[end] = if last == UNKNOWN {
                    classify(&right, MIN)
                } else {
                    last
                };
                for (i, pixel) in line[1..end].iter_mut().enumerate() {
                    *pixel = classify(&scores(cols.start + 1 + i), MIN);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_v16_has_a_gas_channel() -> Result<()> {
        let mut logits = vec![0.; W * H * LEGACY_CLASSES];
        logits[(LEGACY_CLASSES - 1) * W * H..].fill(5.);
        let mut mask = Vec::new();
        project(&logits, &mut mask)?;
        assert!(mask.iter().all(|&pixel| pixel == 13));
        logits.resize(CLASSES * W * H, 11.);
        project(&logits, &mut mask)?;
        assert!(mask.iter().all(|&pixel| pixel == GAS));
        assert!(project(&logits[1..], &mut mask).is_err());
        Ok(())
    }

    #[test]
    fn unanimous_and_uncertain_regions_stay_distinct() -> Result<()> {
        let mut logits = vec![0.; W * H * CLASSES];
        for y in 0..H {
            logits[y * W..y * W + W / 2].fill(5.);
        }
        let mut mask = Vec::new();
        project(&logits, &mut mask)?;
        for y in 0..HEIGHT {
            assert_eq!(mask[y * WIDTH + 20], 0);
            assert_eq!(mask[y * WIDTH + WIDTH - 20], UNKNOWN);
        }
        Ok(())
    }
}
