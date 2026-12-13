use crate::{files, paths::Paths, settings::Settings};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use xxhash_rust::xxh3::Xxh3;

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Measurement {
    fingerprint: u64,
    threads: usize,
    half: bool,
    recorded: u64,
    dml: Option<u64>,
    cuda: Option<u64>,
}

impl Measurement {
    fn valid(self, fingerprint: u64, now: u64) -> bool {
        let lifetime = if self.cuda.is_some() && self.dml.is_some() {
            7 * 24 * 3600
        } else {
            3600
        };
        self.fingerprint == fingerprint
            && now
                .checked_sub(self.recorded)
                .is_some_and(|age| age < lifetime)
            && (self.cuda.is_some() || self.dml.is_some())
            && self.cuda != Some(0)
            && self.dml != Some(0)
    }
    fn prefer_cuda(self) -> bool {
        self.cuda
            .is_some_and(|time| self.dml.is_none_or(|dml| time < dml))
    }
}

fn describe(hash: &mut Xxh3, path: &Path) {
    let Ok(data) = path.metadata() else {
        0_u64.hash(hash);
        return;
    };
    data.len().hash(hash);
    data.modified().ok().hash(hash);
}

fn fingerprint(paths: &Paths) -> u64 {
    let mut hash = Xxh3::new();
    crate::VERSION.hash(&mut hash);
    for key in ["CUDA_VISIBLE_DEVICES", "CUDA_PATH", "PATH"] {
        std::env::var_os(key).hash(&mut hash);
    }
    if let Some(system) = std::env::var_os("SystemRoot") {
        describe(&mut hash, &Path::new(&system).join("System32/nvcuda.dll"));
    }
    if let Ok(exe) = std::env::current_exe() {
        describe(&mut hash, &exe);
    }
    for dll in [
        "DirectML.dll",
        "onnxruntime.dll",
        "cuda/onnxruntime.dll",
        "cuda/onnxruntime_providers_cuda.dll",
    ] {
        describe(&mut hash, &paths.libraries().join(dll));
    }
    for model in [
        "entities",
        "objectives",
        "terrain",
        "entities_bgr",
        "objectives_bgr",
        "terrain_bgr",
        "entities_fp16",
        "objectives_fp16",
        "entities_fp16_bgr",
        "objectives_fp16_bgr",
        "terrain_dml",
    ] {
        describe(
            &mut hash,
            &paths.assets().join(format!("models/{model}.onnx")),
        );
    }
    hash.finish()
}

pub(super) fn select(
    paths: &Paths,
    settings: &Settings,
    mut measure: impl FnMut(&str) -> Result<Option<u64>>,
) -> Result<bool> {
    let file = paths.history.join("inference.json");
    let fingerprint = fingerprint(paths);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut saved = files::read_limited(&file, 8192)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<Measurement>>(&bytes).ok())
        .unwrap_or_default();
    saved.retain(|pair| pair.valid(fingerprint, now));
    if let Some(pair) = saved
        .iter()
        .find(|pair| pair.threads == settings.threads && pair.half == settings.gpu_fp16)
    {
        return Ok(pair.prefer_cuda());
    }
    let current = Measurement {
        fingerprint,
        threads: settings.threads,
        half: settings.gpu_fp16,
        recorded: now,
        dml: measure("dml")?.filter(|t| *t > 0),
        cuda: measure("cuda")?.filter(|t| *t > 0),
    };
    if current.valid(fingerprint, now) {
        saved.truncate(7);
        saved.insert(0, current);
        if let Ok(json) = serde_json::to_vec(&saved) {
            let _ = files::folder(&paths.history).and_then(|_| files::save(&file, &json));
        }
    }
    Ok(current.prefer_cuda())
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;

    #[test]
    fn reuses_only_matching_results_and_recovers_from_damage() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let paths = Paths::isolated(tmp.path());
        let mut settings = Settings::default();
        let cuda = |name: &str| Ok(Some(if name == "cuda" { 8 } else { 12 }));
        assert!(select(&paths, &settings, cuda)?);
        assert!(select(&paths, &settings, |_| panic!(
            "repeated inference test"
        ))?);
        settings.gpu_fp16 = !settings.gpu_fp16;
        assert!(!select(&paths, &settings, |_| Ok(Some(10)))?);
        settings.gpu_fp16 = !settings.gpu_fp16;
        assert!(select(&paths, &settings, |_| panic!(
            "lost previous result"
        ))?);
        std::fs::create_dir_all(paths.libraries())?;
        std::fs::write(paths.libraries().join("DirectML.dll"), b"updated")?;
        assert!(!select(&paths, &settings, |name| Ok(
            (name == "dml").then_some(16)
        ))?);
        let file = paths.history.join("inference.json");
        std::fs::write(&file, b"{")?;
        assert!(!select(&paths, &settings, |_| Ok(None))?);
        assert!(select(&paths, &settings, |_| bail!("cancelled")).is_err());
        assert_eq!(std::fs::read(&file)?, b"{");
        assert!(select(&paths, &settings, cuda)?);
        Ok(())
    }

    #[test]
    fn temporary_failures_are_retested_sooner() {
        let mut entry = Measurement {
            fingerprint: 23,
            threads: 4,
            half: false,
            recorded: 10,
            dml: Some(33),
            cuda: None,
        };
        assert!(entry.valid(23, 11));
        assert!(!entry.valid(23, 9));
        assert!(!entry.valid(23, 3610));
        entry.cuda = Some(4);
        assert!(entry.valid(23, 3610));
        assert!(!entry.valid(23, 10 + 7 * 24 * 3600));
    }
}
