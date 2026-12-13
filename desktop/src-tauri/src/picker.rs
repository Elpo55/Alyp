use alyp_engine::files::read_limited;
use anyhow::{Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Serialize;
use serde_json::{Value, json};
use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf, absolute};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

#[derive(Serialize)]
pub struct Location {
    pub name: &'static str,
    pub path: PathBuf,
}

fn kind(name: &str) -> Result<(&'static [&'static str], &'static str)> {
    Ok(match name {
        "playstyle" => (&["pyla"], "Pyla playstyle"),
        "queue" => (&["toml", "json"], "Alyp profile or Pyla queue"),
        "profile" => (&["toml"], "TOML profile"),
        "image" => (&["png", "jpg", "jpeg", "webp", "bmp", "avif"], "Screenshot"),
        "jpeg" => (&["jpg", "jpeg"], "JPEG image"),
        "csv" => (&["csv"], "CSV file"),
        "json" => (&["json"], "JSON file"),
        _ => bail!("Unknown file type"),
    })
}

pub fn options(locations: &[Location], command: &str, previous: &str) -> Result<Value> {
    let (title, file_type, name) = match command {
        "loadQueue" => ("Load queue", "queue", ""),
        "openProfile" => ("Open profile", "profile", ""),
        "image" => ("Open screenshot", "image", ""),
        "save" => ("Export profile", "profile", "profile.toml"),
        "export" => ("Export JPEG", "jpeg", "capture.jpg"),
        "importPylaStyle" => ("Import playstyle", "playstyle", ""),
        "importPylaHistory" => ("Import Pyla history", "csv", ""),
        "exportHistory" => ("Export match history", "csv", "match-history.csv"),
        "exportLogs" => ("Export session logs", "json", "session-events.json"),
        _ => bail!("Unknown file selection"),
    };
    let (extensions, description) = kind(file_type)?;
    let directory = std::iter::once(Path::new(previous))
        .chain(
            locations
                .iter()
                .filter(|l| l.name == "Documents")
                .map(|l| l.path.as_path()),
        )
        .chain(locations.iter().map(|l| l.path.as_path()))
        .find(|p| !p.as_os_str().is_empty() && p.read_dir().is_ok())
        .ok_or_else(|| anyhow::anyhow!("No accessible starting folder"))?;
    let mut result = json!({
        "title": title,
        "kind": file_type,
        "mode": if name.is_empty() { "open" } else { "save" },
        "extensions": extensions,
        "description": description,
        "directory": directory,
        "locations": locations,
    });
    if !name.is_empty() {
        result["name"] = name.into();
    }
    Ok(result)
}

fn text<'a>(data: &'a Value, key: &str) -> Result<&'a str> {
    data[key]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.encode_utf16().count() <= 4096 && !s.contains('\0'))
        .ok_or_else(|| anyhow::anyhow!("Enter a valid file path"))
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn natural_order(mut a: &str, mut b: &str) -> Ordering {
    while !a.is_empty() && !b.is_empty() {
        if a.as_bytes()[0].is_ascii_digit() && b.as_bytes()[0].is_ascii_digit() {
            let (n, rest_a) = a.split_at(a.bytes().take_while(u8::is_ascii_digit).count());
            let (m, rest_b) = b.split_at(b.bytes().take_while(u8::is_ascii_digit).count());
            let (n, m) = (n.trim_start_matches('0'), m.trim_start_matches('0'));
            let order = n.len().cmp(&m.len()).then(n.cmp(m));
            if order != Ordering::Equal {
                return order;
            }
            (a, b) = (rest_a, rest_b);
        } else {
            let x = a.chars().next().unwrap();
            let y = b.chars().next().unwrap();
            if x != y {
                return x.cmp(&y);
            }
            a = &a[x.len_utf8()..];
            b = &b[y.len_utf8()..];
        }
    }
    a.len().cmp(&b.len())
}

pub fn list(data: &Value) -> Result<Value> {
    let base = data["base"].as_str().unwrap_or("");
    let directory = absolute(Path::new(base).join(text(data, "directory")?))?;
    let (extensions, _) = kind(data["kind"].as_str().unwrap_or_default())?;
    let mut entries = Vec::new();
    for entry in fs::read_dir(&directory)? {
        let entry = entry?;
        let Ok(mut ty) = entry.file_type() else {
            continue;
        };
        if ty.is_symlink() {
            let Ok(meta) = fs::metadata(entry.path()) else {
                continue;
            };
            ty = meta.file_type();
        }
        let folder = ty.is_dir();
        if !folder && !(ty.is_file() && extensions.contains(&extension(&entry.path()).as_str())) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let key: String = name
            .nfkd()
            .filter(|&c| !is_combining_mark(c))
            .flat_map(char::to_lowercase)
            .collect();
        entries.push((folder, key, name));
    }
    entries.sort_unstable_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| natural_order(&a.1, &b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    let rows: Vec<_> = entries
        .into_iter()
        .map(|(folder, _, name)| json!({"directory":folder,"name":name}))
        .collect();
    Ok(json!({"directory":directory,"parent":directory.parent(),"entries":rows}))
}

pub fn create(data: &Value) -> Result<Value> {
    let name = text(data, "name")?;
    ensure!(
        !name.contains(['\\', '/', ':']) && !matches!(name, "." | ".."),
        "Enter a folder name without a path"
    );
    let path = absolute(Path::new(text(data, "directory")?).join(name))?;
    fs::create_dir(&path)?;
    Ok(json!(path))
}

pub fn resolve(data: &Value) -> Result<Value> {
    let mode = data["mode"].as_str().unwrap_or_default();
    ensure!(matches!(mode, "open" | "save"), "Unknown selection mode");
    let (extensions, _) = kind(data["kind"].as_str().unwrap_or_default())?;
    let mut target = absolute(Path::new(text(data, "directory")?).join(text(data, "name")?))?;
    if target.is_dir() {
        return Ok(json!({"directory":target}));
    }
    if mode == "save" && target.extension().is_none() {
        target.set_extension(extensions[0]);
    }
    ensure!(
        extensions.contains(&extension(&target).as_str()),
        "Choose a .{} file",
        extensions.join(" or .")
    );
    let exists = target.try_exists()?;
    ensure!(!exists || target.is_file(), "Choose a regular file");
    ensure!(mode != "open" || exists, "This file does not exist");
    ensure!(
        mode != "save" || target.parent().is_some_and(Path::is_dir),
        "The destination folder does not exist"
    );
    Ok(json!({"path":target,"exists":exists}))
}

pub fn profile(file: &Path) -> Result<Value> {
    let raw = String::from_utf8(read_limited(file, 1 << 20)?)?;
    Ok(
        json!({"name":file.file_name().and_then(|n|n.to_str()),"profile":raw.trim_start_matches('\u{feff}')}),
    )
}

pub fn calibration(file: Option<&Path>) -> Result<Value> {
    let Some(file) = file else {
        return Ok(Value::Null);
    };
    let mime = match extension(file).as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "webp" => "image/webp",
        _ => bail!("Choose a screenshot file"),
    };
    let image = read_limited(file, 128 * 1024 * 1024)?;
    let mut url = format!("data:{mime};base64,");
    STANDARD.encode_string(image, &mut url);
    Ok(json!({"name":file.file_name().and_then(|s|s.to_str()),"url":url}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folders_first_natural_order_and_default_extensions() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        for name in ["file10.TOML", "file2.toml", "readme.txt"] {
            fs::write(root.join(name), "ok")?;
        }
        create(&json!({"directory":root,"name":"sub"}))?;
        assert!(create(&json!({"directory":root,"name":"../elsewhere"})).is_err());
        let reply = list(&json!({"directory":root,"kind":"profile"}))?;
        assert_eq!(
            reply["entries"],
            json!([{"name":"sub","directory":true},{"name":"file2.toml","directory":false},{"name":"file10.TOML","directory":false}])
        );
        let result =
            resolve(&json!({"directory":root,"name":"test","mode":"save","kind":"profile"}))?;
        assert_eq!(result["path"], json!(root.join("test.toml")));
        assert!(
            resolve(&json!({"directory":root,"name":"test.exe","mode":"save","kind":"profile"}))
                .is_err()
        );
        Ok(())
    }
}
