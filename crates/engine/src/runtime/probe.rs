use super::{Provider, Runtime};
use crate::{
    cancel::Cancel,
    child::{command, execute},
    frame::Frame,
    paths::Paths,
    settings::Settings,
    vision::Vision,
};
use anyhow::{Result, bail, ensure};
use once_cell::sync::OnceCell;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[cfg(windows)]
fn nvidia() -> bool {
    use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library};
    unsafe {
        let Ok(lib) = Library::load_with_flags("nvcuda.dll", LOAD_LIBRARY_SEARCH_SYSTEM32) else {
            return false;
        };
        let Ok(init) = lib.get::<unsafe extern "system" fn(u32) -> i32>(c"cuInit") else {
            return false;
        };
        let Ok(count) = lib.get::<unsafe extern "system" fn(*mut i32) -> i32>(c"cuDeviceGetCount")
        else {
            return false;
        };
        let mut devices = 0;
        init(0) == 0 && count(&mut devices) == 0 && devices > 0
    }
}

pub fn has_cuda(paths: &Paths) -> bool {
    #[cfg(windows)]
    {
        static HARDWARE: OnceCell<bool> = OnceCell::new();
        paths
            .libraries()
            .join("cuda")
            .join(super::library_name())
            .is_file()
            && *HARDWARE.get_or_init(nvidia)
    }
    #[cfg(not(windows))]
    {
        let _ = paths;
        false
    }
}

fn probe(args: &[&str], cancel: &Cancel) -> Result<Value> {
    let bytes = execute(
        command(std::env::current_exe()?).arg("probe").args(args),
        Duration::from_secs(45),
        cancel,
    )?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub fn installed(paths: &Paths) -> Result<Vec<&'static str>> {
    let runtime = Runtime::load(paths, false)?;
    let mut list = runtime
        .providers()
        .iter()
        .map(|p| p.id())
        .collect::<Vec<_>>();
    if has_cuda(paths)
        && !list.contains(&"cuda")
        && probe(&["cuda", "--quick"], &Cancel::default()).is_ok()
    {
        list.insert(0, "cuda");
    }
    Ok(list)
}

pub fn available(cancel: &Cancel) -> Result<Value> {
    static PROVIDERS: OnceCell<Value> = OnceCell::new();
    PROVIDERS
        .get_or_try_init(|| {
            let providers = probe(&["list"], cancel)?;
            ensure!(
                providers
                    .as_array()
                    .is_some_and(|p| p.iter().any(|id| id == "cpu")),
                "Could not list inference providers"
            );
            Ok(providers)
        })
        .cloned()
}

fn sample(mut seed: u32) -> Result<Frame> {
    let pixels = (0..1280 * 720 * 3)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed >> 24) as u8
        })
        .collect();
    Frame::bgr(1280, 720, pixels)
}

pub fn benchmark(
    paths: &Paths,
    name: &str,
    half: bool,
    threads: usize,
    quick: bool,
) -> Result<Value> {
    if name == "list" {
        return Ok(json!(installed(paths)?));
    }
    let (provider, cuda) = match name {
        "cpu" => (Provider::Cpu, false),
        "cuda-cpu" => (Provider::Cpu, true),
        "dml" => (Provider::DirectML, false),
        "coreml" => (Provider::CoreML, false),
        "cuda" => (Provider::Cuda, true),
        _ => bail!("Unknown inference provider"),
    };
    let isolated = provider == Provider::Cuda && !quick;
    let runtime = Runtime::load(paths, cuda && !isolated)?;
    let settings = Settings {
        provider: provider.id().into(),
        gpu_fp16: half,
        threads,
        ..Default::default()
    };
    let mut model = Vision::live(
        paths,
        &runtime,
        &settings,
        isolated,
        &Cancel::default(),
        quick,
    )?;
    if quick {
        model.analyze(
            &Frame::bgr(640, 384, vec![0; 640 * 384 * 3])?,
            0.7,
            true,
            None,
        )?;
        ensure!(
            model.provider() == provider,
            "Requested provider did not run"
        );
        return Ok(json!({"provider":provider.id()}));
    }
    let frames = [sample(42)?, sample(146)?];
    let mut timings = Vec::with_capacity(11);
    for i in 0..15 {
        let start = Instant::now();
        model.analyze(&frames[i & 1], 0.7, false, None)?;
        if i >= 4 {
            timings.push(start.elapsed().as_nanos() as u64);
        }
    }
    ensure!(
        model.provider() == provider,
        "Requested provider did not run"
    );
    timings.sort_unstable();
    Ok(json!({"provider":provider.id(),"ns":timings[5]}))
}

pub fn select_runtime(paths: &Paths, s: &Settings, cancel: &Cancel) -> Result<bool> {
    if s.provider == "cuda" {
        return Ok(true);
    }
    if s.provider != "auto" || !has_cuda(paths) {
        return Ok(false);
    }
    cancel.check()?;
    super::selection::select(paths, s, |name| {
        let threads = s.threads.to_string();
        let mut args = vec![name, "--threads", &threads];
        if s.gpu_fp16 {
            args.push("--half");
        }
        let time = probe(&args, cancel).ok().and_then(|v| v["ns"].as_u64());
        cancel.check()?;
        Ok(time)
    })
}
