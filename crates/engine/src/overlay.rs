use crate::{frame::Frame, settings::Point, strategy::player, vision::Detection};
use anyhow::Result;
use cv_core::{MatLike, MatLikeMut, MatType, Point as Pixel, Rect, Scalar, types::CV_8UC3};
use cv_imgproc::{FontFace, arrowed_line, circle, line, put_text, rectangle};

const PLAYER: Scalar = Scalar::new(170., 220., 70., 0.);
const ENEMY: Scalar = Scalar::new(80., 105., 255., 0.);
const ROUTE: Scalar = Scalar::new(0., 215., 255., 0.);
const AIM: Scalar = Scalar::new(240., 160., 255., 0.);
pub const PREVIEW: [usize; 2] = [1280, 720];

struct Canvas {
    data: Vec<u8>,
    w: usize,
    h: usize,
}
impl MatLike for Canvas {
    fn rows(&self) -> i32 {
        self.h as i32
    }
    fn cols(&self) -> i32 {
        self.w as i32
    }
    fn mat_type(&self) -> MatType {
        CV_8UC3
    }
    fn step(&self) -> usize {
        self.w * 3
    }
    fn as_bytes(&self) -> &[u8] {
        &self.data
    }
}
impl MatLikeMut for Canvas {
    fn as_bytes_mut(&mut self) -> &mut [u8] {
        &mut self.data
    }
}

pub fn render(
    frame: &Frame,
    objects: &[Detection],
    route: &[Point],
    aim: Option<Point>,
    bounds: Option<[usize; 2]>,
) -> Result<Frame> {
    let scale = bounds.map_or(1., |[w, h]| {
        (w as f64 / frame.w as f64)
            .min(h as f64 / frame.h as f64)
            .min(1.)
    });
    let [w, h] = [frame.w, frame.h].map(|n| ((n as f64 * scale).round_ties_even() as usize).max(1));
    let image = frame.resize(w, h);
    if objects.is_empty() && route.len() < 2 {
        return Ok(image);
    }
    let mut img = Canvas {
        data: if scale < 1. {
            image.take_pixels().unwrap()
        } else {
            image.copy_pixels()
        },
        w,
        h,
    };
    let pixel = |[x, y]: Point| {
        Pixel::new(
            (x * w as f64).round_ties_even() as i32,
            (y * h as f64).round_ties_even() as i32,
        )
    };
    for o in objects {
        let [l, t, r, b] = o.bounds;
        let a = pixel([l, t]);
        let z = pixel([r, b]);
        let color = if o.label.contains("enemy") {
            ENEMY
        } else {
            PLAYER
        };
        rectangle(
            &mut img,
            Rect::new(a.x, a.y, z.x - a.x + 1, z.y - a.y + 1),
            color,
            2,
        )?;
        put_text(
            &mut img,
            o.label,
            Pixel::new(a.x, 14.max(a.y - 4)),
            FontFace::Simplex,
            0.52,
            color,
            1,
            false,
        )?;
        circle(&mut img, pixel(o.point), 4, color, -1)?;
    }
    let path = |[x, y]: Point| Pixel::new((x * w as f64) as i32, (y * h as f64) as i32);
    for points in route.windows(2) {
        line(&mut img, path(points[0]), path(points[1]), ROUTE, 3)?;
    }
    if let Some([dx, dy]) = aim
        && let Some(p) = player(objects)
    {
        let first = pixel(p.point);
        let last = Pixel::new(
            (first.x as f64 + dx * h as f64 * 0.12).round_ties_even() as i32,
            (first.y as f64 + dy * h as f64 * 0.12).round_ties_even() as i32,
        );
        arrowed_line(&mut img, first, last, AIM, 2, 0.22)?;
    }
    Frame::bgr(w, h, img.data)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overlay_does_not_change_the_source_frame() -> Result<()> {
        let src = Frame::bgr(480, 240, vec![0; 480 * 240 * 3])?;
        let labels = [Detection {
            point: [0.5, 0.5],
            bounds: [0.4, 0.33, 0.6, 0.5],
            label: "player",
            score: 0.85,
        }];
        let image = render(
            &src,
            &labels,
            &[[0.01, 0.05], [0.2, 0.8]],
            Some([1., 0.]),
            Some([240, 170]),
        )?;
        assert_eq!([image.w, image.h], [240, 120]);
        assert!(src.packed().unwrap().iter().all(|&b| b == 0));
        assert!(image.row(60).iter().any(|&b| b > 0));
        Ok(())
    }
}
