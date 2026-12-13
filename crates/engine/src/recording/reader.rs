use super::{MAX_FILES, MAX_IMAGE, MAX_JSON};
use crate::frame::Frame;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    fs::File,
    io::{BufReader, Read},
    path::Path,
};
use zip::ZipArchive;

type Archive = ZipArchive<BufReader<File>>;

fn data(file: impl Read, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "Recording entry too large");
    Ok(bytes)
}

pub struct Recording {
    zip: Archive,
    cursor: usize,
    previous: Option<(String, Frame)>,
    pub manifest: Value,
}

impl Recording {
    pub fn open(path: &Path) -> Result<Self> {
        let mut zip = ZipArchive::new(BufReader::new(File::open(path)?))?;
        ensure!(zip.len() <= MAX_FILES, "Recording metadata is too large");
        let manifest = {
            let file = zip
                .by_name("manifest.json")
                .context("The ZIP has no Alyp recording manifest")?;
            ensure!(file.size() <= MAX_JSON, "Recording metadata is too large");
            serde_json::from_slice::<Value>(&data(file, MAX_JSON)?)?
        };
        ensure!(manifest.is_object(), "Invalid Alyp recording manifest");
        ensure!(
            manifest["version"].as_u64() == Some(1),
            "Unsupported diagnostic recording version"
        );
        Ok(Self {
            zip,
            cursor: 0,
            previous: None,
            manifest,
        })
    }

    fn image(&mut self, name: &str) -> Result<Frame> {
        if let Some((key, frame)) = &self.previous
            && key == name
        {
            return Ok(frame.clone());
        }
        self.previous = None;
        let file = self
            .zip
            .by_name(name)
            .context("The recording is missing a frame")?;
        ensure!(file.size() <= MAX_IMAGE, "Recorded frame is too large");
        let payload = data(file, MAX_IMAGE)?;
        ensure!(
            payload.len() >= 24 && payload.starts_with(b"\x89PNG\r\n\x1a\n"),
            "Invalid recorded PNG"
        );
        let w = u32::from_be_bytes(payload[16..20].try_into()?);
        let h = u32::from_be_bytes(payload[20..24].try_into()?);
        ensure!(
            (1..=16384).contains(&w) && (1..=16384).contains(&h) && w * h <= 100_000_000,
            "Recorded image dimensions are too large"
        );
        let image = Frame::decode(&payload).context("Could not decode a recorded frame")?;
        self.previous = Some((name.into(), image.clone()));
        Ok(image)
    }

    pub fn read(&mut self) -> Result<Option<(f64, Frame, Value)>> {
        while self.cursor < self.zip.len() {
            let index = self.cursor;
            self.cursor += 1;
            let event = {
                let file = self.zip.by_index(index)?;
                if !file.name().starts_with("events/") || !file.name().ends_with(".json") {
                    continue;
                }
                ensure!(file.size() <= MAX_JSON, "Recording event is too large");
                serde_json::from_slice::<Value>(&data(file, MAX_JSON)?)?
            };
            ensure!(event.is_object(), "Invalid recording event");
            if event["type"] != "frame" || event["image"].is_null() {
                continue;
            }
            let t = event["time"]
                .as_f64()
                .context("Invalid recorded timestamp")?;
            ensure!(
                t.is_finite()
                    && event
                        .get("captured")
                        .is_none_or(|v| v.as_f64().is_some_and(f64::is_finite)),
                "Invalid recorded timestamp"
            );
            let name = event["image"]
                .as_str()
                .filter(|s| s.starts_with("frames/"))
                .context("Invalid recorded frame")?;
            let frame = self.image(name)?;
            return Ok(Some((t, frame, event)));
        }
        Ok(None)
    }
}
