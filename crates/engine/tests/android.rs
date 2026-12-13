use alyp_engine::{
    android::{Adb, AndroidTouch, Device, Frames},
    cancel::{Cancel, now},
    combat::Touch,
    frame::{Frame, Rect},
    paths::Paths,
    recording::{Recorder, Recording},
    settings::Settings,
};
use anyhow::Result;
use std::{
    fs,
    path::Path,
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

fn fake_device() -> Result<(tempfile::TempDir, Paths, Device)> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let paths = Paths {
        root: root.into(),
        history: root.join("history"),
        workspace: root.join("workspace"),
    };
    let tools = paths.platform_tools();
    fs::create_dir(&tools)?;
    let adb = tools
        .join("adb")
        .with_extension(std::env::consts::EXE_EXTENSION);
    let status = Command::new("rustc")
        .arg("--edition=2024")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/adb.rs"))
        .arg("-o")
        .arg(&adb)
        .status()?;
    assert!(status.success());
    assert!(
        std::env::var_os("ALYP_ADB").is_none(),
        "Run the mock test without ALYP_ADB"
    );
    let adb = Adb::new(&paths)?;
    let device = Device::select(adb, None, Cancel::default())?;
    Ok((temp, paths, device))
}

#[test]
fn closing_the_service_interrupts_pending_discovery() -> Result<()> {
    let (_temp, paths, _device) = fake_device()?;
    let tools = paths.platform_tools();
    fs::write(tools.join("slow-discovery"), [])?;
    let service = Arc::new(alyp_engine::Service::new(paths));
    let pending = service.clone();
    let scan = std::thread::spawn(move || {
        pending.dispatch("devices", &serde_json::json!({"discover": false}))
    });
    wait_for(&tools.join("discovering"))?;
    let start = Instant::now();
    service.close();
    let error = scan.join().unwrap().unwrap_err();
    assert!(error.is::<alyp_engine::cancel::Cancelled>());
    assert!(start.elapsed() < Duration::from_secs(1));
    assert!(
        service
            .dispatch("inferenceDevices", &serde_json::json!({}))
            .is_err()
    );
    Ok(())
}

#[test]
fn transport_bridge_and_fallback() -> Result<()> {
    let (_temp, paths, device) = fake_device()?;
    let tools = paths.platform_tools();
    assert_eq!(device.serial, "emulator-5554");
    let cancel = &device.cancel;
    let adb = &device.adb;
    assert!(
        adb.connect("mock:2024", cancel)
            .unwrap_err()
            .to_string()
            .contains("Approve USB debugging")
    );
    let (_, states) = adb.connect("127.0.0.1:5555", cancel)?;
    assert!(
        !adb.choices(states, "127.0.0.1:5555", cancel)?
            .contains_key("emulator-5554")
    );
    assert_eq!(
        adb.identity("emulator-5554", 5555, cancel).unwrap().1,
        ["127.0.0.1:5555"]
    );
    assert!(device.visible("com.supercell.brawlstars")?);
    assert!(!device.visible("com.other.game")?);
    assert!(device.keyboard("com.supercell.brawlstars")?);
    device.text("Larry & Lawrie")?;
    device.enter()?;
    let shape = [320, 180];
    let rect = Rect::from_region(320, 180, [0., 0., 1., 1.]);
    {
        let mut touch = AndroidTouch::new(&paths, device.clone(), rect, "auto")?;
        assert!(touch.supports_hold());
        touch.movement(Some([1., 0.]), [0.1, 0.8])?;
        touch.movement(Some([1., 0.]), [0.1, 0.8])?;
        touch.hold([0.8, 0.7], [0., -1.])?;
        touch.release()?;
        touch.tap([0.7, 0.3], None)?;
        touch.movement(None, [0.1, 0.8])?;
        touch.swipe([0.5, 0.75], [0.5, 0.25], 150)?;
        touch.reset()?;
    }
    fs::write(tools.join("no-bridge"), [])?;
    let mut touch = AndroidTouch::new(&paths, device.clone(), rect, "auto")?;
    assert!(!touch.supports_hold());
    touch.tap([0.3, 0.2], Some([1., 1.]))?;
    touch.swipe([0.5, 0.75], [0.5, 0.25], 150)?;
    let log = fs::read_to_string(tools.join("commands.log"))?;
    assert_eq!(log.lines().filter(|s| s.starts_with("at 0 ")).count(), 2);
    assert!(log.contains("up 0"));
    assert!(log.contains("at 1 160 134") && log.contains("at 1 160 45"));
    assert_eq!(log.lines().filter(|s| *s == "up 1").count(), 2);
    assert!(log.contains("shell input swipe 160 134 160 45 150"));
    let frame = Frame::bgr(320, 180, vec![120; 320 * 180 * 3])?;
    frame.save(&tools.join("screen.png"))?;
    let settings = Arc::new(Settings::default());
    let mut frames = Frames::new(&paths, device.clone(), &settings, shape, None)?;
    let (t, image) = frames.next(-1.)?;
    assert!(image.equals(&frame));
    assert_eq!(frames.counters().backend, "snapshot");
    cancel.stop();
    assert!(frames.next(t).is_err());
    Ok(())
}

#[test]
#[ignore = "requires cargo xtask prepare"]
fn streaming_keeps_the_latest_frame_and_stops_promptly() -> Result<()> {
    let (_temp, paths, device) = fake_device()?;
    let tools = paths.platform_tools();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build");
    let paths = Paths { root, ..paths };
    fs::write(
        tools.join("video.h264"),
        include_bytes!("fixtures/stripes.h264"),
    )?;
    let settings = Arc::new(Settings {
        capture: "video".into(),
        capture_max_dimension: 960,
        ..Settings::default()
    });
    let mut frames = Frames::new(&paths, device.clone(), &settings, [1578, 900], None)?;
    let mut prev = -1.;
    for _ in 0..4 {
        let (t, frame) = frames.next(prev)?;
        assert!(t > prev);
        assert_eq!([frame.w, frame.h], [960, 548]);
        prev = t;
        std::thread::sleep(Duration::from_millis(40));
    }
    let counts = frames.counters();
    assert_eq!(counts.backend, "video");
    assert!(counts.decoded > counts.used);
    let start = Instant::now();
    drop(frames);
    assert!(start.elapsed() < Duration::from_secs(2));
    Ok(())
}

#[test]
fn trace_roundtrip_with_duplicate_frames_and_inputs() -> Result<()> {
    let (_temp, paths, mut device) = fake_device()?;
    let frame = Frame::bgr(160, 90, vec![55; 160 * 90 * 3])?;
    let mut recorder = Recorder::new(&paths, &mut device, Arc::new(Settings::default()))?;
    let status = recorder.status();
    let t = now();
    for time in [t, t + 1.] {
        recorder.submit(
            serde_json::json!({"type":"frame","entry":1,"time":time}),
            Some(&frame),
        );
    }
    device.enter()?;
    recorder.close(None);
    let state = status.get();
    assert_eq!(state["saved"], true, "{state}");
    assert_eq!(state["frames_written"], 2);
    let path = paths.recordings().join(state["file"].as_str().unwrap());
    let mut recording = Recording::open(&path)?;
    assert_eq!(
        Settings::from_value(recording.manifest["settings"].clone())?,
        Settings::default()
    );
    let (_, one, a) = recording.read()?.unwrap();
    let (_, two, b) = recording.read()?.unwrap();
    assert!(one.equals(&frame) && two.equals(&frame));
    assert_eq!(a["image"], b["image"]);
    assert!(recording.read()?.is_none());
    Ok(())
}

#[test]
fn reads_a_recording_from_version_1_0_11() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/recording.zip");
    let mut old = Recording::open(&path)?;
    assert_eq!(
        Settings::from_value(old.manifest["settings"].clone())?,
        Settings::default()
    );
    let frame = Frame::bgr(160, 90, vec![55; 160 * 90 * 3])?;
    for _ in 0..2 {
        let (_, decoded, _) = old.read()?.unwrap();
        assert!(decoded.equals(&frame));
    }
    assert!(old.read()?.is_none());
    Ok(())
}

fn wait_for(file: &Path) -> Result<()> {
    let end = Instant::now() + Duration::from_secs(3);
    while !file.is_file() {
        anyhow::ensure!(Instant::now() < end, "Did not see {}", file.display());
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

#[test]
fn commands_do_not_wait_for_inherited_writers() -> Result<()> {
    let (_temp, paths, device) = fake_device()?;
    let tools = paths.platform_tools();
    let start = Instant::now();
    let result = device.run(&["command-with-descendant"], 2);
    let elapsed = start.elapsed();
    fs::write(tools.join("release"), [])?;
    wait_for(&tools.join("released"))?;
    assert_eq!(result?, vec![0x4a; 160_000]);
    assert!(elapsed < Duration::from_millis(1500), "{elapsed:?}");
    Ok(())
}

#[test]
#[ignore = "requires cargo xtask prepare"]
fn stopping_video_does_not_wait_for_inherited_writers() -> Result<()> {
    let (_temp, paths, device) = fake_device()?;
    let tools = paths.platform_tools();
    fs::write(tools.join("inherit"), [])?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build");
    let paths = Paths { root, ..paths };
    let settings = Arc::new(Settings {
        capture: "video".into(),
        ..Settings::default()
    });
    let frames = Frames::new(&paths, device, &settings, [1280, 720], None)?;
    wait_for(&tools.join("held"))?;
    let start = Instant::now();
    drop(frames);
    let elapsed = start.elapsed();
    fs::write(tools.join("release"), [])?;
    wait_for(&tools.join("released"))?;
    assert!(elapsed < Duration::from_millis(1500), "{elapsed:?}");
    Ok(())
}

#[test]
#[ignore = "requires cargo xtask prepare"]
fn resumed_video_interrupts_a_stalled_snapshot_and_retries_the_encoder_size() -> Result<()> {
    let (_temp, paths, device) = fake_device()?;
    let tools = paths.platform_tools();
    let paths = Paths {
        root: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build"),
        ..paths
    };
    fs::write(
        tools.join("video.h264"),
        include_bytes!("fixtures/stripes.h264"),
    )?;
    for name in ["unsupported-size", "late-video", "delay"] {
        fs::write(tools.join(name), [])?;
    }
    let settings = Arc::new(Settings {
        capture: "auto".into(),
        capture_max_dimension: 960,
        ..Settings::default()
    });
    let started = Instant::now();
    let initial = Frame::bgr(160, 90, vec![120; 160 * 90 * 3])?;
    let mut frames = Frames::new(
        &paths,
        device,
        &settings,
        [1578, 900],
        Some((now(), initial.clone())),
    )?;
    let (t, first) = frames.next(-1.)?;
    assert!(first.equals(&initial));
    assert_eq!(frames.counters().backend, "snapshot");
    let (stamp, video) = frames.next(t)?;
    assert!(t < stamp && started.elapsed() < Duration::from_secs(3));
    assert_eq!(frames.counters().backend, "video");
    assert_eq!(frames.counters().used, 2);
    assert_eq!([video.w, video.h], [960, 548]);
    let log = fs::read_to_string(tools.join("commands.log"))?;
    let mut encoders = log.lines().filter(|s| s.contains("screenrecord"));
    assert!(encoders.next().unwrap().contains("--size"));
    assert!(!encoders.next().unwrap().contains("--size"));
    assert_eq!(log.lines().filter(|s| s.contains("screencap")).count(), 1);
    Ok(())
}

#[test]
fn blocked_touch_never_repeats_a_gesture_using_the_shell() -> Result<()> {
    let (_temp, paths, device) = fake_device()?;
    let tools = paths.platform_tools();
    fs::write(tools.join("no-input"), [])?;
    let rect = Rect::from_region(1080, 720, [0., 0., 1., 1.]);
    for cancel in [false, true] {
        let mut touch = AndroidTouch::new(&paths, device.clone(), rect, "auto")?;
        let timer = cancel.then(|| {
            let stop = device.cancel.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(220));
                stop.stop();
            })
        });
        let start = Instant::now();
        let err = (0..100_000)
            .find_map(|_| {
                let result = touch.tap([0.75, 0.5], Some([1., 0.]));
                assert!(touch.supports_hold(), "Retried the same gesture with ADB");
                result.err()
            })
            .expect("Blocked touch must time out");
        if let Some(timer) = timer {
            timer.join().unwrap();
            assert!(err.is::<alyp_engine::cancel::Cancelled>(), "{err}");
            assert!(start.elapsed() < Duration::from_millis(950));
        } else {
            assert!(err.to_string().contains("timed out"), "{err}");
            assert!(start.elapsed() < Duration::from_secs(3));
        }
    }
    assert!(!fs::read_to_string(tools.join("commands.log"))?.contains("shell input"));
    Ok(())
}
