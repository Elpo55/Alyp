use anyhow::{Context, Result};
use cargo_metadata::{DependencyKind, MetadataCommand};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::io::{BufWriter, Write};
use std::path::Path;

#[derive(Default)]
struct Notices {
    packages: BTreeMap<String, String>,
    texts: BTreeMap<String, BTreeSet<String>>,
}

impl Notices {
    fn add(&mut self, package: String, license: &str, dir: &Path) -> Result<()> {
        self.packages.insert(package.clone(), license.to_owned());
        for entry in fs::read_dir(dir).with_context(|| format!("Cannot read {}", dir.display()))? {
            let path = entry?.path();
            let name = path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_ascii_lowercase();
            if ![
                "license",
                "licence",
                "copyright",
                "copying",
                "notice",
                "unlicense",
            ]
            .iter()
            .any(|prefix| name.starts_with(prefix))
                || !path.is_file()
            {
                continue;
            }
            let bytes = fs::read(path)?;
            let text = String::from_utf8_lossy(&bytes).trim().replace("\r\n", "\n");
            if !text.is_empty() {
                self.texts.entry(text).or_default().insert(package.clone());
            }
        }
        Ok(())
    }

    fn rust(&mut self) -> Result<()> {
        let target = if cfg!(windows) {
            "x86_64-pc-windows-msvc".into()
        } else {
            format!("{}-apple-darwin", std::env::consts::ARCH)
        };
        let metadata = MetadataCommand::new()
            .cargo_path(env!("CARGO"))
            .other_options(vec!["--locked".into(), "--filter-platform".into(), target])
            .exec()?;
        let graph = metadata
            .resolve
            .as_ref()
            .context("Missing Cargo dependencies")?;
        let mut pending = metadata
            .workspace_members
            .iter()
            .filter(|id| metadata[id].name != "xtask")
            .collect::<Vec<_>>();
        let mut seen = HashSet::new();
        while let Some(id) = pending.pop() {
            let pkg = &metadata[id];
            if !seen.insert(id) || pkg.targets.iter().any(|target| target.is_proc_macro()) {
                continue;
            }
            if pkg.source.is_some() {
                self.add(
                    format!("{} {}", pkg.name, pkg.version),
                    pkg.license.as_deref().unwrap_or("See license text"),
                    pkg.manifest_path.parent().unwrap().as_std_path(),
                )?;
            }
            for dep in &graph[id].deps {
                if dep
                    .dep_kinds
                    .iter()
                    .any(|kind| kind.kind == DependencyKind::Normal)
                {
                    pending.push(&dep.pkg);
                }
            }
        }
        Ok(())
    }

    fn frontend(&mut self) -> Result<()> {
        #[derive(Deserialize)]
        struct Package {
            version: String,
            license: Option<String>,
            #[serde(default)]
            dev: bool,
        }

        #[derive(Deserialize)]
        struct Lock {
            packages: BTreeMap<String, Package>,
        }

        let lock: Lock = serde_json::from_slice(&fs::read("desktop/package-lock.json")?)?;
        for (dir, pkg) in lock.packages {
            if let Some(name) = dir.strip_prefix("node_modules/")
                && (!pkg.dev || name == "tailwindcss")
            {
                self.add(
                    format!("{name} {}", pkg.version),
                    pkg.license.as_deref().unwrap_or("See license text"),
                    &Path::new("desktop").join(&dir),
                )?;
            }
        }
        Ok(())
    }
}

pub fn write(folder: &Path) -> Result<()> {
    crate::copy("desktop/ui/LICENSE", folder.join("t3-code.txt"))?;
    let mut notices = Notices::default();
    notices.rust()?;
    notices.frontend()?;
    let mut out = BufWriter::new(fs::File::create(folder.join("dependencies.txt"))?);
    for (name, license) in notices.packages {
        writeln!(out, "{name} - {license}")?;
    }
    for (text, packages) in notices.texts {
        writeln!(out, "\n{}", "-".repeat(72))?;
        for name in packages {
            writeln!(out, "{name}")?;
        }
        writeln!(out, "\n{text}")?;
    }
    Ok(out.flush()?)
}
