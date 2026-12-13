use crate::{copy, run};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{File, create_dir_all};
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use tempfile::NamedTempFile;
use zip::ZipArchive;

#[derive(Deserialize)]
struct Source {
    url: String,
    sha256: String,
}

static SOURCES: LazyLock<BTreeMap<String, Source>> = LazyLock::new(|| {
    toml::from_str(include_str!("../sources.toml")).expect("Invalid source manifest")
});

pub fn digest(reader: impl io::Read) -> Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut BufReader::with_capacity(256 * 1024, reader), &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

pub fn fetch(id: &str) -> Result<PathBuf> {
    let source = &SOURCES[id];
    let dir = Path::new("build/packages");
    let file = source
        .url
        .rsplit('/')
        .next()
        .context("Missing archive name")?;
    let path = dir.join(file);
    if path.is_file() && digest(File::open(&path)?)? == source.sha256 {
        return Ok(path);
    }
    create_dir_all(dir)?;
    let temp = NamedTempFile::new_in(dir)?;
    println!("Downloading {file}");
    run(Command::new("curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--retry",
            "3",
            "--connect-timeout",
            "20",
            "--max-time",
            "900",
            "-o",
        ])
        .arg(temp.path())
        .arg(&source.url))?;
    ensure!(
        digest(File::open(temp.path())?)? == source.sha256,
        "Checksum mismatch for {file}"
    );
    temp.persist(&path)?;
    Ok(path)
}

pub fn checksum(id: &str) -> &str {
    &SOURCES[id].sha256
}

pub fn unpack(archive: &str, items: &[(&str, PathBuf)]) -> Result<()> {
    let mut zip = ZipArchive::new(BufReader::new(File::open(fetch(archive)?)?))?;
    for (name, target) in items {
        let mut entry = zip
            .by_name(name)
            .with_context(|| format!("Missing {name} in {archive}"))?;
        let dir = target.parent().context("Missing target directory")?;
        create_dir_all(dir)?;
        if target.is_file() && entry.size() == target.metadata()?.len() {
            if digest(&mut entry)? == digest(File::open(target)?)? {
                continue;
            }
            drop(entry);
            entry = zip.by_name(name)?;
        }
        let mut output = NamedTempFile::new_in(dir)?;
        ensure!(
            io::copy(&mut entry, &mut output)? == entry.size(),
            "Incomplete {name}"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            output
                .as_file()
                .set_permissions(std::fs::Permissions::from_mode(0o644))?;
        }
        output.persist(target)?;
    }
    Ok(())
}

pub fn clang() -> Result<()> {
    unpack(
        "clang",
        &[(
            "libclang-18.1.1.data/platlib/clang/native/libclang.dll",
            "build/llvm/clang/native/libclang.dll".into(),
        )],
    )
}

pub fn android(root: &Path) -> Result<()> {
    let dir = root.join("platform-tools");
    let notice = ("platform-tools/NOTICE.txt", dir.join("NOTICE.txt"));
    if cfg!(windows) {
        unpack(
            "adb_win",
            &[
                notice,
                ("platform-tools/adb.exe", dir.join("adb.exe")),
                ("platform-tools/AdbWinApi.dll", dir.join("AdbWinApi.dll")),
                (
                    "platform-tools/AdbWinUsbApi.dll",
                    dir.join("AdbWinUsbApi.dll"),
                ),
            ],
        )?;
    } else {
        let (archive, lib) = if cfg!(target_os = "linux") {
            ("adb_linux", "lib64/libc++.so")
        } else {
            ("adb_mac", "lib64/libc++.dylib")
        };
        unpack(
            archive,
            &[
                notice,
                ("platform-tools/adb", dir.join("adb")),
                (&format!("platform-tools/{lib}"), dir.join(lib)),
            ],
        )?;
        run(Command::new("chmod").arg("755").arg(dir.join("adb")))?;
    }
    Ok(())
}

pub fn runtime(dir: &Path) -> Result<()> {
    let notices = dir.join("licenses");
    let mut ort = vec![
        ("onnxruntime/LICENSE", notices.join("onnxruntime.txt")),
        (
            "onnxruntime/ThirdPartyNotices.txt",
            notices.join("onnxruntime-notices.txt"),
        ),
        (
            "onnxruntime/Privacy.md",
            notices.join("onnxruntime-privacy.md"),
        ),
    ];
    if cfg!(windows) {
        ort.extend_from_slice(&[
            ("onnxruntime/capi/DirectML.dll", dir.join("DirectML.dll")),
            (
                "onnxruntime/capi/onnxruntime.dll",
                dir.join("onnxruntime.dll"),
            ),
            (
                "onnxruntime/capi/onnxruntime_providers_shared.dll",
                dir.join("onnxruntime_providers_shared.dll"),
            ),
        ]);
        unpack("directml", &ort)?;
        let gpu = dir.join("cuda");
        unpack(
            "cuda",
            &[
                (
                    "onnxruntime/capi/onnxruntime.dll",
                    gpu.join("onnxruntime.dll"),
                ),
                (
                    "onnxruntime/capi/onnxruntime_providers_shared.dll",
                    gpu.join("onnxruntime_providers_shared.dll"),
                ),
                (
                    "onnxruntime/capi/onnxruntime_providers_cuda.dll",
                    gpu.join("onnxruntime_providers_cuda.dll"),
                ),
            ],
        )?;
    } else if cfg!(target_os = "linux") {
        ort.extend_from_slice(&[
            (
                "onnxruntime/capi/libonnxruntime.so.1.24.4",
                dir.join("libonnxruntime.so"),
            ),
            (
                "onnxruntime/capi/libonnxruntime_providers_shared.so",
                dir.join("libonnxruntime_providers_shared.so"),
            ),
        ]);
        unpack("ort_linux", &ort)?;
    } else {
        let (archive, binary) = if cfg!(target_arch = "aarch64") {
            ("ort_arm", "onnxruntime/capi/libonnxruntime.1.30.0.dylib")
        } else {
            ("ort_intel", "onnxruntime/capi/libonnxruntime.1.23.2.dylib")
        };
        ort.push((binary, dir.join("libonnxruntime.dylib")));
        unpack(archive, &ort)?;
    }
    unpack(
        "rapidocr",
        &[
            (
                "rapidocr_onnxruntime/models/ch_PP-OCRv4_det_infer.onnx",
                dir.join("ch_PP-OCRv4_det_infer.onnx"),
            ),
            (
                "rapidocr_onnxruntime/models/ch_PP-OCRv4_rec_infer.onnx",
                dir.join("ch_PP-OCRv4_rec_infer.onnx"),
            ),
        ],
    )?;
    copy("tools/bundle/NOTICE.txt", notices.join("Alyp.txt"))?;
    copy(
        "tools/bundle/libjpeg-turbo.md",
        notices.join("libjpeg-turbo.md"),
    )?;
    copy(
        "tools/bundle/Apache-2.0.txt",
        notices.join("Apache-2.0.txt"),
    )
}
