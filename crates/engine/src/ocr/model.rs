use super::{
    boxes::{self, Quad},
    crop,
    words::{Word, normalize},
};
use crate::{
    frame::Frame,
    runtime::{Provider, Runtime},
    settings::Region,
};
use anyhow::{Context, Result, ensure};
use ort::{session::Session, value::TensorRef};
use std::collections::VecDeque;

type Readout = (String, f64);
type Signature = (usize, usize, usize, u128);
const MAX_CACHED_WORDS: usize = 96;

pub(super) struct Engine {
    detector: Session,
    recognizer: Session,
    characters: Vec<String>,
    recent: VecDeque<(Signature, Readout)>,
    buffer: Vec<f32>,
}

fn scaled(n: usize, ratio: f64) -> usize {
    let side = (n as f64 * ratio).floor();
    ((side / 32.).round_ties_even() as usize * 32).clamp(32, 6144)
}

fn prepare(image: &Frame) -> (Frame, usize) {
    let high = image.w.max(image.h);
    let low = image.w.min(image.h);
    let frame = if high > 2000 || low < 30 {
        let scale = if high > 2000 {
            2000. / high as f64
        } else {
            30. / low as f64
        };
        image.resize(scaled(image.w, scale), scaled(image.h, scale))
    } else {
        image.clone()
    };
    let padding = if frame.h <= 30 || frame.w > 8 * frame.h {
        (2 * (frame.w / 8).max(30)).abs_diff(frame.h) / 2
    } else {
        0
    };
    (frame.padded(0, padding), padding)
}

fn tensor(image: &Frame, data: &mut [f32], stride: usize, detect: bool) {
    let area = image.h * stride;
    let (b, g) = data.split_at_mut(area);
    let (g, r) = g.split_at_mut(area);
    const DET: [f32; 256] = {
        let mut a = [0.; 256];
        let mut i = 0;
        while i < 256 {
            a[i] = (i as f32 * (1. / 255.) - 0.5) * 2.;
            i += 1;
        }
        a
    };
    const REC: [f32; 256] = {
        let mut a = [0.; 256];
        let mut i = 0;
        while i < 256 {
            a[i] = (i as f32 / 255. - 0.5) * 2.;
            i += 1;
        }
        a
    };
    let table = if detect { &DET } else { &REC };
    for y in 0..image.h {
        let begin = y * stride;
        let end = begin + image.w;
        let pixels = image.row(y).as_chunks::<3>().0;
        for (((b, g), r), p) in b[begin..end]
            .iter_mut()
            .zip(&mut g[begin..end])
            .zip(&mut r[begin..end])
            .zip(pixels)
        {
            *b = table[p[0] as usize];
            *g = table[p[1] as usize];
            *r = table[p[2] as usize];
        }
    }
}

fn decode(output: &[f32], characters: &[String]) -> Readout {
    let mut text = String::new();
    let mut total = 0.;
    let mut count = 0;
    let mut previous = 0;
    for row in output.chunks_exact(characters.len()) {
        let (groups, tail) = row.as_chunks::<8>();
        let peaks = groups.iter().fold(wide::f32x8::splat(row[0]), |m, &a| {
            m.fast_max(wide::f32x8::from(a))
        });
        let score = peaks
            .to_array()
            .into_iter()
            .chain(tail.iter().copied())
            .fold(row[0], f32::max);
        let best = row.iter().position(|&s| s == score).unwrap_or(0);
        if best != 0 && best != previous {
            total += score as f64;
            count += 1;
            text.push_str(&characters[best]);
        }
        previous = best;
    }
    (normalize(&text), total / count.max(1) as f64)
}

impl Engine {
    pub fn new(
        runtime: &Runtime,
        provider: Provider,
        threads: usize,
        parallel: bool,
    ) -> Result<Self> {
        let open = |name: &str| {
            runtime.session(&runtime.models.join(name), provider, threads, true, false)
        };
        let (detector, recognizer) = crate::runtime::load_pair(
            provider,
            parallel
                && provider == Provider::Cpu
                && threads > 1
                && crate::runtime::cpu_count() >= 4,
            || open("ch_PP-OCRv4_det_infer.onnx"),
            || open("ch_PP-OCRv4_rec_infer.onnx"),
        )?;
        let meta = recognizer
            .metadata()?
            .custom("character")
            .context("Missing OCR alphabet")?;
        let mut characters = vec![String::new()];
        characters.extend(meta.lines().map(String::from));
        characters.push(" ".into());
        Ok(Self {
            detector,
            recognizer,
            characters,
            recent: VecDeque::new(),
            buffer: Vec::new(),
        })
    }

    pub(super) fn regions(&mut self, frame: &Frame) -> Result<Vec<Quad>> {
        let scale = (736. / frame.w.min(frame.h) as f64).max(1.);
        let w = scaled(frame.w, scale);
        let h = scaled(frame.h, scale);
        ensure!(w * h <= 5_000_000, "OCR frame is too large");
        let input = frame.resize(w, h);
        self.buffer.resize(3 * w * h, 0.);
        tensor(&input, &mut self.buffer, w, true);
        let view = TensorRef::from_array_view(([1usize, 3, h, w], self.buffer.as_slice()))?;
        let output = self.detector.run(ort::inputs![view])?;
        let (_, pred) = output[0].try_extract_tensor::<f32>()?;
        boxes::detect(pred, w, h, frame.w, frame.h)
    }

    fn recognize_batch(&mut self, images: &[Frame]) -> Result<Vec<Readout>> {
        let max_ratio = images.iter().map(Frame::ratio).fold(320. / 48., f64::max);
        let width = (max_ratio * 48.) as usize;
        ensure!((1..=8192).contains(&width), "Invalid OCR text width");
        let mut result = vec![Readout::default(); images.len()];
        let mut needed = Vec::with_capacity(images.len());
        for (i, im) in images.iter().enumerate() {
            let signature = (width, im.w, im.h, im.digest());
            if let Some(position) = self.recent.iter().position(|(id, _)| *id == signature) {
                let hit = self.recent.remove(position).unwrap();
                result[i] = hit.1.clone();
                self.recent.push_front(hit);
            } else {
                needed.push((i, signature));
            }
        }
        if needed.is_empty() {
            return Ok(result);
        }
        let stride = 3 * 48 * width;
        let size = needed.len() * stride;
        if self.buffer.len() < size {
            self.buffer.resize(size, 0.);
        }
        for (&(i, _), slot) in needed.iter().zip(self.buffer.chunks_exact_mut(stride)) {
            let im = &images[i];
            let w = ((im.ratio() * 48.).ceil() as usize).clamp(1, width);
            if w < width {
                slot.fill(0.);
            }
            tensor(&im.resize(w, 48), slot, width, false);
        }
        let input =
            TensorRef::from_array_view(([needed.len(), 3, 48, width], &self.buffer[..size]))?;
        let output = self.recognizer.run(ort::inputs![input])?;
        let (shape, data) = output[0].try_extract_tensor::<f32>()?;
        ensure!(
            shape.len() == 3
                && shape[0] as usize == needed.len()
                && shape[1] > 0
                && shape[2] as usize == self.characters.len(),
            "Invalid text recognition output"
        );
        let rows = data.chunks_exact(data.len() / needed.len());
        for ((i, signature), row) in needed.into_iter().zip(rows) {
            let readout = decode(row, &self.characters);
            if self.recent.len() >= MAX_CACHED_WORDS {
                self.recent.pop_back();
            }
            self.recent.push_front((signature, readout.clone()));
            result[i] = readout;
        }
        Ok(result)
    }

    pub fn words(
        &mut self,
        image: &Frame,
        [left, top, width, height]: Region,
    ) -> Result<Vec<Word>> {
        let (frame, padding) = prepare(image);
        let boxes = self.regions(&frame)?;
        let mut order: Vec<_> = boxes
            .iter()
            .enumerate()
            .map(|(i, q)| {
                let w = boxes::length(q[0], q[1])
                    .max(boxes::length(q[2], q[3]))
                    .floor();
                let h = boxes::length(q[0], q[3])
                    .max(boxes::length(q[1], q[2]))
                    .floor();
                (i, if h / w >= 1.5 { h / w } else { w / h })
            })
            .collect();
        order.sort_by(|a, b| a.1.total_cmp(&b.1));
        let mut words = vec![None; boxes.len()];
        for batch in order.chunks(6) {
            let crops = batch
                .iter()
                .map(|&(i, _)| crop::crop(&frame, boxes[i]))
                .collect::<Result<Vec<_>>>()?;
            for (&(i, _), (text, score)) in batch.iter().zip(self.recognize_batch(&crops)?) {
                if score < 0.55 {
                    continue;
                }
                let mut bounds = [
                    f64::INFINITY,
                    f64::INFINITY,
                    f64::NEG_INFINITY,
                    f64::NEG_INFINITY,
                ];
                let mut point = [0., 0.];
                for [x, y] in boxes[i] {
                    let x = left + width * x / frame.w as f64;
                    let y = top
                        + height
                            * ((y - padding as f64) / (frame.h - 2 * padding) as f64).clamp(0., 1.);
                    point[0] += x * 0.25;
                    point[1] += y * 0.25;
                    bounds = [
                        bounds[0].min(x),
                        bounds[1].min(y),
                        bounds[2].max(x),
                        bounds[3].max(y),
                    ];
                }
                words[i] = Some(Word {
                    text,
                    point,
                    bounds,
                });
            }
        }
        Ok(words.into_iter().flatten().collect())
    }

    pub fn suspend(&mut self) {
        self.buffer = Vec::new();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support;

    #[test]
    fn padded_tensors_preserve_every_pixel_intensity_and_channel() -> Result<()> {
        let frame = Frame::rows(256, 2, 771, (0..1542).map(|i| i as u8).collect())?;
        let stride = 258;
        for detect in [true, false] {
            let mut input = vec![0.; 3 * frame.h * stride];
            tensor(&frame, &mut input, stride, detect);
            for (c, plane) in input.chunks_exact(frame.h * stride).enumerate() {
                for (y, row) in plane.chunks_exact(stride).enumerate() {
                    for (x, &value) in row.iter().take(frame.w).enumerate() {
                        let p = frame.row(y)[3 * x + c] as f32;
                        let normalized = if detect { p * (1. / 255.) } else { p / 255. };
                        assert_eq!(value, (normalized - 0.5) * 2.);
                    }
                    assert_eq!(&row[frame.w..], &[0.; 2]);
                }
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires cargo xtask prepare"]
    fn cached_words_keep_their_order_and_invalidate_single_pixel_changes() -> Result<()> {
        let mut engine = Engine::new(&test_support::runtime()?, Provider::Cpu, 2, false)?;
        let frame = test_support::training()?;
        let mut samples = vec![
            frame.resize(76, 24),
            frame.resize(32, 24),
            frame.resize(118, 24),
        ];
        let mut expected = engine.recognize_batch(&samples)?;
        expected.reverse();
        samples.reverse();
        assert_eq!(engine.recognize_batch(&samples)?, expected);
        assert_eq!(engine.recent.len(), 3);
        let mut pixels = samples[1].copy_pixels();
        pixels[0] ^= 1;
        samples[1] = Frame::bgr(32, 24, pixels)?;
        let changed = engine.recognize_batch(&samples)?;
        assert_eq!(engine.recent.len(), 4);
        assert_eq!(changed[0], expected[0]);
        assert_eq!(changed[2], expected[2]);
        engine.suspend();
        assert_eq!(engine.recognize_batch(&samples)?, changed);
        assert!(engine.buffer.is_empty());
        Ok(())
    }
}
