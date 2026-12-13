use crate::{copy, resources, run};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn visual_cpp() -> Result<PathBuf> {
    let vs = env::var_os("ProgramFiles(x86)").context("Visual Studio required")?;
    let output = Command::new(Path::new(&vs).join("Microsoft Visual Studio/Installer/vswhere.exe"))
        .args([
            "-latest",
            "-products",
            "*",
            "-requires",
            "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
            "-find",
            "VC/Redist/MSVC/*/x64/Microsoft.VC*.CRT/vcruntime140.dll",
            "-utf8",
        ])
        .output()?;
    let paths = String::from_utf8_lossy(&output.stdout);
    let dll = paths
        .lines()
        .map(Path::new)
        .filter(|path| path.is_file())
        .max()
        .context("Visual C++ x64 runtime not found")?;
    Ok(dll.parent().unwrap().to_path_buf())
}

fn assets(dest: &Path) -> Result<()> {
    copy("assets/touch.jar", dest.join("assets/touch.jar"))?;
    let menus = Path::new("assets/menus");
    let rules: Vec<Value> = serde_json::from_slice(&fs::read(menus.join("rules.json"))?)?;
    for file in rules.iter().filter_map(|row| row[0].as_str()).chain([
        "LICENSE",
        "ORIGIN.txt",
        "rules.json",
    ]) {
        ensure!(
            Path::new(file).file_name() == Some(file.as_ref()),
            "Invalid menu asset {file}"
        );
        let path = menus.join(file);
        copy(&path, dest.join(&path))?;
    }
    for file in ["entities", "objectives", "terrain"] {
        let mut files = vec![".onnx", ".json"];
        if cfg!(windows) {
            files.push("_bgr.onnx");
            if file == "terrain" {
                files.push("_dml.onnx");
            } else {
                files.extend(["_fp16.onnx", "_fp16_bgr.onnx"]);
            }
        }
        if file == "terrain" {
            files.push("_cpu.onnx");
        }
        for suffix in files {
            let path = format!("assets/models/{file}{suffix}");
            copy(&path, dest.join(&path))?;
        }
    }
    copy(
        "assets/models/SOURCES.md",
        dest.join("assets/models/SOURCES.md"),
    )
}

fn app_bundle(app: &Path) -> Result<()> {
    let contents = app.join("Contents");
    let resources = contents.join("Resources");
    let iconset = app.parent().unwrap().parent().unwrap().join("Alyp.iconset");
    fs::create_dir(&iconset)?;
    for size in [16, 32, 128, 256, 512] {
        for scale in [1, 2] {
            let pixels = (size * scale).to_string();
            let suffix = if scale == 2 { "@2x" } else { "" };
            let file = iconset.join(format!("icon_{size}x{size}{suffix}.png"));
            run(Command::new("sips")
                .args(["-z", &pixels, &pixels, "desktop/brand.png", "--out"])
                .arg(file))?;
        }
    }
    run(Command::new("iconutil")
        .args(["-c", "icns"])
        .arg(iconset)
        .arg("-o")
        .arg(resources.join("Alyp.icns")))?;
    fs::write(
        contents.join("Info.plist"),
        include_str!("../Info.plist").replace("{version}", env!("CARGO_PKG_VERSION")),
    )?;
    let sign = |path: &Path| {
        run(Command::new("codesign")
            .args(["--force", "--sign", "-"])
            .arg(path))
    };
    let frameworks = contents.join("Frameworks");
    fs::create_dir(&frameworks)?;
    for file in crate::video::libraries()
        .into_iter()
        .chain(["libonnxruntime.dylib"])
    {
        let path = frameworks.join(file);
        fs::rename(resources.join("runtime").join(file), &path)?;
        sign(&path)?;
    }
    let tools = resources.join("platform-tools");
    for path in [tools.join("adb"), tools.join("lib64/libc++.dylib")] {
        if !Command::new("codesign")
            .args(["--verify", "--strict"])
            .arg(&path)
            .output()?
            .status
            .success()
        {
            sign(&path)?;
        }
    }
    sign(&contents.join("MacOS/alyp-style"))?;
    sign(app)
}

pub fn layout(folder: &Path) -> (PathBuf, PathBuf) {
    if cfg!(windows) {
        let root = folder.join("Alyp");
        (root.clone(), root)
    } else {
        let root = folder.join("Alyp.app/Contents");
        (root.join("MacOS"), root.join("Resources"))
    }
}

pub fn assemble(path: &Path, target: &Path) -> Result<()> {
    let (binaries, data) = layout(path);
    for name in ["Alyp", "alyp-style"] {
        let file = format!("{name}{}", env::consts::EXE_SUFFIX);
        copy(target.join(&file), binaries.join(file))?;
    }
    resources(&data)?;
    assets(&data)?;
    crate::notices::write(&data.join("runtime/licenses"))?;
    if cfg!(windows) {
        let folder = visual_cpp()?;
        for file in [
            "msvcp140.dll",
            "msvcp140_1.dll",
            "vcruntime140.dll",
            "vcruntime140_1.dll",
        ] {
            copy(folder.join(file), binaries.join(file))?;
        }
    } else {
        app_bundle(&path.join("Alyp.app"))?;
    }
    Ok(())
}
