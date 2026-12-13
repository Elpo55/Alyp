use crate::{frame::Frame, paths::Paths, runtime::Runtime};
use anyhow::Result;
use std::path::{Path, PathBuf};

pub fn source() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
}

pub fn training() -> Result<Frame> {
    Frame::read(&source().join("desktop/tests/fixtures/training-controls.png"))
}

pub fn resources() -> Paths {
    let path = std::env::var_os("ALYP_TEST_RUNTIME")
        .map(PathBuf::from)
        .unwrap_or_else(|| source().join("build/runtime"));
    Paths::isolated(path.parent().unwrap())
}

pub fn runtime() -> Result<Runtime> {
    Runtime::load(&resources(), false)
}

pub fn test_directml() -> bool {
    cfg!(windows) && std::env::var_os("ALYP_TEST_DML").is_some()
}
