use super::boxes::{Quad, length};
use crate::frame::{Frame, Rect};
use anyhow::{Result, ensure};
use std::sync::LazyLock;

fn cubic(n: usize) -> [f32; 4] {
    let t = n as f32 / 32.;
    let a = -0.75;
    let x = t + 1.;
    let y = 1. - t;
    let v0 = ((a * x - 5. * a) * x + 8. * a) * x - 4. * a;
    let v1 = ((a + 2.) * t - (a + 3.)) * t * t + 1.;
    let v2 = ((a + 2.) * y - (a + 3.)) * y * y + 1.;
    [v0, v1, v2, 1. - v0 - v1 - v2]
}

static WEIGHTS: LazyLock<Vec<[i32; 16]>> = LazyLock::new(|| {
    (0..1024)
        .map(|k| {
            let x = cubic(k % 32);
            let y = cubic(k / 32);
            let mut weights: [i32; 16] =
                std::array::from_fn(|i| (x[i % 4] * y[i / 4] * 32768.).round_ties_even() as i32);
            let delta = 32768 - weights.iter().sum::<i32>();
            if delta != 0 {
                let mut i = 10;
                for k in [11, 14, 15] {
                    if delta > 0 && weights[k] > weights[i] || delta < 0 && weights[k] < weights[i]
                    {
                        i = k;
                    }
                }
                weights[i] += delta;
            }
            weights
        })
        .collect()
});

fn sample(frame: &Frame, x: i32, y: i32) -> [u8; 3] {
    let weights = &WEIGHTS[((y & 31) * 32 + (x & 31)) as usize];
    let (left, top) = ((x >> 5) - 1, (y >> 5) - 1);
    let mut total = [16384; 3];
    for j in 0..4 {
        let row = frame.row((top + j as i32).clamp(0, frame.h as i32 - 1) as usize);
        for i in 0..4 {
            let col = (left + i as i32).clamp(0, frame.w as i32 - 1) as usize;
            let p = &row[col * 3..col * 3 + 3];
            let weight = weights[j * 4 + i];
            for c in 0..3 {
                total[c] += p[c] as i32 * weight;
            }
        }
    }
    total.map(|v| (v >> 15).clamp(0, 255) as u8)
}

pub(super) fn crop(frame: &Frame, q: Quad) -> Result<Frame> {
    let w = length(q[0], q[1]).max(length(q[2], q[3])) as usize;
    let h = length(q[0], q[3]).max(length(q[1], q[2])) as usize;
    ensure!(
        w > 0 && h > 0 && w * h <= 4_000_000,
        "Invalid text box size"
    );
    let rotate = h * 2 >= w * 3;
    if !rotate
        && q[0][0] == q[3][0]
        && q[1][0] == q[2][0]
        && q[0][1] == q[1][1]
        && q[2][1] == q[3][1]
    {
        return Ok(frame.view(Rect {
            x: q[0][0] as usize,
            y: q[0][1] as usize,
            w,
            h,
        }));
    }
    let corners = [
        (0., 0.),
        (w as f64, 0.),
        (w as f64, h as f64),
        (0., h as f64),
    ];
    let a = cv_imgproc::get_perspective_transform(corners, q.map(|[x, y]| (x, y)))?.0;
    let mut data = vec![0; w * h * 3];
    for j in 0..h {
        let y = j as f64;
        for i in 0..w {
            let x = i as f64;
            let denom = x * a[6] + y * a[7] + a[8];
            let scale = if denom == 0. { 0. } else { 32. / denom };
            let u = ((x * a[0] + y * a[1] + a[2]) * scale).round_ties_even() as i32;
            let v = ((x * a[3] + y * a[4] + a[5]) * scale).round_ties_even() as i32;
            let offset = if rotate {
                (w - 1 - i) * h + j
            } else {
                j * w + i
            };
            data[offset * 3..offset * 3 + 3].copy_from_slice(&sample(frame, u, v));
        }
    }
    if rotate {
        Frame::bgr(h, w, data)
    } else {
        Frame::bgr(w, h, data)
    }
}
