use super::{MAX_FILES, MAX_JSON, Sample, Status};
use crate::{files, settings::Settings};
use anyhow::{Result, ensure};
use image::{
    ExtendedColorType, ImageEncoder,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use regex::Regex;
use serde_json::json;
use std::{
    fs::{self, File},
    io::Write,
    path::Path,
    sync::mpsc::Receiver,
};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

fn prune(folder: &Path, current: &str) -> Result<()> {
    let pattern = Regex::new(r"^trace-([0-9]{8}T[0-9]{6})(?:\.([0-9]{6}))?Z-[a-f0-9]{32}\.zip$")?;
    let mut owned = Vec::new();
    for file in fs::read_dir(folder)? {
        let file = file?;
        let Some(name) = file.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if let Some(fields) = pattern.captures(&name)
            && let Ok(info) = file.metadata()
            && info.file_type().is_file()
        {
            let stamp = format!(
                "{}{}",
                &fields[1],
                fields.get(2).map_or("000000", |v| v.as_str())
            );
            owned.push((name == current, stamp, info.modified().ok(), file.path()));
        }
    }
    owned.sort_unstable_by(|a, b| b.cmp(a));
    for (.., file) in owned.into_iter().skip(3) {
        if let Err(e) = fs::remove_file(file)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(e.into());
        }
    }
    Ok(())
}

struct Archive<'a> {
    zip: ZipWriter<&'a mut File>,
    entries: usize,
    bytes: u64,
}

impl Archive<'_> {
    fn put(&mut self, name: &str, data: &[u8]) -> Result<()> {
        self.zip.start_file(
            name,
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
        )?;
        self.zip.write_all(data)?;
        self.bytes += (30 + name.len() + data.len()) as u64;
        self.entries += 1;
        Ok(())
    }
}

pub(super) fn write(
    folder: &Path,
    settings: &Settings,
    start: f64,
    rx: Receiver<Sample>,
    status: &Status,
) -> Result<()> {
    files::folder(folder)?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".trace-")
        .tempfile_in(folder)?;
    let limit = settings.record_limit_mb as u64 * 1024 * 1024;
    let size = {
        let mut archive = Archive {
            zip: ZipWriter::new(tmp.as_file_mut()),
            entries: 0,
            bytes: 0,
        };
        let manifest = serde_json::to_vec(&json!({
            "version":1,"mode":"play","clock":start,"settings":settings,"frame_format":"png",
            "frames":"sampled full capture before viewport crop",
            "input_semantics":"commands submitted to the input backend, without game acknowledgement"
        }))?;
        ensure!(
            manifest.len() <= MAX_JSON as usize,
            "The profile is too large for a diagnostic recording"
        );
        archive.put("manifest.json", &manifest)?;
        let mut previous = None;
        let mut last_file = None;
        let mut encoded = Vec::new();
        for (index, Sample { mut event, frame }) in rx.into_iter().enumerate() {
            encoded.clear();
            let sampled = frame.is_some();
            if let Some(image) = frame {
                let pixels = (image.w, image.h, image.digest());
                if previous != Some(pixels) {
                    let dimensions = (image.w as u32, image.h as u32);
                    PngEncoder::new_with_quality(
                        &mut encoded,
                        CompressionType::Fast,
                        FilterType::Paeth,
                    )
                    .write_image(
                        &image.into_rgb(),
                        dimensions.0,
                        dimensions.1,
                        ExtendedColorType::Rgb8,
                    )?;
                    previous = Some(pixels);
                    last_file = Some(format!("frames/{index:08}.png"));
                }
                status.0.lock().frames_pending -= 1;
            }
            let end = event["type"] == "end";
            if event["type"] == "frame" {
                event["image"] = json!(if sampled { last_file.as_deref() } else { None });
            }
            let body = serde_json::to_vec(&event)?;
            ensure!(
                body.len() <= MAX_JSON as usize,
                "A diagnostic event is too large"
            );
            let count = archive.entries + 2 + usize::from(!encoded.is_empty());
            if count > MAX_FILES {
                status.0.lock().limit_kind = Some("entries");
                break;
            }
            let needed = archive.bytes + (body.len() + encoded.len() + count * 180 + 4096) as u64;
            if needed > limit {
                status.0.lock().limit_kind = Some("size");
                break;
            }
            if !encoded.is_empty() {
                archive.put(last_file.as_deref().unwrap(), &encoded)?;
            }
            archive.put(&format!("events/{index:08}.json"), &body)?;
            let mut state = status.0.lock();
            state.frames_written += u64::from(sampled);
            state.bytes = archive.bytes;
            if end {
                break;
            }
        }
        let summary = status.0.lock().summary();
        archive.put("summary.json", &serde_json::to_vec(&summary)?)?;
        let file = archive.zip.finish()?;
        file.sync_all()?;
        file.metadata()?.len()
    };
    ensure!(size <= limit, "Recording exceeds the configured size limit");
    let name = status.0.lock().file.clone();
    tmp.persist_noclobber(folder.join(&name))
        .map_err(|e| e.error)?;
    {
        let mut s = status.0.lock();
        s.saved = true;
        s.bytes = size;
    }
    prune(folder, &name)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_removes_older_generated_recordings() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let name = |n| format!("trace-20260514T{n:06}Z-0123456789abcdef0123456789abcdef.zip");
        for i in 0..5 {
            fs::write(folder.path().join(name(i)), [])?;
        }
        fs::write(folder.path().join("trace-not-mine.zip"), [])?;
        prune(folder.path(), &name(1))?;
        for i in 0..5 {
            assert_eq!(folder.path().join(name(i)).exists(), matches!(i, 1 | 3 | 4));
        }
        assert!(folder.path().join("trace-not-mine.zip").exists());
        Ok(())
    }
}
