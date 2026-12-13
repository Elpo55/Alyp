mod common;

use alyp_engine::frame::Frame;
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdout, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use wait_timeout::ChildExt;

const DEVICE: &str = "emulator-5554";
const ALIAS: &str = "127.0.0.1:5555";

struct Desktop {
    process: Child,
    output: BufReader<ChildStdout>,
}

impl Desktop {
    fn new(root: &Path) -> Result<Self> {
        let adb = common::adb(root)?;
        let exe =
            std::env::var_os("ALYP_TEST_APP").unwrap_or_else(|| env!("CARGO_BIN_EXE_Alyp").into());
        let mut process = Command::new(exe)
            .arg("desktop-service")
            .env("ALYP_ADB", adb)
            .env("ALYP_DATA", root)
            .env("ALYP_OFFLINE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let output = BufReader::new(process.stdout.take().unwrap());
        Ok(Self { process, output })
    }

    fn send(&mut self, req: Value) -> Result<Value> {
        let input = self.process.stdin.as_mut().unwrap();
        writeln!(input, "{req}")?;
        input.flush()?;
        let mut line = String::new();
        ensure!(
            self.output.read_line(&mut line)? > 0,
            "Desktop service closed unexpectedly"
        );
        let mut response: Value = serde_json::from_str(&line)?;
        if let Some(message) = response["error"].as_str() {
            bail!("{message}");
        }
        Ok(response["ok"].take())
    }

    fn wait(&mut self, condition: impl Fn(&Value) -> bool) -> Result<Value> {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            let value = self.send(json!({"cmd":"state"}))?;
            if condition(&value) {
                return Ok(value);
            }
            ensure!(
                value["failed"] != true && Instant::now() < end,
                "Unexpected session state: {value}"
            );
            thread::sleep(Duration::from_millis(70));
        }
    }

    fn start(&mut self, profile: &str) -> Result<Value> {
        self.send(json!({"cmd":"start","profile":profile,"serial":DEVICE}))
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        self.process.stdin.take();
        let _ = self.process.wait();
    }
}

#[test]
fn closing_the_diagnostic_stops_pending_android_commands() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let adb = common::adb(root)?;
    let exe =
        std::env::var_os("ALYP_TEST_APP").unwrap_or_else(|| env!("CARGO_BIN_EXE_Alyp").into());
    let report = root.join("benchmark.json");
    for (flag, marker) in [("slow-discovery", "discovering"), ("delay", "capturing")] {
        fs::write(root.join(flag), [])?;
        let mut job = Command::new(&exe)
            .args(["device-benchmark", "--pipe"])
            .env("ALYP_DATA", root)
            .env("ALYP_ADB", &adb)
            .env("ALYP_OFFLINE", "1")
            .stdin(Stdio::piped())
            .stdout(fs::File::create(&report)?)
            .spawn()?;
        let request =
            json!({"serial":DEVICE,"profile":"capture='snapshot'\n[[queue]]\nbrawler='Bull'"});
        writeln!(job.stdin.as_mut().unwrap(), "{request}")?;
        let marker = root.join(marker);
        let deadline = Instant::now() + Duration::from_secs(8);
        while !marker.is_file() && job.try_wait()?.is_none() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        job.stdin.take();
        if job.wait_timeout(Duration::from_secs(3))?.is_none() {
            let _ = job.kill();
            let _ = job.wait();
            bail!("The diagnostic did not cancel during {flag}");
        }
        let reply: Value = serde_json::from_slice(&fs::read(&report)?)?;
        ensure!(
            marker.is_file()
                && reply["error"]
                    .as_str()
                    .is_some_and(|s| s.contains("Cancelled")),
            "{flag} returned {reply}"
        );
        fs::remove_file(root.join(flag))?;
    }
    let log = fs::read_to_string(root.join("commands.log"))?;
    assert!(!log.contains("shell input") && !log.contains("push "));
    dir.close()?;
    Ok(())
}

#[test]
fn suspended_session_and_second_desktop_share_one_device() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::write(root.join("background"), [])?;
    let mut owner = Desktop::new(root)?;
    let mut client = Desktop::new(root)?;
    let ready = owner.send(json!({"cmd":"state","serial":DEVICE}))?;
    assert_eq!(ready["active"], false);
    assert_eq!(ready["state"], "Ready");
    let start = owner.start("[[queue]]\nbrawler='Shelly'\ntrophies=1000")?;
    assert_eq!(start["active"], true);
    assert!(owner.start("").is_err());
    let state = owner.wait(|s| s["phase"] == "waiting-game")?;
    assert_eq!(state["queue"][0]["matches"], 0);
    assert_eq!(state["queue"][0]["trophies"], 1000);
    assert!(owner.send(json!({"cmd":"completedSession"}))?.is_null());
    let external = client.send(json!({"cmd":"state","serial":ALIAS}))?;
    assert_eq!(external["queue_revision"], start["queue_revision"]);
    assert_eq!(external["queue"], start["queue"]);
    client.send(json!({"cmd":"pause","enabled":true}))?;
    owner.wait(|s| s["state"] == "Paused")?;
    owner.send(json!({"cmd":"pause","enabled":false}))?;
    owner.wait(|s| s["state"] == "Brawl Stars is in the background")?;
    let poll = client
        .send(json!({"cmd":"state","queue_revision":external["queue_revision"],"preview":true}))?;
    assert!(poll.get("queue").is_none());
    assert!(
        owner
            .send(json!({"cmd":"state","queue_revision":"bad"}))
            .is_err()
    );
    assert!(
        owner
            .send(json!({"cmd":"state","preview":true,"cursor":"bad"}))
            .is_err()
    );
    assert!(
        owner
            .send(json!({"cmd":"confirmSelection","id":"bad"}))
            .is_err()
    );
    drop(client);
    assert_eq!(owner.send(json!({"cmd":"state"}))?["active"], true);
    owner.send(json!({"cmd":"stop"}))?;
    let ended = owner.wait(|s| s["active"] == false)?;
    assert_eq!(ended["failed"], false);
    assert_eq!(ended["state"], "Session ended");
    let done = owner.send(json!({"cmd":"completedSession"}))?;
    assert_eq!(done["serial"], DEVICE);
    assert_eq!(done["status"]["state"], "Session ended");
    assert_eq!(owner.send(json!({"cmd":"events"}))?[0][4], "Session ended");
    assert!(
        !root.join("commands.log").exists()
            || !fs::read_to_string(root.join("commands.log"))?.contains("shell input")
    );
    assert!(
        root.join("history/sessions").read_dir()?.all(|f| !f
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".json"))
    );
    Ok(())
}

#[test]
fn losing_the_desktop_releases_the_device_and_interrupts_capture() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let mut owner = Desktop::new(root)?;
    let mut replacement = Desktop::new(root)?;
    fs::write(root.join("delay"), [])?;
    owner.start("capture='snapshot'")?;
    owner.wait(|_| {
        fs::read_to_string(root.join("commands.log")).is_ok_and(|log| log.contains("screencap"))
    })?;
    let sessions = root.join("history/sessions");
    let has_owner = || -> Result<bool> {
        Ok(sessions
            .read_dir()?
            .flatten()
            .any(|p| p.path().extension().is_some_and(|s| s == "json")))
    };
    assert!(has_owner()?);
    owner.process.kill()?;
    owner.process.wait()?;
    let started = Instant::now();
    while has_owner()? {
        ensure!(
            started.elapsed() < Duration::from_secs(5),
            "Orphaned session"
        );
        thread::sleep(Duration::from_millis(40));
    }
    fs::write(root.join("background"), [])?;
    assert_eq!(replacement.start("")?["active"], true);
    replacement.wait(|s| s["phase"] == "waiting-game")?;
    replacement.send(json!({"cmd": "stop"}))?;
    replacement.wait(|s| s["active"] == false)?;
    Ok(())
}

#[test]
fn rotation_timeout_and_interrupted_capture() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let mut app = Desktop::new(root)?;
    Frame::bgr(180, 320, vec![42; 180 * 320 * 3])?.save(&root.join("screen.png"))?;
    app.start("minutes=0.035")?;
    app.wait(|s| s["state"] == "Rotate the device to landscape")?;
    let timed = app.wait(|s| s["active"] == false)?;
    assert_eq!(timed["phase"], "time-limit");
    assert_eq!(timed["failed"], false);
    fs::write(root.join("delay"), [])?;
    app.start("")?;
    app.wait(|s| s["state"] == "Checking Android display")?;
    let now = Instant::now();
    app.send(json!({"cmd":"pause","enabled":true}))?;
    app.wait(|s| s["state"] == "Paused")?;
    app.send(json!({"cmd":"stop"}))?;
    app.wait(|s| s["active"] == false)?;
    assert!(now.elapsed() < Duration::from_secs(3));
    Ok(())
}

#[test]
#[ignore = "requires local inference runtime and models"]
fn pause_interrupts_touch_setup_and_resume_retries() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let mut app = Desktop::new(root)?;
    Frame::bgr(640, 360, vec![96; 640 * 360 * 3])?.save(&root.join("screen.png"))?;
    fs::write(root.join("slow-push"), [])?;
    app.start("capture='snapshot'\nprovider='cpu'\ninput='bridge'")?;
    app.wait(|_| root.join("pushing").exists())?;
    let sent = Instant::now();
    app.send(json!({"cmd":"pause", "enabled":true}))?;
    app.wait(|s| s["state"] == "Paused")?;
    assert!(
        sent.elapsed() < Duration::from_secs(2),
        "{:?}",
        sent.elapsed()
    );
    assert!(!fs::read_to_string(root.join("commands.log"))?.contains("app_process"));
    fs::remove_file(root.join("slow-push"))?;
    app.send(json!({"cmd":"pause", "enabled":false}))?;
    app.wait(|s| s["frame_live"] == true)?;
    app.send(json!({"cmd":"stop"}))?;
    app.wait(|s| s["active"] == false)?;
    let log = fs::read_to_string(root.join("commands.log"))?;
    assert_eq!(log.matches(" push ").count(), 2);
    assert!(log.contains("reset"));
    Ok(())
}

#[test]
#[ignore = "requires local inference runtime and models"]
fn first_frame_reconnect_preview_and_recording() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let mut app = Desktop::new(root)?;
    Frame::bgr(640, 360, vec![128; 640 * 360 * 3])?.save(&root.join("screen.png"))?;
    let start =
        app.start("capture='snapshot'\nprovider='cpu'\nrecord_trace=true\nreconnect_seconds=8")?;
    app.wait(|s| s["frame_id"].as_u64().unwrap() > 0)?;
    let frame = app.send(json!({
        "cmd": "state",
        "preview": true,
        "cursor": null,
        "queue_revision": start["queue_revision"]
    }))?;
    assert!(frame.get("queue").is_none());
    assert!(frame["image"].as_str().unwrap().starts_with("/9j/"));
    assert_eq!(frame["timings"]["capture_size"], json!([640, 360]));
    fs::write(root.join("offline"), [])?;
    app.wait(|s| s["state"] == "Waiting for the selected Android device")?;
    fs::remove_file(root.join("offline"))?;
    app.wait(|s| s["frame_live"] == true && s["frame_id"].as_u64() > frame["frame_id"].as_u64())?;
    app.send(json!({"cmd":"pause","enabled":true}))?;
    app.wait(|s| s["state"] == "Paused")?;
    let prior = app.send(json!({"cmd":"state","preview":true,"cursor":null}))?;
    let same = app.send(json!({"cmd":"state","preview":true,"cursor":prior["preview_cursor"]}))?;
    assert!(same.get("image").is_none());
    assert_eq!(prior["frame_live"], false);
    app.send(json!({"cmd":"stop"}))?;
    app.wait(|s| s["active"] == false)?;
    let done = app.send(json!({"cmd":"completedSession"}))?;
    let status = &done["status"];
    assert_eq!(status["failed"], false);
    assert!(
        status["image"] == prior["image"],
        "The last preview changed at shutdown"
    );
    assert_eq!(status["queue"], start["queue"]);
    let latest = app.send(json!({
        "cmd": "state",
        "preview": true,
        "queue_revision": status["queue_revision"],
        "cursor": status["preview_cursor"]
    }))?;
    assert_eq!(latest["active"], false);
    assert!(latest.get("queue").is_none());
    assert!(latest.get("image").is_none());
    assert_eq!(status["recording"]["saved"], true);
    assert!(status["recording"]["frames_written"].as_u64().unwrap() > 0);
    Ok(())
}
