mod archive;
mod desktop;
mod notices;
mod sources;
mod verify;
mod video;

use anyhow::{Context, Result, bail, ensure};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, ffi::OsString};

fn run(command: &mut Command) -> Result<()> {
    let status = command
        .status()
        .with_context(|| format!("Could not start {command:?}"))?;
    ensure!(status.success(), "{command:?} failed with {status}");
    Ok(())
}

fn copy(source: impl AsRef<Path>, target: impl AsRef<Path>) -> Result<()> {
    let (source, target) = (source.as_ref(), target.as_ref());
    fs::create_dir_all(target.parent().context("Missing target directory")?)?;
    ensure!(
        fs::copy(source, target).with_context(|| format!("Cannot copy {}", source.display()))? > 0,
        "Empty file at {}",
        source.display()
    );
    Ok(())
}

fn resources(root: &Path) -> Result<()> {
    sources::android(root)?;
    let dir = root.join("runtime");
    sources::runtime(&dir)?;
    video::install(&dir)
}

fn cargo() -> Result<Command> {
    let mut cargo = Command::new(env!("CARGO"));
    if cfg!(windows) {
        let root = env::current_dir()?;
        let mut paths = vec![root.join("build/asm/ucrt64/bin")];
        paths.extend(env::split_paths(&env::var_os("PATH").unwrap_or_default()));
        cargo.env("PATH", env::join_paths(paths)?);
        cargo.env(
            "CMAKE_TOOLCHAIN_FILE_x86_64_pc_windows_msvc",
            root.join("tools/bundle/windows.cmake"),
        );
        cargo.env("LIBCLANG_PATH", root.join("build/llvm/clang/native"));
    }
    if cfg!(target_os = "macos") {
        cargo.env("MACOSX_DEPLOYMENT_TARGET", "15.0");
    }
    Ok(cargo)
}

fn npm(script: &str) -> Result<()> {
    let exe = if cfg!(windows) { "npm.cmd" } else { "npm" };
    run(Command::new(exe).args(["run", script, "--prefix", "desktop"]))
}

fn frontend() -> Result<()> {
    let package: serde_json::Value = serde_json::from_slice(&fs::read("desktop/package.json")?)?;
    ensure!(
        package["version"] == env!("CARGO_PKG_VERSION"),
        "Desktop version differs from engine"
    );
    npm("build")
}

fn toolchain() -> Result<()> {
    if cfg!(windows) {
        sources::clang()?;
        video::prepare_assembler()?;
    }
    Ok(())
}

fn prepare() -> Result<()> {
    toolchain()?;
    resources(Path::new("build"))
}

fn develop(args: impl Iterator<Item = OsString>) -> Result<()> {
    prepare()?;
    frontend()?;
    run(cargo()?.args(["build", "--locked", "-p", "alyp-style"]))?;
    run(cargo()?
        .args(["run", "--locked", "-p", "alyp", "--"])
        .args(args))
}

fn test(directml: bool) -> Result<()> {
    ensure!(cfg!(windows) || !directml, "DirectML tests require Windows");
    prepare()?;
    frontend()?;
    npm("test")?;
    run(cargo()?.args(["fmt", "--all", "--", "--check"]))?;
    run(cargo()?.args([
        "clippy",
        "--locked",
        "--workspace",
        "--all-targets",
        "--all-features",
        "--",
        "-D",
        "warnings",
    ]))?;
    run(cargo()?.args(["build", "--locked", "-p", "alyp-style"]))?;
    let mut check = cargo()?;
    check
        .env_remove("ALYP_ADB")
        .env_remove("ALYP_TEST_APP")
        .env_remove("ALYP_TEST_RUNTIME");
    if directml {
        check.env("ALYP_TEST_DML", "1");
    } else {
        check.env_remove("ALYP_TEST_DML");
    }
    run(check.args([
        "test",
        "--locked",
        "--workspace",
        "--all-features",
        "--",
        "--include-ignored",
        "--test-threads=2",
    ]))
}

fn build_desktop(target: &Path) -> Result<()> {
    let mut flags = Vec::new();
    if let Some(home) = env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| env::home_dir().map(|dir| dir.join(".cargo")))
    {
        flags.push(format!("--remap-path-prefix={}=cargo", home.display()));
    }
    flags.push(format!(
        "--remap-path-prefix={}=.",
        env::current_dir()?.display()
    ));
    flags.push(format!("--remap-path-prefix={}=build", target.display()));
    run(cargo()?
        .args([
            "build",
            "--release",
            "--locked",
            "-p",
            "alyp",
            "-p",
            "alyp-style",
            "--config",
        ])
        .arg(format!(
            "build.rustflags={}",
            serde_json::to_string(&flags)?
        )))
}

fn package(destination: Option<PathBuf>) -> Result<()> {
    ensure!(
        cfg!(any(windows, target_os = "macos")),
        "Packages are built on Windows x64 or macOS."
    );
    let name = if cfg!(windows) {
        "windows-x64"
    } else if cfg!(target_arch = "aarch64") {
        "macos-arm64"
    } else {
        "macos-x86_64"
    };
    let zip = destination.unwrap_or_else(|| PathBuf::from(format!("dist/Alyp-{name}.zip")));
    ensure!(
        zip.extension().is_some_and(|ext| ext == "zip"),
        "Expected a ZIP destination"
    );
    let parent = zip
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let checkout = tempfile::Builder::new()
        .prefix("package-")
        .tempdir_in(parent.canonicalize()?)?;
    let staging = checkout.path().join("stage");
    let packed = checkout.path().join("Alyp.zip");
    let extracted = checkout.path().join("extracted");
    toolchain()?;
    frontend()?;
    let target = env::current_exe()?
        .parent()
        .context("Missing target directory")?
        .to_owned();
    build_desktop(&target)?;
    desktop::assemble(&staging, &target)?;
    archive::pack(&staging, &packed, &extracted)?;
    verify::package(&extracted)?;
    let hash = sources::digest(fs::File::open(&packed)?)?;
    fs::rename(packed, &zip)?;
    println!("{}  {}", hash, zip.display());
    Ok(())
}

fn main() -> Result<()> {
    env::set_current_dir(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap(),
    )?;
    ensure!(
        cfg!(any(
            all(any(windows, target_os = "linux"), target_arch = "x86_64"),
            target_os = "macos"
        )),
        "Use Windows x64, macOS or Linux x64."
    );
    fs::create_dir_all("build")?;
    let mut args = env::args_os().skip(1);
    match args.next().as_deref().and_then(|v| v.to_str()) {
        Some("prepare") => prepare(),
        Some("dev") => develop(args),
        Some("test") => {
            let option = args.next();
            ensure!(
                option.as_ref().is_none_or(|v| v == "--dml") && args.next().is_none(),
                "Usage: cargo xtask test [--dml]"
            );
            test(option.is_some())
        }
        Some("package") => package(args.next().map(PathBuf::from)),
        Some("verify") if !cfg!(target_os = "linux") => verify::package(Path::new(
            &args
                .next()
                .context("Expected an extracted package folder")?,
        )),
        _ => bail!(
            "Usage: cargo xtask prepare | dev | test [--dml] | package [path.zip] | verify <folder>"
        ),
    }
}
