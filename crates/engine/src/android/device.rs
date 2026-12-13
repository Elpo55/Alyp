use super::adb::{Adb, acknowledged, network_address};
use crate::{
    cancel::{Cancel, Cancelled},
    child::{Failure, execute},
    frame::Frame,
    settings::{catalog_name, valid_package},
};
use anyhow::{Result, bail, ensure};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::{
    Arc, LazyLock,
    atomic::{AtomicBool, Ordering},
};
use std::{process::Command, time::Duration};
use unicode_normalization::UnicodeNormalization;

type Observer = Arc<dyn Fn(&str, Value) + Send + Sync>;

#[derive(Clone)]
pub struct Device {
    pub serial: String,
    pub cancel: Cancel,
    pub adb: Adb,
    pub observer: Option<Observer>,
    all_windows: Arc<AtomicBool>,
}

pub fn transport_lost(error: &anyhow::Error, serial: &str) -> bool {
    let Some(status) = error.downcast_ref::<Failure>() else {
        return false;
    };
    let msg = status.error.lines().last().unwrap_or("").trim();
    let msg = msg.strip_prefix("adb: ").unwrap_or(msg);
    let msg = msg.strip_prefix("error: ").unwrap_or(msg);
    matches!(msg, "device offline" | "no devices/emulators found")
        || msg == format!("device '{serial}' not found")
}

fn focus(data: &str) -> Option<&str> {
    static FOCUS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\bmCurrentFocus=([^\r\n]*)").unwrap());
    FOCUS
        .captures(data)
        .map(|c| c.get(1).unwrap().as_str().trim())
}

fn active(data: &str, package: &str) -> bool {
    data.match_indices(package).any(|(i, _)| {
        data[i + package.len()..].starts_with('/')
            && !data[..i]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '.'))
    })
}

fn keyboard(data: &str, package: &str) -> bool {
    static EDITOR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\bm(?:InputShown|IsInputViewShown)=true\b").unwrap());
    if !EDITOR.is_match(data) {
        return false;
    }
    let mut lines = data.lines();
    while let Some(line) = lines.next() {
        if matches!(
            line.trim_start(),
            "mCurrentTextBoxAttribute:" | "mInputEditorInfo:"
        ) {
            let depth = line.len() - line.trim_start().len();
            for item in lines.clone().take(13) {
                if item.len() - item.trim_start().len() <= depth {
                    break;
                }
                if let Some(name) = item.trim_start().strip_prefix("packageName=") {
                    return name.split_whitespace().next() == Some(package);
                }
            }
        }
    }
    false
}

fn search_text(name: &str) -> Result<String> {
    ensure!(name.chars().count() <= 40, "Invalid search text");
    let name = catalog_name(name);
    let ascii = name.nfkd().filter(char::is_ascii).collect::<String>();
    static TERMS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[A-Za-z0-9][A-Za-z0-9.-]*").unwrap());
    let terms = TERMS
        .find_iter(&ascii)
        .map(|v| v.as_str())
        .collect::<Vec<_>>();
    ensure!(!terms.is_empty(), "Invalid search text");
    Ok(if name.contains('&') {
        terms[0].to_owned()
    } else {
        terms.join("%s")
    })
}

impl Device {
    pub fn select(adb: Adb, serial: Option<&str>, cancel: Cancel) -> Result<Self> {
        let available = adb.devices(serial.is_some(), &cancel)?;
        let name = match serial {
            None if available.len() == 1 => available[0].clone(),
            Some(name) if available.iter().any(|s| s == name) => name.into(),
            _ => bail!("Select a connected ADB device. Available devices {available:?}"),
        };
        Ok(Self {
            serial: name,
            cancel,
            adb,
            observer: None,
            all_windows: Arc::default(),
        })
    }

    pub(super) fn command(&self) -> Command {
        self.adb.command(&self.serial)
    }
    pub fn run(&self, args: &[&str], timeout: u64) -> Result<Vec<u8>> {
        let result = execute(
            self.command().args(args),
            Duration::from_secs(timeout),
            &self.cancel,
        )?;
        if let Some(observer) = &self.observer
            && args.starts_with(&["shell", "input"])
        {
            observer("adb", json!(args));
        }
        Ok(result)
    }

    pub fn screenshot(&self, timeout: u64) -> Result<Frame> {
        let bytes = self.run(&["exec-out", "screencap", "-p"], timeout)?;
        Frame::decode(&bytes).map_err(|_| anyhow::anyhow!("Could not read the Android frame"))
    }
    pub fn transport(&self) -> Result<String> {
        Ok(self
            .adb
            .states(3, &self.cancel)?
            .swap_remove(&self.serial)
            .unwrap_or_else(|| "missing".into()))
    }
    pub fn reconnect(&self) -> Result<bool> {
        if !network_address(&self.serial) {
            return Ok(false);
        }
        let reply = self.adb.connect_host(&self.serial, 3, &self.cancel)?;
        Ok(acknowledged(&reply, &self.serial))
    }
    pub fn visible(&self, package: &str) -> Result<bool> {
        let all = self.all_windows.load(Ordering::Relaxed);
        let mut args = vec!["shell", "dumpsys", "window"];
        if !all {
            args.push("displays");
        }
        let mut windows = self.run(&args, 10)?;
        if !all && focus(&String::from_utf8_lossy(&windows)).is_none() {
            windows = self.run(&args[..3], 10)?;
            if focus(&String::from_utf8_lossy(&windows)).is_some() {
                self.all_windows.store(true, Ordering::Relaxed);
            }
        }
        if let Some(name) = focus(&String::from_utf8_lossy(&windows))
            && name != "null"
        {
            return Ok(active(name, package));
        }
        static RESUMED: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?:topResumedActivity|mResumedActivity|ResumedActivity):?\s*[=:]").unwrap()
        });
        let data = self.run(&["shell", "dumpsys", "activity", "activities"], 10)?;
        Ok(String::from_utf8_lossy(&data)
            .lines()
            .any(|line| RESUMED.is_match(line) && active(line, package)))
    }

    pub fn keyboard(&self, package: &str) -> Result<bool> {
        match self.run(&["shell", "dumpsys", "input_method"], 2) {
            Ok(data) => Ok(keyboard(&String::from_utf8_lossy(&data), package)),
            Err(e) if e.is::<Cancelled>() => Err(e),
            Err(_) => Ok(false),
        }
    }
    pub fn text(&self, name: &str) -> Result<()> {
        self.run(&["shell", "input", "text", &search_text(name)?], 10)?;
        Ok(())
    }
    pub fn enter(&self) -> Result<()> {
        self.run(&["shell", "input", "keyevent", "66"], 10)?;
        Ok(())
    }

    pub fn reopen_if_stopped(&self, package: &str) -> Result<bool> {
        ensure!(valid_package(package), "Invalid Android package name");
        match self.run(&["shell", "pidof", package], 10) {
            Ok(_) => Ok(false),
            Err(e)
                if e.downcast_ref::<Failure>().is_some_and(|s| {
                    s.code == Some(1) && s.output.is_empty() && s.error.is_empty()
                }) =>
            {
                self.open_game(package, false)?;
                Ok(true)
            }
            Err(e) => Err(e),
        }
    }
    pub fn open_game(&self, package: &str, restart: bool) -> Result<()> {
        ensure!(valid_package(package), "Invalid Android package name");
        let matches = self.run(
            &[
                "shell",
                "cmd",
                "package",
                "resolve-activity",
                "--brief",
                "-a",
                "android.intent.action.MAIN",
                "-c",
                "android.intent.category.LAUNCHER",
                package,
            ],
            10,
        )?;
        let lines = String::from_utf8_lossy(&matches);
        let component = lines
            .lines()
            .rev()
            .find(|line| {
                line.strip_prefix(package)
                    .and_then(|v| v.strip_prefix('/'))
                    .is_some_and(|name| {
                        !name.is_empty()
                            && name
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || b"_.$".contains(&c))
                    })
            })
            .ok_or_else(|| anyhow::anyhow!("Could not find the Android game launcher"))?;
        if restart {
            self.run(&["shell", "am", "force-stop", package], 10)?;
        }
        let component = component.replace('$', "\\$");
        let response = self.run(&["shell", "am", "start", "-n", &component], 10)?;
        ensure!(
            !String::from_utf8_lossy(&response).contains("Error:"),
            "Android could not reopen the game"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_requested_foreground_package_and_editor_are_active() {
        let id = "com.example.game";
        assert!(active(
            focus("mCurrentFocus=Window{u0 com.example.game/Main}\r\n").unwrap(),
            id
        ));
        for other in [
            "xcom.example.game/Main",
            "my.com.example.game/Main",
            "com.example.game2/Main",
            "null",
        ] {
            assert!(!active(other, id));
        }
        let editor =
            " mInputEditorInfo:\r\n  type=2\r\n  packageName=com.example.game \r\nmInputShown=true";
        assert!(keyboard(editor, id));
        assert!(!keyboard(editor, "com.other"));
        assert!(!keyboard(&editor.replace("true", "false"), id));
    }
    #[test]
    fn normalizes_android_search_terms() -> Result<()> {
        assert_eq!(search_text("Larry & Lawrie")?.to_lowercase(), "larry");
        assert_eq!(search_text("Fée Noël")?, "Fee%sNoel");
        assert_eq!(search_text("A; x")?, "A%sx");
        assert!(search_text("$").is_err());
        Ok(())
    }
}
