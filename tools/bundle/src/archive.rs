use crate::{run, sources::digest};
use anyhow::{Result, ensure};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::process::Command;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

fn files(base: &Path, folder: &Path, out: &mut BTreeMap<String, PathBuf>) -> Result<()> {
    for item in fs::read_dir(folder)? {
        let item = item?;
        let path = item.path();
        let kind = item.file_type()?;
        if kind.is_dir() {
            files(base, &path, out)?;
        } else {
            ensure!(kind.is_file(), "Unexpected bundle entry {}", path.display());
            let name = path
                .strip_prefix(base)?
                .to_string_lossy()
                .replace('\\', "/");
            out.insert(name, path);
        }
    }
    Ok(())
}

pub fn pack(root: &Path, zip: &Path, extracted: &Path) -> Result<()> {
    let mut entries = BTreeMap::new();
    files(root, root, &mut entries)?;
    if cfg!(windows) {
        let writer = BufWriter::with_capacity(256 * 1024, File::create(zip)?);
        let mut archive = ZipWriter::new(writer);
        let options = SimpleFileOptions::default().compression_level(Some(9));
        for (name, file) in &entries {
            archive.start_file(name, options)?;
            io::copy(&mut BufReader::new(File::open(file)?), &mut archive)?;
        }
        let mut output = archive.finish()?;
        io::Write::flush(&mut output)?;
        let mut archive = ZipArchive::new(BufReader::new(File::open(zip)?))?;
        ensure!(archive.len() == entries.len(), "Unexpected archive entries");
        archive.extract(extracted)?;
    } else {
        run(Command::new("ditto")
            .args(["-c", "-k", "--keepParent"])
            .arg(root.join("Alyp.app"))
            .arg(zip))?;
        run(Command::new("ditto")
            .args(["-x", "-k"])
            .arg(zip)
            .arg(extracted))?;
        run(Command::new("codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(extracted.join("Alyp.app")))?;
    }
    for (name, path) in entries {
        let expected = digest(File::open(path)?)?;
        ensure!(
            digest(File::open(extracted.join(&name))?)? == expected,
            "Corrupt ZIP entry {name}"
        );
    }
    Ok(())
}
