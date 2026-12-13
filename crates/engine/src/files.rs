use anyhow::{Result, ensure};
use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::Path;

pub fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let source = File::open(path)?;
    let metadata = source.metadata()?;
    ensure!(metadata.is_file(), "Choose a regular file");
    ensure!(metadata.len() <= limit, "This file is too large.");
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    source.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "This file is too large.");
    Ok(bytes)
}

pub fn atomic_write(path: &Path, write: impl FnOnce(&mut dyn Write) -> Result<()>) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::Builder::new()
        .prefix(".alyp-")
        .tempfile_in(parent)?;
    {
        let mut writer = BufWriter::new(tmp.as_file_mut());
        write(&mut writer)?;
        writer.flush()?;
    }
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

pub fn save(path: &Path, data: &[u8]) -> Result<()> {
    atomic_write(path, |out| Ok(out.write_all(data)?))
}

pub fn folder(path: &Path) -> Result<&Path> {
    fs::create_dir_all(path)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_exports_keep_the_original() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("export.csv");
        save(&file, b"old")?;
        assert!(
            atomic_write(&file, |w| {
                w.write_all(b"new")?;
                anyhow::bail!("disk full")
            })
            .is_err()
        );
        assert_eq!(read_limited(&file, 3)?, b"old");
        assert!(read_limited(&file, 2).is_err());
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }
}
