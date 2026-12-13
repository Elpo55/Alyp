use crate::{
    files,
    settings::{Point, Region},
};
use anyhow::{Context, Result, ensure};
use image::{ExtendedColorType, ImageFormat, ImageReader};
use std::io::Cursor;
use std::path::Path;
use std::sync::{Arc, Weak};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

impl Rect {
    pub fn from_region(w: usize, h: usize, [left, top, right, bottom]: Region) -> Self {
        let px = |r: f64, n: usize| (r.clamp(0., 1.) * n as f64).round_ties_even() as usize;
        let x = px(left, w).min(w - 1);
        let y = px(top, h).min(h - 1);
        Self {
            x,
            y,
            w: px(right, w).saturating_sub(x).max(1),
            h: px(bottom, h).saturating_sub(y).max(1),
        }
    }
    pub fn fit(w: usize, h: usize, width: usize, height: usize) -> Self {
        let scale = (width as f64 / w as f64).min(height as f64 / h as f64);
        let w = ((w as f64 * scale).round_ties_even() as usize).clamp(1, width);
        let h = ((h as f64 * scale).round_ties_even() as usize).clamp(1, height);
        Self {
            x: (width - w) / 2,
            y: (height - h) / 2,
            w,
            h,
        }
    }
    pub fn pixels(&self, [x, y]: Point) -> [usize; 2] {
        [
            self.x + (x.clamp(0., 1.) * (self.w - 1) as f64).round_ties_even() as usize,
            self.y + (y.clamp(0., 1.) * (self.h - 1) as f64).round_ties_even() as usize,
        ]
    }
    pub fn point(&self, x: f64, y: f64) -> Point {
        [
            ((x - self.x as f64) / self.w as f64).clamp(0., 1.),
            ((y - self.y as f64) / self.h as f64).clamp(0., 1.),
        ]
    }
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub w: usize,
    pub h: usize,
    stride: usize,
    offset: usize,
    pixels: Arc<Vec<u8>>,
}

pub(crate) struct WeakFrame {
    size: [usize; 2],
    offset: usize,
    stride: usize,
    pixels: Weak<Vec<u8>>,
}

impl WeakFrame {
    pub fn matches(&self, image: &Frame) -> bool {
        if self.size != [image.w, image.h] {
            return false;
        }
        self.pixels.upgrade().is_some_and(|pixels| {
            image.equals(&Frame {
                w: image.w,
                h: image.h,
                offset: self.offset,
                stride: self.stride,
                pixels,
            })
        })
    }
}

impl Frame {
    pub(crate) fn downgrade(&self) -> WeakFrame {
        WeakFrame {
            size: [self.w, self.h],
            offset: self.offset,
            stride: self.stride,
            pixels: Arc::downgrade(&self.pixels),
        }
    }

    pub fn bgr(w: usize, h: usize, bytes: Vec<u8>) -> Result<Self> {
        Self::rows(w, h, w.saturating_mul(3), bytes)
    }

    pub(crate) fn rows(w: usize, h: usize, stride: usize, bytes: Vec<u8>) -> Result<Self> {
        ensure!(
            w > 0
                && h > 0
                && w <= 32768
                && h <= 32768
                && stride >= 3 * w
                && stride.checked_mul(h) == Some(bytes.len()),
            "Invalid frame size"
        );
        Ok(Self {
            w,
            h,
            stride,
            offset: 0,
            pixels: Arc::new(bytes),
        })
    }

    pub fn read(file: &Path) -> Result<Self> {
        Self::decode(&files::read_limited(file, 128 * 1024 * 1024)?)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(32768);
        limits.max_image_height = Some(32768);
        limits.max_alloc = Some(384 * 1024 * 1024);
        reader.limits(limits);
        let img = reader
            .decode()
            .context("Could not decode the image")?
            .into_rgb8();
        let (w, h) = img.dimensions();
        let mut data = img.into_raw();
        swap_rb(&mut data);
        Self::bgr(w as usize, h as usize, data)
    }

    pub fn crop(&self, region: Region) -> Self {
        self.view(Rect::from_region(self.w, self.h, region))
    }

    pub fn view(&self, rect: Rect) -> Self {
        let x = rect.x.min(self.w - 1);
        let y = rect.y.min(self.h - 1);
        Self {
            w: rect.w.clamp(1, self.w - x),
            h: rect.h.clamp(1, self.h - y),
            stride: self.stride,
            offset: self.offset + y * self.stride + x * 3,
            pixels: self.pixels.clone(),
        }
    }

    pub fn ratio(&self) -> f64 {
        self.w as f64 / self.h as f64
    }
    pub fn row(&self, y: usize) -> &[u8] {
        let start = self.offset + y * self.stride;
        &self.pixels[start..start + self.w * 3]
    }
    pub fn packed(&self) -> Option<&[u8]> {
        (self.stride == self.w * 3)
            .then(|| &self.pixels[self.offset..self.offset + self.stride * self.h])
    }
    pub fn copy_pixels(&self) -> Vec<u8> {
        if let Some(bytes) = self.packed() {
            return bytes.to_owned();
        }
        let mut result = Vec::with_capacity(self.w * self.h * 3);
        for y in 0..self.h {
            result.extend_from_slice(self.row(y));
        }
        result
    }
    pub(crate) fn take_pixels(self) -> Option<Vec<u8>> {
        Arc::try_unwrap(self.pixels).ok()
    }

    pub(crate) fn is_shared(&self) -> bool {
        Arc::strong_count(&self.pixels) != 1
    }

    pub fn rgb(&self) -> Vec<u8> {
        let mut result = self.copy_pixels();
        swap_rb(&mut result);
        result
    }

    pub(crate) fn into_rgb(self) -> Vec<u8> {
        if self.offset != 0
            || self.stride != self.w * 3
            || self.pixels.len() != self.stride * self.h
        {
            return self.rgb();
        }
        let mut pixels = Arc::unwrap_or_clone(self.pixels);
        swap_rb(&mut pixels);
        pixels
    }

    pub fn digest(&self) -> u128 {
        use xxhash_rust::xxh3::{Xxh3, xxh3_128};
        if let Some(data) = self.packed() {
            return xxh3_128(data);
        }
        let mut hash = Xxh3::new();
        for y in 0..self.h {
            hash.update(self.row(y));
        }
        hash.digest128()
    }

    pub fn padded(&self, x: usize, y: usize) -> Self {
        if x == 0 && y == 0 {
            return self.clone();
        }
        let (w, h) = (self.w + 2 * x, self.h + 2 * y);
        let mut data = vec![0; 3 * w * h];
        for row in 0..self.h {
            let offset = 3 * ((row + y) * w + x);
            data[offset..offset + 3 * self.w].copy_from_slice(self.row(row));
        }
        Self::bgr(w, h, data).expect("Invalid padded dimensions")
    }

    pub fn equals(&self, other: &Frame) -> bool {
        if (self.w, self.h) != (other.w, other.h) {
            return false;
        }
        if self.offset == other.offset
            && self.stride == other.stride
            && Arc::ptr_eq(&self.pixels, &other.pixels)
        {
            return true;
        }
        let middle = self.h / 2;
        if self.row(middle) != other.row(middle) {
            return false;
        }
        if let (Some(a), Some(b)) = (self.packed(), other.packed()) {
            return same_pixels(a, b);
        }
        (0..self.h).all(|y| y == middle || self.row(y) == other.row(y))
    }

    pub fn jpeg(&self, quality: u8) -> Result<Arc<[u8]>> {
        let view = turbojpeg::Image {
            pixels: &self.pixels[self.offset..],
            width: self.w,
            height: self.h,
            pitch: self.stride,
            format: turbojpeg::PixelFormat::BGR,
        };
        let encoded = turbojpeg::compress(view, quality.into(), turbojpeg::Subsamp::Sub2x2)?;
        Ok(Arc::from(&encoded[..]))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let format = ImageFormat::from_path(path)?;
        if format == ImageFormat::Jpeg {
            return files::save(path, &self.jpeg(95)?);
        }
        let mut buffer = Cursor::new(Vec::new());
        image::write_buffer_with_format(
            &mut buffer,
            &self.rgb(),
            self.w as u32,
            self.h as u32,
            ExtendedColorType::Rgb8,
            format,
        )?;
        files::save(path, &buffer.into_inner())
    }

    pub fn resize(&self, w: usize, h: usize) -> Self {
        if (self.w, self.h) == (w, h) {
            return self.clone();
        }
        let mut pixels = vec![0; w * h * 3];
        Resize::default().apply(self, &mut pixels, w, Rect { x: 0, y: 0, w, h });
        Self::bgr(w, h, pixels).expect("Invalid resize dimensions")
    }

    pub(crate) fn area_sample(&self, w: usize, h: usize) -> Vec<u8> {
        area(
            &self.pixels[self.offset..],
            self.stride,
            self.w,
            self.h,
            w,
            h,
        )
    }
}

pub(crate) fn area(
    src: &[u8],
    stride: usize,
    width: usize,
    height: usize,
    w: usize,
    h: usize,
) -> Vec<u8> {
    let mut output = Vec::with_capacity(w * h * 3);
    if width.is_multiple_of(w)
        && height.is_multiple_of(h)
        && height / h <= u16::MAX as usize / u8::MAX as usize
    {
        let bh = height / h;
        let bw = width / w;
        let area = (bh * bw) as f64;
        let mut totals = vec![0_u16; width * 3];
        for i in 0..h {
            totals.fill(0);
            for y in i * bh..(i + 1) * bh {
                let row = &src[y * stride..y * stride + width * 3];
                for (sum, byte) in totals.iter_mut().zip(row) {
                    *sum += *byte as u16;
                }
            }
            for block in totals.chunks_exact(bw * 3) {
                let mut sum = [0u32; 3];
                for &[b, g, r] in block.as_chunks::<3>().0 {
                    sum[0] += b as u32;
                    sum[1] += g as u32;
                    sum[2] += r as u32;
                }
                output.extend(sum.map(|value| (value as f64 / area).round_ties_even() as u8));
            }
        }
        return output;
    }
    let columns = (0..w)
        .map(|i| {
            let left = i * width;
            let right = left + width;
            let end = right.div_ceil(w);
            (
                3 * (left / w),
                3 * end,
                (left % w) as u32,
                (end * w - right) as u32,
            )
        })
        .collect::<Vec<_>>();
    let size = (width * height) as f64;
    let mut vertical = vec![0_u32; width * 3];
    for i in 0..h {
        let top = i * height;
        let bottom = top + height;
        let first = top / h;
        let end = bottom.div_ceil(h);
        let row = |y: usize| &src[y * stride..y * stride + width * 3];
        vertical.fill(0);
        for y in first..end {
            for (sum, &byte) in vertical.iter_mut().zip(row(y)) {
                *sum += byte as u32;
            }
        }
        let before = (top - first * h) as u32;
        let after = (end * h - bottom) as u32;
        let denominator = if before == 0 && after == 0 {
            size / h as f64
        } else {
            for ((sum, &a), &b) in vertical.iter_mut().zip(row(first)).zip(row(end - 1)) {
                *sum = *sum * h as u32 - before * a as u32 - after * b as u32;
            }
            size
        };
        for &(start, end, before, after) in &columns {
            let pixels = &vertical[start..end];
            let mut sum = [0_u64; 3];
            for &[b, g, r] in pixels.as_chunks::<3>().0 {
                sum[0] += b as u64;
                sum[1] += g as u64;
                sum[2] += r as u64;
            }
            for c in 0..3 {
                let trim = before as u64 * pixels[c] as u64
                    + after as u64 * pixels[pixels.len() - 3 + c] as u64;
                let weighted = sum[c] * w as u64 - trim;
                output.push((weighted as f64 / denominator).round_ties_even() as u8);
            }
        }
    }
    output
}

fn same_pixels(a: &[u8], b: &[u8]) -> bool {
    let (a, end_a) = a.as_chunks::<128>();
    let (b, end_b) = b.as_chunks::<128>();
    for (x, y) in a.iter().zip(b) {
        let mut diff = 0u128;
        for (u, v) in x.as_chunks::<16>().0.iter().zip(y.as_chunks::<16>().0) {
            diff |= u128::from_ne_bytes(*u) ^ u128::from_ne_bytes(*v);
        }
        if diff != 0 {
            return false;
        }
    }
    end_a == end_b
}

mod color;
use color::swap_rb;
mod resize;
pub use resize::Resize;

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    #[test]
    fn weighted_samples_cover_each_edge_and_respect_crops() -> Result<()> {
        let frame = Frame::bgr(
            4,
            2,
            vec![
                0, 0, 9, 0, 0, 1, 150, 150, 1, 255, 0, 4, 0, 30, 9, 60, 120, 1, 150, 150, 1, 255,
                0, 4,
            ],
        )?;
        let crop = frame.view(Rect {
            x: 0,
            y: 0,
            w: 3,
            h: 2,
        });
        assert_eq!(crop.area_sample(2, 1), [10, 30, 6, 110, 120, 1]);
        assert_eq!(crop.area_sample(1, 1), [60, 75, 4]);
        let pixel = frame.view(Rect {
            x: 3,
            y: 0,
            w: 1,
            h: 1,
        });
        assert_eq!(pixel.area_sample(4, 3), [255, 0, 4].repeat(12));
        Ok(())
    }

    #[test]
    fn weak_views_do_not_hold_capture_buffers() {
        let frame = Frame::bgr(5, 2, (0..30).collect()).unwrap();
        let other = frame.clone();
        let remembered = frame.downgrade();
        let identical = Frame::bgr(5, 2, frame.copy_pixels()).unwrap();
        assert!(remembered.matches(&identical));
        assert!(remembered.matches(&frame));
        drop(other);
        assert!(frame.take_pixels().is_some());
        assert!(!remembered.matches(&identical));
    }

    #[test]
    fn padded_frames_keep_their_own_stride() -> Result<()> {
        let frame = Frame::bgr(5, 3, (0..45).collect())?;
        let cut = frame.view(Rect {
            x: 2,
            y: 1,
            w: 3,
            h: 2,
        });
        assert_eq!(cut.row(0), &[21, 22, 23, 24, 25, 26, 27, 28, 29]);
        assert_eq!(cut.row(1), &[36, 37, 38, 39, 40, 41, 42, 43, 44]);
        assert!(cut.equals(&Frame::bgr(3, 2, cut.copy_pixels())?));
        Ok(())
    }
    #[test]
    fn jpeg_uses_the_cropped_rows_and_the_original_color_order() -> Result<()> {
        let original = crate::test_support::training()?;
        let view = original.view(Rect {
            x: 10,
            y: 5,
            w: 1433,
            h: 890,
        });
        let packed = Frame::bgr(view.w, view.h, view.copy_pixels())?;
        let encoded = view.jpeg(78)?;
        assert_eq!(encoded, packed.jpeg(78)?);
        #[cfg(windows)]
        assert_eq!(
            format!("{:x}", Sha256::digest(&encoded)),
            "2cd040c072c9d4de8230fc411c1e6f1fd4accbc78bf3ac885d2da9ffc119faca"
        );
        let decoded = Frame::decode(&encoded)?;
        assert_eq!((decoded.w, decoded.h), (view.w, view.h));
        let error = decoded
            .copy_pixels()
            .iter()
            .zip(packed.packed().unwrap())
            .map(|(x, y)| x.abs_diff(*y) as usize)
            .sum::<usize>();
        assert!(error < 3 * view.w * view.h * 5);
        Ok(())
    }

    #[test]
    fn equal_pixels_checks_every_block_and_its_remainder() -> Result<()> {
        let data = vec![44; 71 * 3 * 3];
        let frame = Frame::bgr(71, 3, data.clone())?;
        for i in 0..data.len() {
            let mut raw = data.clone();
            raw[i] ^= 0x80;
            assert!(!frame.equals(&Frame::bgr(71, 3, raw)?));
        }
        Ok(())
    }

    #[test]
    fn resize_matches_the_reference_inputs() -> Result<()> {
        let frame = crate::test_support::training()?;
        let mut plan = Resize::default();
        for (width, height, expected) in [
            (
                640,
                384,
                "6d92e23ad97717580ba331d5cd59d43a44c8b408a537b1d9b854172db4b85170",
            ),
            (
                832,
                480,
                "6e49be420219c10ad3cb4067c19625978e60abe2829064dfd6883039c1d05976",
            ),
        ] {
            let mut canvas = Vec::new();
            plan.letterbox(&frame, &mut canvas, width, height);
            assert_eq!(format!("{:x}", Sha256::digest(canvas)), expected);
        }
        Ok(())
    }
}
