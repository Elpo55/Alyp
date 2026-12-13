use crate::desktop;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use std::{env, fs};
use wait_timeout::ChildExt;

struct Sandbox {
    data: tempfile::TempDir,
    app: PathBuf,
}

impl Sandbox {
    fn run(&self, exe: &Path, args: &[&str], request: &[u8]) -> Result<String> {
        let root = self.data.path();
        let mut input = tempfile::tempfile_in(root)?;
        let mut output = tempfile::tempfile_in(root)?;
        let mut error = tempfile::tempfile_in(root)?;
        input.write_all(request)?;
        input.rewind()?;
        let mut cmd = Command::new(exe);
        cmd.current_dir(root)
            .env_remove("ALYP_ADB")
            .env("ALYP_DATA", root)
            .env("ALYP_OFFLINE", "1")
            .args(args)
            .stdin(input)
            .stdout(output.try_clone()?)
            .stderr(error.try_clone()?);
        if cfg!(windows) {
            let system = PathBuf::from(env::var_os("SystemRoot").context("Missing SystemRoot")?);
            cmd.env("PATH", env::join_paths([system.join("System32"), system])?);
        } else if cfg!(target_os = "macos") {
            cmd.env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
                .env_remove("DYLD_LIBRARY_PATH")
                .env_remove("DYLD_FRAMEWORK_PATH")
                .env_remove("DYLD_FALLBACK_LIBRARY_PATH")
                .env_remove("DYLD_FALLBACK_FRAMEWORK_PATH");
        }
        let mut child = cmd.spawn()?;
        let Some(status) = child.wait_timeout(Duration::from_secs(120))? else {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Timed out while testing {args:?}");
        };
        let mut text = String::new();
        if !status.success() {
            error.rewind()?;
            error.read_to_string(&mut text)?;
            bail!("{} {args:?} failed ({status}) {text}", exe.display());
        }
        output.rewind()?;
        output.read_to_string(&mut text)?;
        Ok(text)
    }

    fn json(&self, args: &[&str]) -> Result<Value> {
        let text = self.run(&self.app, args, &[])?;
        serde_json::from_str(&text).with_context(|| format!("No valid response to {args:?}"))
    }

    fn service(&self) -> Result<()> {
        let requests =
            b"{\"cmd\":\"invalid\"}\n{\"cmd\":\"bots\"}\n{\"cmd\":\"inferenceDevices\"}\n";
        let output = self.run(&self.app, &["desktop-service"], requests)?;
        let replies = output
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<Vec<Value>, _>>()?;
        ensure!(
            replies.len() == 3 && replies[0]["error"].is_string() && replies[1]["ok"] == json!({}),
            "Desktop service did not recover from an invalid request"
        );
        let choices = replies[2]["ok"]
            .as_array()
            .context("Missing inference devices")?;
        ensure!(
            choices.contains(&json!("cpu")),
            "CPU inference is unavailable"
        );
        Ok(())
    }

    fn replay(&self) -> Result<()> {
        let temp = self.data.path();
        fs::copy(
            "desktop/tests/fixtures/training-controls.png",
            temp.join("training.png"),
        )?;
        let profile = r#"provider = "cpu"
threads = 2
confidence = 0.3
[pyla_styles]
Right = "movement = (JOYSTICK_RADIUS, 0)"
[[queue]]
brawler = "Colt"
style = "pyla:Right"
"#;
        fs::write(temp.join("test.toml"), profile)?;
        let screenshot = self.json(&[
            "replay",
            "training.png",
            "--config",
            "test.toml",
            "--output",
            "Annotated replay.mp4",
        ])?;
        ensure!(
            screenshot["decision"]["reason"] == "Right"
                && screenshot["simulated_controls"][0]["move"] == json!([1.0, 0.0]),
            "Imported playstyle returned unexpected controls"
        );
        let replay = self.json(&["replay", "Annotated replay.mp4", "--config", "test.toml"])?;
        ensure!(
            replay["frame"] == 0 && replay["provider"] == "CPUExecutionProvider",
            "The annotated video could not be replayed"
        );
        #[cfg(target_os = "macos")]
        {
            let report = self.json(&[
                "benchmark",
                "training.png",
                "--provider",
                "coreml",
                "--pan",
                "--frames",
                "12",
                "--warmup",
                "1",
                "--verify-terrain",
            ])?;
            ensure!(
                report["provider"] == "CoreMLExecutionProvider"
                    && report["battle_frames"].as_u64().unwrap_or_default() > 0
                    && report["frames_with_different_controls"] == 0,
                "Core ML replay failed: {report}"
            );
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn verify_mach_o(path: &Path) -> Result<()> {
    let output = Command::new("lipo").arg("-archs").arg(path).output()?;
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x86_64"
    };
    ensure!(
        output.status.success()
            && String::from_utf8_lossy(&output.stdout)
                .split_ascii_whitespace()
                .any(|name| name == arch),
        "Missing {arch} architecture in {}",
        path.display()
    );
    crate::run(
        Command::new("codesign")
            .args(["--verify", "--strict"])
            .arg(path),
    )
}

pub fn package(folder: &Path) -> Result<()> {
    let (bin, data) = desktop::layout(&folder.canonicalize()?);
    let licenses = data.join("runtime/licenses");
    ensure!(
        fs::read(licenses.join("t3-code.txt"))? == fs::read("desktop/ui/LICENSE")?,
        "Missing T3 Code notice"
    );
    let notices = fs::read_to_string(licenses.join("dependencies.txt"))?;
    for package in ["tauri", "monty", "react", "react-dom", "ort"] {
        ensure!(
            notices.lines().any(|line| line
                .split_once(' ')
                .is_some_and(|(name, _)| name == package)),
            "Missing {package} notice"
        );
    }
    let adb = data
        .join("platform-tools")
        .join(if cfg!(windows) { "adb.exe" } else { "adb" });
    let check = Sandbox {
        app: bin.join(if cfg!(windows) { "Alyp.exe" } else { "Alyp" }),
        data: tempfile::tempdir()?,
    };
    let libraries = if cfg!(target_os = "macos") {
        data.with_file_name("Frameworks")
    } else {
        data.join("runtime")
    };
    for file in crate::video::libraries() {
        let path = libraries.join(file);
        ensure!(path.is_file(), "Missing {file}");
        #[cfg(target_os = "macos")]
        verify_mach_o(&path)?;
    }
    #[cfg(target_os = "macos")]
    for path in [
        &check.app,
        &bin.join("alyp-style"),
        &libraries.join("libonnxruntime.dylib"),
        &adb,
        &data.join("platform-tools/lib64/libc++.dylib"),
    ] {
        verify_mach_o(path)?;
    }
    if cfg!(windows) {
        for file in [
            "msvcp140.dll",
            "msvcp140_1.dll",
            "vcruntime140.dll",
            "vcruntime140_1.dll",
            "runtime/libwinpthread-1.dll",
            "runtime/DirectML.dll",
            "runtime/onnxruntime.dll",
            "runtime/onnxruntime_providers_shared.dll",
            "runtime/cuda/onnxruntime.dll",
            "runtime/cuda/onnxruntime_providers_cuda.dll",
            "runtime/cuda/onnxruntime_providers_shared.dll",
            "platform-tools/AdbWinApi.dll",
            "platform-tools/AdbWinUsbApi.dll",
        ] {
            ensure!(data.join(file).is_file(), "Missing {file}");
        }
        check.json(&["probe", "cuda-cpu", "--quick"])?;
    }
    let version = check.run(&adb, &["version"], &[])?;
    ensure!(
        version.contains("Android Debug Bridge"),
        "Unexpected ADB version"
    );
    check.json(&["probe", "cpu", "--quick"])?;
    let report = check.json(&["doctor"])?;
    ensure!(
        report["version"] == env!("CARGO_PKG_VERSION") && report["engine"] == "rust",
        "Unexpected engine version"
    );
    for name in ["video", "playstyles", "touch", "ocr", "menus"] {
        let result = &report["components"][name];
        ensure!(*result == true, "Failed to verify {name}: {result}");
    }
    check.service()?;
    check.replay()?;
    println!("Verified ADB, runtime, models, desktop service, playstyles and video replay");
    Ok(())
}
