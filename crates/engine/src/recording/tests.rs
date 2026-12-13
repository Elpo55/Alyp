use super::*;
use anyhow::Context;
use std::io::Write;
use zip::{ZipWriter, write::SimpleFileOptions};

fn capture(capacity: usize) -> (Channel, mpsc::Receiver<Sample>) {
    let (tx, rx) = mpsc::sync_channel(capacity);
    let status = Status(Arc::new(Mutex::new(State {
        file: "capture.zip".into(),
        active: true,
        ..State::default()
    })));
    (
        Channel {
            status,
            tx,
            step: 0.5,
        },
        rx,
    )
}

fn event(time: f64) -> Value {
    json!({"time":time,"type":"frame","entry":1})
}

#[test]
fn slow_writer_bounds_frame_memory_and_keeps_metadata() -> Result<()> {
    let (channel, rx) = capture(4);
    let image = Frame::bgr(24, 16, vec![135; 24 * 16 * 3])?;
    for time in [1., 1.2, 1.5, 2., 2.5] {
        channel.submit(event(time), Some(&image));
    }
    let status = channel.status.get();
    assert_eq!(status["skipped_frames"], 2);
    assert_eq!(status["dropped"], 1);
    let received: Vec<_> = rx.try_iter().map(|sample| sample.frame.is_some()).collect();
    assert_eq!(received, [true, false, true, false]);
    assert!(!image.is_shared());
    Ok(())
}

#[test]
fn hitting_the_file_limit_preserves_the_last_complete_pair() -> Result<()> {
    let dest = tempfile::tempdir()?;
    let (channel, rx) = capture(3);
    let first = Frame::bgr(40, 40, vec![64; 40 * 40 * 3])?;
    channel.submit(event(1.), Some(&first));
    let next = Frame::bgr(40, 40, vec![96; 40 * 40 * 3])?;
    let mut second = event(2.);
    second["details"] = "x".repeat(MAX_JSON as usize - 256).into();
    channel.submit(second, Some(&next));
    let status = channel.status.clone();
    drop(channel);
    let config = Settings {
        record_limit_mb: 1,
        ..Settings::default()
    };
    writer::write(dest.path(), &config, 0., rx, &status)?;
    let saved = status.get();
    assert_eq!(saved["limit_kind"], "size");
    assert_eq!(saved["frames_written"], 1);
    assert_eq!(saved["saved"], true);
    let path = dest.path().join("capture.zip");
    assert!(path.metadata()?.len() <= 1024 * 1024);
    let mut trace = Recording::open(&path)?;
    assert!(first.equals(&trace.read()?.context("Missing first frame")?.1));
    assert!(trace.read()?.is_none());
    assert_eq!(zip::ZipArchive::new(std::fs::File::open(&path)?)?.len(), 4);
    Ok(())
}

#[test]
fn failed_export_keeps_existing_capture_and_removes_partial_output() -> Result<()> {
    let dest = tempfile::tempdir()?;
    let (channel, rx) = capture(2);
    let path = dest.path().join("capture.zip");
    std::fs::write(&path, b"saved recording")?;
    channel.submit(json!({"type":"end","time":1.}), None);
    let status = channel.status.clone();
    drop(channel);
    assert!(writer::write(dest.path(), &Settings::default(), 0., rx, &status).is_err());
    assert_eq!(std::fs::read(path)?, b"saved recording");
    assert_eq!(std::fs::read_dir(dest.path())?.count(), 1);
    assert_eq!(status.get()["saved"], false);
    Ok(())
}

fn recording_error(manifest: Option<&[u8]>, event: &[u8], image: Option<&[u8]>) -> Result<String> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("trace.zip");
    let mut archive = ZipWriter::new(std::fs::File::create(&path)?);
    let options = SimpleFileOptions::default();
    for (name, data) in [
        ("manifest.json", manifest),
        ("events/00000000.json", Some(event)),
        ("frames/a.png", image),
    ] {
        if let Some(data) = data {
            archive.start_file(name, options)?;
            archive.write_all(data)?;
        }
    }
    archive.finish()?;
    let failure = Recording::open(&path)
        .and_then(|mut data| data.read())
        .err()
        .context("Malformed trace succeeded")?;
    Ok(failure.to_string())
}

#[test]
fn rejects_broken_metadata_and_dimensions_before_decoding() -> Result<()> {
    let v1 = Some(br#"{"version":1}"#.as_slice());
    let event = br#"{"type":"frame","image":"frames/a.png","time":1.0}"#;
    assert!(recording_error(None, event, None)?.contains("manifest"));
    assert!(recording_error(Some(br#"{"version":2}"#), event, None)?.contains("version"));
    assert!(recording_error(v1, b"[]", None)?.contains("event"));
    assert!(recording_error(v1, event, None)?.contains("missing a frame"));
    for key in ["captured", "time"] {
        let mut item: Value = serde_json::from_slice(event)?;
        item[key] = true.into();
        assert!(recording_error(v1, &serde_json::to_vec(&item)?, None)?.contains("timestamp"));
    }
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend_from_slice(&u32::MAX.to_be_bytes());
    png.extend_from_slice(&10u32.to_be_bytes());
    assert!(recording_error(v1, event, Some(&png))?.contains("dimensions"));
    Ok(())
}
