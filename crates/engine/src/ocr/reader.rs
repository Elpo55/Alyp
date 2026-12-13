use super::{
    model::Engine,
    words::{self, Word},
};
use crate::{
    frame::{Frame, Rect, WeakFrame},
    runtime::{Provider, Runtime, cpu_count},
    settings::Region,
};
use anyhow::Result;
use std::sync::Arc;

type Signature = (usize, usize, u128);

pub struct Reader {
    runtime: Runtime,
    threads: usize,
    requested: Option<Provider>,
    accelerator: Provider,
    engine: Option<Engine>,
    previous: Option<WeakFrame>,
    signature: Option<Signature>,
    words: Arc<[Word]>,
    counter: Option<(Region, Signature, Option<u64>)>,
}

impl Reader {
    pub fn new(runtime: Runtime, threads: usize) -> Self {
        Self {
            runtime,
            threads: threads.clamp(1, 3.min(cpu_count())),
            requested: None,
            accelerator: Provider::Cpu,
            engine: None,
            previous: None,
            signature: None,
            words: Arc::default(),
            counter: None,
        }
    }

    pub fn use_provider(&mut self, provider: Provider) {
        if self.requested == Some(provider) {
            return;
        }
        self.requested = Some(provider);
        self.accelerator = match provider {
            Provider::Cuda | Provider::DirectML if self.runtime.providers().contains(&provider) => {
                provider
            }
            Provider::Cuda if self.runtime.providers().contains(&Provider::DirectML) => {
                Provider::DirectML
            }
            _ => Provider::Cpu,
        };
        self.release();
    }

    pub fn prepare(&mut self, provider: Provider) -> Result<()> {
        self.use_provider(provider);
        self.with_engine(true, |_| Ok(()))
    }

    pub fn provider(&self) -> Provider {
        self.accelerator
    }

    pub fn release(&mut self) {
        self.engine = None;
        self.invalidate();
    }

    pub fn invalidate(&mut self) {
        self.previous = None;
        self.signature = None;
        self.words = Arc::default();
        self.counter = None;
    }

    pub fn suspend(&mut self, low_memory: bool) {
        self.previous = None;
        if low_memory {
            self.engine = None;
        } else if let Some(eng) = self.engine.as_mut() {
            eng.suspend();
        }
    }

    fn engine(&mut self, parallel: bool) -> Result<&mut Engine> {
        if self.engine.is_none() {
            self.engine = Some(Engine::new(
                &self.runtime,
                self.accelerator,
                self.threads,
                parallel,
            )?);
        }
        Ok(self.engine.as_mut().unwrap())
    }

    fn with_engine<T>(
        &mut self,
        parallel: bool,
        mut run: impl FnMut(&mut Engine) -> Result<T>,
    ) -> Result<T> {
        let result = self.engine(parallel).and_then(&mut run);
        if result.is_err() && self.accelerator != Provider::Cpu {
            self.engine = None;
            self.accelerator = Provider::Cpu;
            return run(self.engine(false)?);
        }
        result
    }

    fn recognize(&mut self, frame: &Frame, area: Region) -> Result<Vec<Word>> {
        self.with_engine(false, |engine| engine.words(frame, area))
    }

    pub fn read(&mut self, image: &Frame) -> Result<Arc<[Word]>> {
        if self.previous.as_ref().is_some_and(|p| p.matches(image)) {
            self.previous = Some(image.downgrade());
            return Ok(self.words.clone());
        }
        let frame = if image.w > 1100 {
            let h = ((image.h as f64 * 1100. / image.w as f64).round_ties_even() as usize).max(1);
            image.resize(1100, h)
        } else {
            image.clone()
        };
        let signature = (frame.w, frame.h, frame.digest());
        if self.signature != Some(signature) {
            self.words = self.recognize(&frame, words::ALL)?.into();
            self.signature = Some(signature);
        }
        self.previous = Some(image.downgrade());
        Ok(self.words.clone())
    }

    pub fn trophies(&mut self, image: &Frame, region: Region) -> Result<Option<u64>> {
        let (w, h) = (image.w as f64, image.h as f64);
        let x = (region[0] * w) as usize;
        let y = (region[1] * h) as usize;
        let cw = ((region[2] * w).ceil() as usize).saturating_sub(x);
        let ch = ((region[3] * h).ceil() as usize).saturating_sub(y);
        let patch = image.view(Rect { x, y, w: cw, h: ch });
        let signature = (image.w, image.h, patch.digest());
        if let Some((r, s, value)) = self.counter
            && r == region
            && s == signature
        {
            return Ok(value);
        }
        let scale = (1440. / h).min(960. / patch.w as f64).min(3.);
        let zoom = |n: usize| ((n as f64 * scale).round_ties_even() as usize).max(1);
        let (zw, zh) = (zoom(patch.w), zoom(patch.h));
        let padded = patch.resize(zw, zh).padded(16, 16);
        let dx = patch.w as f64 / (w * zw as f64);
        let dy = patch.h as f64 / (h * zh as f64);
        let area = [
            x as f64 / w - 16. * dx,
            y as f64 / h - 16. * dy,
            padded.w as f64 * dx,
            padded.h as f64 * dy,
        ];
        let count = words::trophies(&self.recognize(&padded, area)?, region);
        self.counter = Some((region, signature, count));
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support;

    #[test]
    #[ignore = "requires cargo xtask prepare"]
    fn failed_acceleration_retries_once_and_does_not_reload_on_each_frame() -> Result<()> {
        let runtime = test_support::runtime()?;
        let missing = [Provider::Cuda, Provider::DirectML, Provider::CoreML]
            .into_iter()
            .find(|p| !runtime.providers().contains(p))
            .unwrap();
        let image = test_support::training()?;
        let mut reader = Reader::new(runtime, 2);
        reader.requested = Some(missing);
        reader.accelerator = missing;
        reader.prepare(missing)?;
        assert_eq!(reader.provider(), Provider::Cpu);
        assert!(reader.engine.is_some());
        reader.release();
        reader.accelerator = missing;
        let words = reader.read(&image)?;
        assert!(!words.is_empty());
        assert_eq!(reader.provider(), Provider::Cpu);
        reader.use_provider(missing);
        assert!(reader.engine.is_some());
        assert!(Arc::ptr_eq(&words, &reader.read(&image)?));
        reader.suspend(true);
        assert!(reader.engine.is_none());
        assert!(Arc::ptr_eq(&words, &reader.read(&image)?));
        assert!(reader.engine.is_none());
        reader.use_provider(Provider::Cpu);
        assert!(reader.signature.is_none());
        reader.runtime.models = tempfile::tempdir()?.path().to_path_buf();
        assert!(reader.read(&image).is_err());
        Ok(())
    }
}
