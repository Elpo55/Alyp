use crate::{
    copy, run,
    sources::{checksum, digest, fetch},
};
use anyhow::{Context, Result, ensure};
use std::env;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;

fn msys() -> PathBuf {
    env::var_os("MSYS2_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:/msys64"))
}

pub fn prepare_assembler() -> Result<()> {
    let dir = Path::new("build/asm");
    fs::create_dir_all(dir)?;
    let bin = dir.join("ucrt64/bin");
    let zlib = msys().join("ucrt64/bin/zlib1.dll");
    ensure!(
        zlib.is_file(),
        "Install MSYS2 with mingw-w64-ucrt-x86_64-zlib or set MSYS2_ROOT."
    );
    run(Command::new("tar")
        .arg("-xf")
        .arg(fetch("nasm")?)
        .arg("-C")
        .arg(dir)
        .arg("ucrt64/bin/nasm.exe"))?;
    copy(zlib, bin.join("zlib1.dll"))
}

fn build(cache: &Path) -> Result<()> {
    let work = tempfile::Builder::new()
        .prefix("media-")
        .tempdir_in("build")?;
    let dir = work.path();
    let src = dir.join("ffmpeg-8.1.4");
    let jobs = std::thread::available_parallelism().map_or(2, |n| n.get().min(12));
    let source = fetch("ffmpeg")?;
    run(Command::new("tar")
        .arg("-xf")
        .arg(source)
        .arg("-C")
        .arg(dir))?;
    copy("tools/media.sh", dir.join("media.sh"))?;
    let mut command = if cfg!(windows) {
        let msys = msys();
        ensure!(
            msys.join("ucrt64/bin/gcc.exe").is_file(),
            "Install MSYS2 with mingw-w64-ucrt-x86_64-gcc or set MSYS2_ROOT."
        );
        for tool in ["make", "diffutils"] {
            run(Command::new("tar")
                .arg("-xf")
                .arg(fetch(tool)?)
                .arg("-C")
                .arg(dir)
                .arg("usr/bin"))?;
        }
        let mut shell = Command::new(msys.join("usr/bin/bash.exe"));
        shell
            .env("MSYSTEM", "UCRT64")
            .arg("-c")
            .arg(
                r#"export PATH="$PWD/../usr/bin:$PWD/../../asm/ucrt64/bin:/ucrt64/bin:/usr/bin"
exec bash ../media.sh "$1""#,
            )
            .arg("build-media");
        shell
    } else {
        let mut shell = Command::new("bash");
        shell.arg("../media.sh");
        shell
    };
    command
        .env("LC_ALL", "C")
        .current_dir(&src)
        .arg(jobs.to_string());
    let log = File::create("build/ffmpeg.log")?;
    println!("Building FFmpeg");
    run(command.stderr(log.try_clone()?).stdout(log)).context("See build/ffmpeg.log")?;
    let dest = dir.join("runtime");
    for lib in libraries() {
        let folder = if cfg!(windows) { "out/bin" } else { "out/lib" };
        copy(dir.join(folder).join(lib), dest.join(lib))?;
    }
    let notices = dest.join("licenses");
    if cfg!(windows) {
        copy(
            msys().join("ucrt64/bin/libwinpthread-1.dll"),
            dest.join("libwinpthread-1.dll"),
        )?;
        copy(
            msys().join("ucrt64/share/licenses/libwinpthread/COPYING"),
            notices.join("libwinpthread.txt"),
        )?;
    }
    copy("tools/media.sh", notices.join("media.sh"))?;
    copy(
        src.join("COPYING.LGPLv2.1"),
        notices.join("FFmpeg-LGPL.txt"),
    )?;
    fs::rename(dest, cache)?;
    Ok(())
}

pub fn libraries() -> [&'static str; 4] {
    if cfg!(windows) {
        [
            "avutil-60.dll",
            "avcodec-62.dll",
            "avformat-62.dll",
            "swscale-9.dll",
        ]
    } else if cfg!(target_os = "linux") {
        [
            "libavutil.so.60",
            "libavcodec.so.62",
            "libavformat.so.62",
            "libswscale.so.9",
        ]
    } else {
        [
            "libavutil.60.dylib",
            "libavcodec.62.dylib",
            "libavformat.62.dylib",
            "libswscale.9.dylib",
        ]
    }
}

pub fn install(dir: &Path) -> Result<()> {
    let mut key = String::from(include_str!("../../media.sh"));
    key.push_str(checksum("ffmpeg"));
    if cfg!(windows) {
        for id in ["make", "diffutils", "nasm"] {
            key.push_str(checksum(id));
        }
    }
    let cache = PathBuf::from(format!(
        "build/media-{}-{}-{}",
        env::consts::OS,
        env::consts::ARCH,
        &digest(key.as_bytes())?[..16]
    ));
    if !cache.is_dir() {
        build(&cache)?;
    }
    let mut files = Vec::from(libraries());
    files.extend(["licenses/media.sh", "licenses/FFmpeg-LGPL.txt"]);
    if cfg!(windows) {
        files.extend(["libwinpthread-1.dll", "licenses/libwinpthread.txt"]);
    }
    for file in files {
        copy(cache.join(file), dir.join(file))?;
    }
    Ok(())
}
