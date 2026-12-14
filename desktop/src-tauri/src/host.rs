use crate::{
    integrations,
    notifications::Notifications,
    picker::{self, Location},
    roster::{self, Roster},
    updates::Updates,
    vault,
    workspace::{self, Workspace},
};
use alyp_engine::{Service, files, i18n::Language, paths::Paths};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    mpsc::{self, SyncSender},
};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Options {
    pub config: Option<PathBuf>,
    pub image: Option<PathBuf>,
    pub output: Option<PathBuf>,
    pub locations: Vec<Location>,
}

#[derive(Default)]
struct Preferences {
    storage: Option<Workspace>,
    roster: Roster,
    profile: Option<String>,
    closed: bool,
}

pub struct Host {
    service: Service,
    prefs: Mutex<Preferences>,
    options: Options,
    update: Updates,
    notifications: Arc<Notifications>,
    save: SyncSender<()>,
}

fn text<'a>(data: &'a Value, key: &str) -> Result<&'a str> {
    data[key].as_str().with_context(|| format!("Missing {key}"))
}

fn profile(data: &Value) -> Result<[(&str, &str); 2]> {
    Ok([
        ("profile", text(data, "profile")?),
        ("name", text(data, "name")?),
    ])
}

impl Host {
    pub fn new(
        paths: Paths,
        options: Options,
        report: impl Fn(String) + Send + 'static,
    ) -> Result<Arc<Self>> {
        let (save, rx) = mpsc::sync_channel(1);
        let service = Service::new(paths);
        let notifications = Arc::new(Notifications::new(service.language.clone()));
        let alerts = notifications.clone();
        let host = Arc::new(Self {
            service: service.with_goal_listener(move |goal| alerts.show_goal(goal)),
            notifications,
            prefs: Mutex::default(),
            options,
            update: Updates::default(),
            save,
        });
        let weak = Arc::downgrade(&host);
        std::thread::Builder::new()
            .name("workspace".into())
            .spawn(move || {
                while rx.recv().is_ok() {
                    let until = Instant::now() + Duration::from_secs(2);
                    while Instant::now() < until
                        && rx.recv_timeout(Duration::from_millis(450)).is_ok()
                    {}
                    let Some(host) = weak.upgrade() else {
                        break;
                    };
                    if let Err(error) = host.flush() {
                        report(format!(
                            "Could not save workspace. {}",
                            workspace::message(&error)
                        ));
                    }
                }
            })?;
        Ok(host)
    }

    fn flush(&self) -> Result<()> {
        if let Some(w) = &mut self.prefs.lock().storage {
            w.flush()?;
        }
        Ok(())
    }

    fn edit<T>(
        &self,
        f: impl FnOnce(&mut Workspace, &mut Roster, &mut Option<String>) -> Result<T>,
    ) -> Result<T> {
        let mut prefs = self.prefs.lock();
        ensure!(!prefs.closed, "The workspace is closed");
        let Preferences {
            storage,
            roster,
            profile,
            ..
        } = &mut *prefs;
        if storage.is_none() {
            *storage = Some(Workspace::open(&self.service.paths.workspace)?);
        }
        let w = storage.as_mut().unwrap();
        let reply = f(w, roster, profile)?;
        if w.dirty() {
            let _ = self.save.try_send(());
        }
        Ok(reply)
    }

    pub fn close(&self, snapshot: Option<&Value>, discard: bool) -> Result<()> {
        let mut prefs = self.prefs.lock();
        if prefs.closed {
            return Ok(());
        }
        prefs.roster.cancel();
        if !discard && let Some(w) = &mut prefs.storage {
            if let Some(value) = snapshot.filter(|s| !s.is_null()) {
                w.stage(&profile(value)?, false)?;
            }
            w.flush()?;
        }
        prefs.closed = true;
        prefs.storage = None;
        drop(prefs);
        self.service.close();
        Ok(())
    }

    fn init(&self) -> Result<Value> {
        let mut reply = self.edit(|workspace, _, _| {
            let key = workspace.text("pushKey")?;
            if !key.is_empty() && !key.starts_with("encrypted:") && vault::available() {
                if workspace.text("pushKeyV2")?.is_empty() {
                    workspace.save(&[("pushKeyV2", &vault::protect(&key)?), ("pushKey", "")])?;
                } else {
                    workspace.save(&[("pushKey", "")])?;
                }
            }
            let roster = roster::snapshot(&workspace.text("pushRoster")?);
            let name = workspace
                .get("name")?
                .unwrap_or_else(|| "Restored workspace".into());
            let theme = workspace.get("theme")?.unwrap_or_else(|| "dark".into());
            Ok(json!({
                "profile": workspace.get("profile")?,
                "name": name,
                "displayName": workspace.text("displayName")?,
                "theme": theme,
                "sidebarDancer": workspace.text("sidebarDancer")? != "0",
                "language": workspace.text("language")?,
                "minimized": false,
                "device": workspace.text("device")?,
                "deviceAddress": workspace.text("deviceAddress")?,
                "roster": roster["roster"],
                "rosterTag": roster["tag"],
            }))
        })?;
        if let Some(path) = &self.options.config {
            let data = picker::profile(path)?;
            reply["name"] = data["name"].clone();
            reply["profile"] = data["profile"].clone();
        }
        reply["calibration"] = picker::calibration(self.options.image.as_deref())?;
        Ok(reply)
    }

    fn preferences(&self, cmd: &str, data: &Value) -> Result<Value> {
        self.edit(|w, roster, current| {
            match cmd {
                "saveDisplayName" => {
                    let name = data["displayName"].as_str().unwrap_or_default().trim();
                    ensure!(!name.is_empty(), "Enter your name.");
                    w.save(&[("displayName", name)])?;
                    return Ok(name.into());
                }
                "setSidebarDancer" => {
                    let enabled = data["enabled"]
                        .as_bool()
                        .context("Invalid sidebar preference")?;
                    w.save(&[("sidebarDancer", if enabled { "1" } else { "0" })])?;
                    return Ok(enabled.into());
                }
                "loadLanguage" | "setLanguage" => {
                    let preference = if cmd == "setLanguage" {
                        text(data, "language")?
                    } else {
                        ""
                    };
                    let code = if preference.is_empty() {
                        text(data, "resolved")?
                    } else {
                        preference
                    };
                    let language = Language::from_code(code).context("Unsupported language")?;
                    if cmd == "setLanguage" {
                        w.save(&[("language", preference)])?;
                    }
                    self.service.language.set(language);
                    return Ok(language.json().into());
                }
                "theme" => {
                    let name = text(data, "preference")?;
                    let resolved = text(data, "resolved")?;
                    ensure!(
                        match name {
                            "system" => matches!(resolved, "light" | "dark"),
                            "dark" | "light" | "forest" | "ocean" | "plum" | "amber" | "ember"
                            | "christmas" => resolved == name,
                            _ => false,
                        },
                        "Unknown theme"
                    );
                    w.stage(&[("theme", name)], false)?;
                }
                "rememberDevice" => {
                    for key in ["device", "deviceAddress"] {
                        if let Some(value) = data[key]
                            .as_str()
                            .filter(|s| s.encode_utf16().count() <= 512)
                        {
                            w.stage(&[(key, value)], false)?;
                        }
                    }
                }
                "integrationSettings"
                | "saveBotToken"
                | "forgetBotToken"
                | "saveIntegrationSetting" => return integrations::handle(w, cmd, data),
                "pushSettings" | "cachedRoster" | "savePushSettings" | "forgetPushKey" => {
                    return roster.handle(w, cmd, data);
                }
                "remember" | "saveProfile" => {
                    let patch = profile(data)?;
                    w.stage(&patch, false)?;
                    if cmd == "saveProfile" {
                        w.flush()?;
                    }
                    if current.as_deref() != Some(patch[0].1) {
                        *current = Some(patch[0].1.to_owned());
                        self.service.update_profile(patch[0].1);
                    }
                }
                _ => bail!("Unknown command"),
            }
            Ok(true.into())
        })
    }

    pub async fn check_release(&self) -> Value {
        self.update.check().await.into()
    }

    pub async fn push_preview(self: &Arc<Self>, data: Value) -> Result<Value> {
        let host = self.clone();
        let request =
            tokio::task::spawn_blocking(move || host.edit(|w, r, _| r.begin(w, &data))).await??;
        let result = request.fetch().await;
        let host = self.clone();
        tokio::task::spawn_blocking(move || host.edit(|w, r, _| r.complete(w, request, result)))
            .await?
    }

    pub fn request(&self, cmd: &str, mut data: Value) -> Result<Value> {
        ensure!(data.is_object(), "Invalid request");
        let path = data["path"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(Path::new);
        match cmd {
            "init" => self.init(),
            "openRelease" => {
                self.update.open()?;
                Ok(Value::Null)
            }
            "botStart" => {
                self.edit(|w, _, current| {
                    integrations::start(w, &mut data)?;
                    if let Some(profile) = current {
                        data["profile"] = json!(profile);
                    }
                    Ok(())
                })?;
                self.service.dispatch(cmd, &data)
            }
            "fileOptions" => {
                let previous = self
                    .edit(|w, _, _| w.text("fileDirectory"))
                    .unwrap_or_default();
                picker::options(&self.options.locations, text(&data, "command")?, &previous)
            }
            "fileList" => picker::list(&data),
            "fileCreate" => picker::create(&data),
            "fileResolve" => {
                let result = picker::resolve(&data)?;
                if let Some(parent) = result["path"]
                    .as_str()
                    .and_then(|s| Path::new(s).parent())
                    .and_then(Path::to_str)
                {
                    self.edit(|w, _, _| w.stage(&[("fileDirectory", parent)], false))?;
                }
                Ok(result)
            }
            "openProfile" | "loadQueue" => {
                let Some(path) = path else {
                    return Ok(Value::Null);
                };
                if cmd == "loadQueue"
                    && path
                        .extension()
                        .is_some_and(|s| s.eq_ignore_ascii_case("json"))
                {
                    return Ok(json!({"queue":self.service.dispatch("importPylaQueue",&data)?}));
                }
                picker::profile(path)
            }
            "image" => picker::calibration(path),
            "calibrate" | "save" => {
                let path = if cmd == "calibrate" {
                    self.options.output.as_deref().or(path)
                } else {
                    path
                }
                .map(Path::to_owned);
                if path.is_none() && cmd == "save" {
                    return Ok(Value::Null);
                }
                data["path"] = json!(path);
                let profile = self.service.dispatch(cmd, &data)?;
                let name = if let Some(file) = path.as_ref() {
                    file.file_name()
                        .and_then(|s| s.to_str())
                        .context("Invalid filename")?
                } else {
                    text(&data, "name")?
                };
                let response = json!({"name":name,"profile":profile});
                if path.is_none() {
                    self.preferences("saveProfile", &response)?;
                }
                Ok(response)
            }
            "export" => {
                let Some(path) = path else {
                    return Ok(false.into());
                };
                files::save(path, &STANDARD.decode(text(&data, "jpeg")?)?)?;
                Ok(true.into())
            }
            "importPylaHistory" | "exportHistory" | "importPylaStyle" | "exportLogs"
                if path.is_none() =>
            {
                Ok(false.into())
            }
            "workspaceFolder" | "historyFolder" | "recordingsFolder" => {
                let directory = match cmd {
                    "workspaceFolder" => self.service.paths.workspace.clone(),
                    "historyFolder" => self.service.paths.history.clone(),
                    _ => self.service.paths.recordings(),
                };
                open::that_detached(files::folder(&directory)?)?;
                Ok(true.into())
            }
            "importPylaHistory" | "exportHistory" | "importPylaStyle" | "exportLogs"
            | "inferenceDevices" | "devices" | "connect" | "historyPage" | "events"
            | "trophyHistory" | "bots" | "botStop" | "start" | "stop" | "pause"
            | "confirmSelection" | "deviceBenchmark" | "cancelBenchmark" => {
                self.service.dispatch(cmd, &data)
            }
            "state" => {
                let status = self.service.dispatch(cmd, &data)?;
                self.notifications.show(&status);
                Ok(status)
            }
            _ => self.preferences(cmd, &data),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn open_dir(root: &Path) -> Result<Arc<Host>> {
        let paths = Paths {
            root: root.into(),
            workspace: root.join("workspace"),
            history: root.join("history"),
        };
        Host::new(paths, Options::default(), |note| panic!("{note}"))
    }
    #[test]
    fn restores_the_last_visible_state_on_close() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        let host = open_dir(root)?;
        let init = host.request("init", json!({}))?;
        assert!(init["profile"].is_null());
        assert_eq!(init["theme"], "dark");
        assert_eq!(init["sidebarDancer"], true);
        assert_eq!(init["language"], "");
        host.request("saveDisplayName", json!({"displayName":"  Riley "}))?;
        host.request("setSidebarDancer", json!({"enabled":false}))?;
        host.request("setLanguage", json!({"language":"pt-BR"}))?;
        host.request("theme", json!({"preference":"ember","resolved":"ember"}))?;
        host.request("rememberDevice", json!({"device":"test-01"}))?;
        host.request("remember", json!({"name":"Original","profile":"fps=20"}))?;
        host.close(Some(&json!({"name":"Edited","profile":"fps=25"})), false)?;
        let host = open_dir(root)?;
        let init = host.request("init", json!({}))?;
        assert_eq!(
            init,
            json!({
                "name": "Edited",
                "profile": "fps=25",
                "device": "test-01",
                "displayName": "Riley",
                "deviceAddress": "",
                "calibration": null,
                "roster": null,
                "rosterTag": null,
                "minimized": false,
                "theme": "ember",
                "sidebarDancer": false,
                "language": "pt-BR"
            })
        );
        host.request("remember", json!({"name":"Change","profile":"fps=30"}))?;
        host.close(None, true)?;
        assert_eq!(open_dir(root)?.request("init", json!({}))?, init);
        Ok(())
    }
    #[test]
    fn invalid_changes_are_rejected_without_overwriting_data() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let host = open_dir(directory.path())?;
        host.request("init", json!({}))?;
        assert!(
            host.request("theme", json!({"preference":"system","resolved":"plum"}))
                .is_err()
        );
        assert!(
            host.request("saveDisplayName", json!({"displayName":"  "}))
                .is_err()
        );
        assert!(host.request("unknown", json!({})).is_err());
        host.request("setLanguage", json!({"language":"fr"}))?;
        for language in [json!("xx"), Value::Null, json!(false)] {
            assert!(
                host.request("setLanguage", json!({"language":language}))
                    .is_err()
            );
        }
        assert_eq!(host.request("init", json!({}))?["language"], "fr");
        host.request("setLanguage", json!({"language":"","resolved":"ko"}))?;
        assert_eq!(host.request("init", json!({}))?["language"], "");
        assert_eq!(host.service.language.get().code(), "ko");
        host.request("saveProfile", json!({"name":"Working","profile":"fps=10"}))?;
        assert!(
            host.close(
                Some(&json!({"name":"x".repeat(300),"profile":"fps=30"})),
                false
            )
            .is_err()
        );
        assert_eq!(host.request("init", json!({}))?["profile"], "fps=10");
        Ok(())
    }
}
