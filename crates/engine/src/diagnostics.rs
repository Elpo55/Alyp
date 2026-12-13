mod benchmark;

pub(crate) use benchmark::Benchmark;
pub use benchmark::{measure, measure_from_input};

use crate::{
    android::{Adb, Device, Frames},
    cancel::Cancel,
    frame::Frame,
    media::H264,
    menu::Templates,
    ocr::Reader,
    paths::Paths,
    runtime::{self, Provider, Runtime},
    settings::Settings,
    strategy,
    vision::Vision,
};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Instant;

fn capture(paths: &Paths, device: &Device, settings: &Settings, info: &mut Value) -> Result<Frame> {
    let mut snapshot = None;
    if settings.capture != "video" || settings.capture_max_dimension > 0 {
        match device.screenshot(30) {
            Ok(image) => {
                info["capture"] = "snapshot".into();
                snapshot = Some(image);
            }
            Err(e) if settings.capture == "auto" && settings.capture_max_dimension == 0 => {
                info["snapshot_error"] = e.to_string().into()
            }
            Err(e) => return Err(e),
        }
    }
    if settings.capture != "snapshot" {
        let video = Arc::new(Settings {
            capture: "video".into(),
            ..settings.clone()
        });
        let shape = snapshot.as_ref().map_or([0, 0], |f| [f.w, f.h]);
        let result = Frames::new(paths, device.clone(), &video, shape, None)
            .and_then(|mut frames| frames.next(-1.));
        match result {
            Ok((_, image)) => {
                info["capture"] = "video".into();
                return Ok(image);
            }
            Err(e) if settings.capture == "auto" => {
                if let Some(reason) = info["snapshot_error"].as_str() {
                    bail!("Android capture failed. PNG: {reason}. H.264: {e}");
                }
                info["video_error"] = e.to_string().into();
            }
            Err(e) => return Err(e),
        }
    }
    snapshot.context("No Android frame")
}

fn components(paths: &Paths, runtime: &Runtime, threads: usize) -> Result<Value> {
    let frame = Frame::bgr(640, 360, vec![0; 640 * 360 * 3])?;
    let mut reader = Reader::new(runtime.clone(), threads);
    reader.use_provider(Provider::Cpu);
    reader
        .read(&frame)
        .context("Failed to load the OCR models")?;
    drop(reader);
    Templates::new(&paths.assets())?.find(&frame, None)?;
    let status = |r: Result<()>| match r {
        Ok(()) => Value::Bool(true),
        Err(e) => Value::String(format!("{e:#}")),
    };
    Ok(json!({
        "video": status(H264::new(paths).map(drop)),
        "playstyles": status(strategy::check_worker()),
        "touch": paths.assets().join("touch.jar").is_file(),
        "ocr": true,
        "menus": true
    }))
}

pub fn doctor(paths: &Paths, settings: &Settings, device: Option<&str>) -> Result<Value> {
    let system = match std::env::consts::OS {
        "windows" => "Windows",
        "macos" => "Darwin",
        s => s,
    };
    let mut info = json!({
        "version": crate::VERSION,
        "system": system,
        "arch": std::env::consts::ARCH,
        "engine": "rust"
    });
    let cancel = Cancel::default();
    let raw = if let Some(serial) = device {
        let device = Device::select(Adb::new(paths)?, Some(serial), cancel.clone())?;
        let image = capture(paths, &device, settings, &mut info)?;
        info["device"] = serial.into();
        info["game_visible"] = device.visible(&settings.package)?.into();
        image
    } else {
        Frame::bgr(960, 540, vec![0; 960 * 540 * 3])?
    };
    let frame = raw.crop(settings.viewport);
    let cuda = runtime::select_runtime(paths, settings, &cancel)?;
    let rt = Runtime::load(paths, cuda)?;
    let start = Instant::now();
    let mut model = Vision::new(paths, &rt, settings, false)?;
    let loaded = Instant::now();
    let startup = model.provider();
    let (objects, terrain) = model.analyze(&frame, settings.confidence, false, None)?;
    let analyzed = Instant::now();
    let ms = |time: std::time::Duration| (time.as_secs_f64() * 100000.).round_ties_even() / 100.;
    let version = rt.version()?;
    let providers = rt.providers().iter().map(|p| p.name()).collect::<Vec<_>>();
    let details = json!({
        "resolution": [raw.w, raw.h],
        "runtime": version,
        "providers": providers,
        "requested_provider": settings.provider,
        "startup_provider": startup.name(),
        "provider": model.provider().name(),
        "model_load_ms": ms(loaded - start),
        "first_inference_ms": ms(analyzed - loaded),
        "terrain_model": model.terrain_model(),
        "entity_model": model.entity_model(),
        "objective_model": model.objective_model(),
        "viewport_resolution": [frame.w, frame.h],
        "detections": objects.len(),
        "terrain": terrain.map(|t| [t.h, t.w]),
    });
    if model.provider() == runtime::Provider::Cuda {
        info["cuda_graphs"] = json!(model.cuda_graphs());
    }
    drop(model);
    info["components"] = components(paths, &rt, settings.threads)?;
    let Value::Object(details) = details else {
        unreachable!()
    };
    info.as_object_mut().unwrap().extend(details);
    Ok(info)
}
