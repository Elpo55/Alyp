use anyhow::{Result, ensure};
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn adb(root: &Path) -> Result<PathBuf> {
    let program = root.join(format!("adb{}", std::env::consts::EXE_SUFFIX));
    if !program.is_file() {
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/engine/tests/fixtures/adb.rs");
        ensure!(
            Command::new("rustc")
                .arg("--edition=2024")
                .arg(source)
                .arg("-o")
                .arg(&program)
                .status()?
                .success(),
            "Could not build the ADB fixture"
        );
    }
    Ok(program)
}
