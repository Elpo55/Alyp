mod inference;
mod model;
#[cfg(windows)]
mod worker;
#[cfg(windows)]
pub use worker::run_worker;
mod pose;
mod terrain;

use crate::{
    frame::{Frame, Resize, WeakFrame, area},
    paths::Paths,
    runtime::{Provider, Runtime},
    settings::Settings,
};
use anyhow::Result;
use inference::{Inference, Native};
use model::{Input, Options};
pub use pose::Detection;
use std::mem;
pub(crate) use terrain::GAS;
pub use terrain::Terrain;

#[derive(Default)]
struct Prepared {
    size: (usize, usize),
    resize: Resize,
    current: Input,
    previous: Input,
}

impl Prepared {
    fn prepare(&mut self, frame: &Frame, (w, h): (usize, usize)) -> bool {
        let same_size = self.size == (w, h);
        self.size = (w, h);
        self.current.view = self.resize.letterbox(frame, &mut self.current.bytes, w, h);
        let same = same_size
            && self.current.view == self.previous.view
            && self.current.bytes == self.previous.bytes;
        mem::swap(&mut self.previous, &mut self.current);
        same
    }
    fn sample(&self, frame: &Frame) -> Vec<u8> {
        let view = self.previous.view;
        if view.w < frame.w {
            let stride = self.size.0 * 3;
            let source = &self.previous.bytes[view.y * stride + view.x * 3..];
            area(source, stride, view.w, view.h, 32, 18)
        } else {
            frame.area_sample(32, 18)
        }
    }
}

struct Sample {
    time: f64,
    dimensions: (usize, usize),
    pixels: Vec<u8>,
}

fn similar(sample: &[u8], previous: &[u8], mean: u32, peak: u8) -> bool {
    if sample.len() != previous.len() || sample.is_empty() {
        return false;
    }
    let mut total = 0;
    for (a, b) in sample.iter().zip(previous) {
        let diff = a.abs_diff(*b);
        if diff >= peak {
            return false;
        }
        total += diff as u32;
    }
    total < sample.len() as u32 * mean
}

pub struct Vision {
    options: Options,
    automatic: bool,
    inference: Option<Box<dyn Inference>>,
    pose: Prepared,
    objectives: Option<Box<Prepared>>,
    field: Prepared,
    threshold: Option<f32>,
    objects: Vec<Detection>,
    tracked: usize,
    full_pose: bool,
    terrain: Option<Terrain>,
    sample: Option<Sample>,
    last: Option<(WeakFrame, bool)>,
    pub terrain_reused: bool,
}

impl Vision {
    pub fn new(paths: &Paths, runtime: &Runtime, settings: &Settings, defer: bool) -> Result<Self> {
        Self::with_models(paths, None, runtime, settings, defer)
    }

    pub fn live(
        paths: &Paths,
        runtime: &Runtime,
        settings: &Settings,
        cuda: bool,
        cancel: &crate::cancel::Cancel,
        defer: bool,
    ) -> Result<Self> {
        #[cfg(windows)]
        if cuda {
            let mut options = Options::new(
                paths.assets().join("models"),
                runtime,
                settings,
                Provider::Cuda,
            );
            options.worker = Some(worker::Launch::new(cancel)?);
            let automatic = settings.provider == "auto";
            match Self::open(options, automatic, defer) {
                Ok(instance) => return Ok(instance),
                Err(error) if !automatic || cancel.stopped() => return Err(error),
                Err(_) => {}
            }
        }
        #[cfg(not(windows))]
        let _ = (cancel, cuda);
        Self::new(paths, runtime, settings, defer)
    }

    pub fn with_models(
        paths: &Paths,
        models: Option<&std::path::Path>,
        runtime: &Runtime,
        settings: &Settings,
        defer: bool,
    ) -> Result<Self> {
        let automatic = settings.provider == "auto";
        let mut last = None;
        let bundled = paths.assets().join("models");
        let folder = models.unwrap_or(&bundled);
        let custom = folder != bundled
            && (dunce::canonicalize(folder)? != dunce::canonicalize(&bundled).unwrap_or_default());
        for provider in runtime.candidates(&settings.provider)? {
            let mut opts = Options::new(folder.to_owned(), runtime, settings, provider);
            if custom {
                opts.custom = true;
                opts.half = false;
                opts.graph = false;
            }
            match Self::open(opts, automatic, defer && !custom) {
                Ok(instance) => return Ok(instance),
                Err(err) => last = Some(err),
            }
        }
        Err(last.unwrap_or_else(|| anyhow::anyhow!("No compatible inference provider")))
    }

    fn open(options: Options, automatic: bool, defer: bool) -> Result<Self> {
        let inference = Self::load(&options, defer)?;
        Ok(Self {
            options,
            automatic,
            inference: Some(inference),
            pose: Prepared::default(),
            objectives: None,
            field: Prepared::default(),
            threshold: None,
            objects: Vec::new(),
            tracked: 0,
            full_pose: false,
            terrain: None,
            sample: None,
            last: None,
            terrain_reused: false,
        })
    }

    fn load(options: &Options, defer: bool) -> Result<Box<dyn Inference>> {
        #[cfg(windows)]
        if let Some(launch) = &options.worker {
            let mut remote = worker::Remote::start(options, launch)?;
            if !defer {
                remote.prepare()?;
            }
            return Ok(Box::new(remote));
        }
        let mut native = Native::new(options.clone())?;
        if !defer {
            native.prepare()?;
        }
        Ok(Box::new(native))
    }

    fn backend(&mut self) -> Result<&mut dyn Inference> {
        if self.inference.is_none() {
            self.inference = Some(Self::load(&self.options, !self.options.custom)?);
        }
        Ok(self.inference.as_deref_mut().unwrap())
    }

    pub fn provider(&self) -> Provider {
        self.options.provider
    }

    pub fn terrain_model(&self) -> Option<&str> {
        self.inference.as_ref()?.models().terrain.as_deref()
    }

    pub fn entity_model(&self) -> &str {
        self.inference.as_ref().map_or("", |m| &m.models().entities)
    }

    pub fn objective_model(&self) -> Option<&str> {
        self.inference.as_ref()?.models().objectives.as_deref()
    }

    pub fn cuda_graphs(&self) -> &[String] {
        self.inference.as_ref().map_or(&[], |m| &m.models().graphs)
    }

    fn fallback(&mut self, error: anyhow::Error) -> Result<()> {
        if error.is::<crate::cancel::Cancelled>() {
            return Err(error);
        }
        let options = &mut self.options;
        #[cfg(windows)]
        let lost = options.worker.is_some() && error.is::<worker::Disconnected>();
        #[cfg(not(windows))]
        let lost = false;

        if !lost && options.graph {
            options.graph = false;
        } else if !lost && (options.packed || options.half) {
            options.packed = false;
            options.half = false;
        } else if self.automatic {
            #[cfg(windows)]
            let dml = options.worker.take().is_some()
                && options.runtime.providers().contains(&Provider::DirectML);
            #[cfg(not(windows))]
            let dml = false;
            if dml {
                options.provider = Provider::DirectML;
            } else if options.provider != Provider::Cpu || lost {
                options.provider = Provider::Cpu;
                options.half = false;
            } else {
                return Err(error);
            }
            options.packed = dml;
            options.graph = false;
        } else {
            return Err(error);
        }
        self.inference = None;
        self.invalidate();
        Ok(())
    }

    pub fn prepare_battle(&mut self) -> Result<()> {
        while let Err(e) = self.backend().and_then(|b| b.prepare()) {
            self.fallback(e)?;
        }
        Ok(())
    }

    pub fn invalidate(&mut self) {
        self.last = None;
        self.sample = None;
        self.terrain = None;
        self.threshold = None;
        self.tracked = 0;
        self.objects.clear();
        self.full_pose = false;
        self.terrain_reused = false;
    }

    pub fn release(&mut self, unload: bool) {
        if unload || self.full_pose {
            self.invalidate();
        } else {
            self.sample = None;
            self.terrain = None;
            self.terrain_reused = false;
        }
        if unload {
            self.pose = Prepared::default();
        }
        self.objectives = None;
        self.field = Prepared::default();
        if let Some(inference) = &mut self.inference {
            inference.release(unload);
        }
    }

    pub fn analyze(
        &mut self,
        frame: &Frame,
        threshold: f64,
        battle_only: bool,
        time: Option<f64>,
    ) -> Result<(Vec<Detection>, Option<Terrain>)> {
        loop {
            match self.infer(frame, threshold as f32, battle_only, time) {
                Ok(value) => return Ok(value),
                Err(e) => self.fallback(e)?,
            }
        }
    }

    fn detect(&mut self, frame: &Frame, threshold: f32, battle_only: bool) -> Result<bool> {
        if self.options.custom {
            self.backend()?.prepare()?;
        }
        let [entity_size, objective_size, _] = self.backend()?.sizes();
        let same_entity = self.pose.prepare(frame, entity_size);
        let (objective, same_objective) = if objective_size == entity_size {
            (&self.pose.previous, true)
        } else {
            let prepared = self.objectives.get_or_insert_default();
            let same = prepared.prepare(frame, objective_size);
            (&prepared.previous, same)
        };
        let same = same_entity && same_objective && self.threshold == Some(threshold);
        let had_player = self.objects[..self.tracked]
            .iter()
            .any(|o| o.label == "player");
        if same && (self.full_pose || battle_only && !had_player) {
            return Ok(!battle_only || had_player);
        }
        self.threshold = None;
        let result = self.inference.as_mut().unwrap().pose(
            [&self.pose.previous, objective],
            threshold,
            battle_only,
            !same && had_player && battle_only,
        )?;
        self.objects = result.objects;
        self.tracked = result.tracked;
        self.full_pose = result.complete;
        self.threshold = Some(threshold);
        Ok(self.full_pose)
    }

    fn reuse_limits(&self) -> Option<(f64, u32, u8)> {
        match self.provider() {
            Provider::Cpu => Some((0.18, 6, 72)),
            Provider::DirectML => Some((0.21, 3, 48)),
            Provider::Cuda | Provider::CoreML => Some((0.16, 3, 48)),
            _ => None,
        }
    }

    pub fn supports_terrain_reuse(&self) -> bool {
        self.reuse_limits().is_some()
    }

    pub fn cpu_thread_budget(&self) -> usize {
        self.options.threads
    }

    fn reuse_terrain(&mut self, frame: &Frame, stamp: Option<f64>) -> bool {
        let (Some(time), Some((age, mean, peak))) = (stamp, self.reuse_limits()) else {
            self.sample = None;
            return false;
        };
        let pixels = self.pose.sample(frame);
        let dimensions = (frame.w, frame.h);
        if self.terrain.is_some()
            && self.sample.as_ref().is_some_and(|last| {
                last.dimensions == dimensions
                    && (0.0..age).contains(&(time - last.time))
                    && similar(&pixels, &last.pixels, mean, peak)
            })
        {
            return true;
        }
        self.sample = Some(Sample {
            time,
            dimensions,
            pixels,
        });
        false
    }

    fn infer(
        &mut self,
        frame: &Frame,
        threshold: f32,
        battle_only: bool,
        stamp: Option<f64>,
    ) -> Result<(Vec<Detection>, Option<Terrain>)> {
        if self.threshold == Some(threshold)
            && let Some((source, mode)) = &self.last
            && *mode == battle_only
            && source.matches(frame)
        {
            self.last = Some((frame.downgrade(), battle_only));
            self.terrain_reused = self.full_pose;
            return Ok((
                self.objects.clone(),
                if self.full_pose {
                    self.terrain.clone()
                } else {
                    None
                },
            ));
        }
        self.last = None;
        self.terrain_reused = false;
        if !self.detect(frame, threshold, battle_only)? {
            self.sample = None;
            if !self.full_pose {
                self.last = Some((frame.downgrade(), battle_only));
            }
            return Ok((self.objects[..self.tracked].to_vec(), None));
        }
        self.terrain_reused = self.reuse_terrain(frame, stamp.filter(|_| battle_only));
        let backend = self.inference.as_mut().unwrap();
        if !self.terrain_reused
            && (!self.field.prepare(frame, backend.sizes()[2]) || self.terrain.is_none())
        {
            self.terrain = Some(backend.terrain(&self.field.previous)?);
        }
        if !self.terrain_reused {
            self.last = Some((frame.downgrade(), battle_only));
        }
        Ok((self.objects.clone(), self.terrain.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{frame::Rect, test_support};
    use serde_json::Value;
    use std::io::{Cursor, Read};
    use zip::ZipArchive;

    #[test]
    #[ignore = "requires cargo xtask prepare"]
    fn custom_models_keep_their_own_shapes_and_classes() -> Result<()> {
        let paths = Paths::isolated(test_support::source());
        let runtime = test_support::runtime()?;
        let temp = tempfile::tempdir()?;
        ZipArchive::new(Cursor::new(include_bytes!(
            "../../tests/fixtures/custom_models.zip"
        )))?
        .extract(temp.path())?;
        let source = Frame::bgr(640, 360, vec![28; 640 * 360 * 3])?;
        for provider in ["cpu", "dml"] {
            if provider == "dml" && !test_support::test_directml() {
                continue;
            }
            let settings = Settings {
                provider: provider.into(),
                gpu_fp16: true,
                ..Settings::default()
            };
            let mut model =
                Vision::with_models(&paths, Some(temp.path()), &runtime, &settings, false)?;
            assert_eq!(model.entity_model(), "entities.onnx");
            assert_eq!(model.objective_model(), Some("objectives.onnx"));
            for _ in 0..2 {
                let (objects, field) = model.analyze(&source, 0.7, true, None)?;
                assert_eq!(
                    objects.iter().map(|o| o.label).collect::<Vec<_>>(),
                    ["player", "power_cube"]
                );
                for object in objects {
                    assert!(object.point.iter().all(|v| (v - 0.5).abs() < 0.01));
                }
                let field = field.unwrap();
                assert_eq!((field.w, field.h), (72, 40));
                assert!(field.data.iter().all(|v| *v == 6));
                model.release(true);
                assert_eq!(model.pose.current.bytes.capacity(), 0);
                assert_eq!(model.pose.previous.bytes.capacity(), 0);
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires cargo xtask prepare"]
    fn reference_detections_and_masks() -> Result<()> {
        let paths = Paths::isolated(test_support::source());
        let runtime = test_support::runtime()?;
        let source = test_support::training()?;
        let samples = [
            source.clone(),
            source.view(Rect {
                x: 10,
                y: 5,
                w: 1433,
                h: 890,
            }),
            source.resize(1280, 720),
            source.resize(1920, 1080),
            source.resize(960, 540),
        ];
        let mut archive = ZipArchive::new(Cursor::new(include_bytes!(
            "../../tests/fixtures/vision.zip"
        )))?;
        for (name, provider, half) in [
            ("cpu", "cpu", false),
            ("dml", "dml", false),
            ("half", "dml", true),
        ] {
            if provider == "dml" && !test_support::test_directml() {
                continue;
            }
            let settings = Settings {
                provider: provider.into(),
                gpu_fp16: half,
                ..Settings::default()
            };
            let mut model = Vision::new(&paths, &runtime, &settings, true)?;
            assert!(model.terrain_model().is_none());
            let reference: Vec<Value> =
                serde_json::from_reader(archive.by_name(&format!("{name}.json"))?)?;
            for (i, frame) in samples.iter().enumerate() {
                let (objects, field) = model.analyze(frame, 0.3, true, Some(i as f64))?;
                let expected = reference[i]["objects"].as_array().unwrap();
                assert_eq!(objects.len(), expected.len());
                for (object, previous) in objects.iter().zip(expected) {
                    assert_eq!(object.label, previous["label"].as_str().unwrap());
                    let actual = object
                        .point
                        .into_iter()
                        .chain(object.bounds)
                        .chain([object.score as f64]);
                    let values = previous["point"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .chain(previous["box"].as_array().unwrap())
                        .chain([&previous["score"]]);
                    for (n, v) in actual.zip(values) {
                        assert!(
                            (n - v.as_f64().unwrap()).abs() < 0.0001,
                            "{name} sample {i}: {n} vs {v}"
                        );
                    }
                }
                let mask = field.unwrap();
                assert_eq!(mask.w, reference[i]["width"].as_u64().unwrap() as usize);
                assert_eq!(mask.h, reference[i]["height"].as_u64().unwrap() as usize);
                let mut bytes = Vec::new();
                archive
                    .by_name(&format!("{name}-{i}.mask"))?
                    .read_to_end(&mut bytes)?;
                let changed = mask.data.iter().zip(&bytes).filter(|(a, b)| a != b).count();
                assert_eq!(mask.data.len(), bytes.len());
                assert!(
                    changed <= 2,
                    "{name} sample {i}: {changed} terrain differences"
                );
                let (cached, reused) = model.analyze(frame, 0.3, true, Some(i as f64 + 0.02))?;
                assert_eq!(cached, objects);
                assert!(model.terrain_reused);
                assert!(std::sync::Arc::ptr_eq(&reused.unwrap().data, &mask.data));
            }
        }
        Ok(())
    }
}
