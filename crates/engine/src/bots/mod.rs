mod alerts;
mod commands;
mod discord;
mod http;
mod telegram;
#[cfg(test)]
mod tests;

use crate::{
    i18n::{Language, Locale},
    paths::Paths,
    session::Controller,
    settings::Settings,
};
use anyhow::{Context, Result, bail, ensure};
use commands::Control;
use parking_lot::{Mutex, RwLock};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use tokio::sync::oneshot;

const GENERIC: &str = "Connection failed. Check the token, permissions and network.";
const RETRY_ALERT: &str = "Session alert delivery failed. Retrying.";

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Platform {
    Telegram,
    Discord,
}

impl Platform {
    fn parse(name: &str) -> Result<Self> {
        match name {
            "telegram" => Ok(Self::Telegram),
            "discord" => Ok(Self::Discord),
            _ => bail!("Unknown bot platform."),
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Telegram => "telegram",
            Self::Discord => "discord",
        }
    }
}

fn valid_id(id: &str) -> bool {
    (1..=20).contains(&id.len())
        && !id.starts_with('0')
        && id.bytes().all(|b| b.is_ascii_digit())
        && id.parse::<u64>().is_ok()
}

pub fn valid_token(platform: &str, token: &str) -> bool {
    if !(1..=256).contains(&token.len()) {
        return false;
    }
    match platform {
        "telegram" => token.split_once(':').is_some_and(|(id, secret)| {
            !id.is_empty()
                && id.bytes().all(|b| b.is_ascii_digit())
                && !secret.is_empty()
                && secret
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        }),
        "discord" => token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_:.-".contains(&b)),
        _ => false,
    }
}

struct Config {
    platform: Platform,
    token: String,
    owner: String,
    guild: String,
    goals: bool,
    failures: bool,
    report_minutes: u64,
}

impl Config {
    fn parse(platform: Platform, data: &Value, cli: bool) -> Result<Self> {
        let field = |key: &str| data[key].as_str().unwrap_or_default().to_owned();
        let token = field("token");
        let owner = field("owner");
        let guild = field("guild");
        let telegram = platform == Platform::Telegram;
        ensure!(
            (valid_id(&owner) || cli && telegram && owner.is_empty())
                && (telegram || valid_id(&guild)),
            "Enter the numeric IDs shown in the settings."
        );
        ensure!(
            valid_token(platform.name(), &token),
            "{}",
            if telegram {
                "Enter the token provided by BotFather."
            } else {
                "Enter a valid bot token."
            }
        );
        let report_minutes = data
            .get("report_minutes")
            .map_or(Some(0), Value::as_u64)
            .filter(|v| matches!(v, 0 | 5 | 15 | 30 | 60))
            .context("Choose a supported report interval.")?;
        Ok(Self {
            platform,
            token,
            owner,
            guild,
            goals: data["goal_alerts"] == true,
            failures: data["failure_alerts"] == true,
            report_minutes,
        })
    }
}

struct Status {
    connection: &'static str,
    alert: &'static str,
    history_error: &'static str,
    goals: bool,
    failures: bool,
    report_minutes: u64,
    device: String,
}

impl Status {
    fn new(device: String, config: &Config) -> Self {
        Self {
            connection: "Connecting",
            alert: "",
            history_error: "",
            goals: config.goals,
            failures: config.failures,
            report_minutes: config.report_minutes,
            device,
        }
    }
    fn show(&self, result: &mut Value, name: &str, running: bool, stopping: bool) {
        result[name] = if running && stopping {
            "Stopping"
        } else {
            self.connection
        }
        .into();
        if running {
            if self.goals {
                result[format!("{name}AlertsEnabled")] = true.into();
            }
            if self.failures {
                result[format!("{name}FailureAlertsEnabled")] = true.into();
            }
            if self.report_minutes != 0 {
                result[format!("{name}ReportMinutes")] = self.report_minutes.into();
            }
            result[format!("{name}Device")] = self.device.clone().into();
        }
        if self.connection == "Connected" {
            let warning = format!("{}\n{}", self.history_error, self.alert);
            if !warning.trim().is_empty() {
                result[format!("{name}Alert")] = warning.trim().into();
            }
        }
    }
}

type Profile = Arc<RwLock<Arc<str>>>;
type BotResult = Result<(), &'static str>;

struct Bot {
    config: Config,
    control: Control,
    status: Arc<Mutex<Status>>,
    paths: Paths,
}

impl Bot {
    fn connected(&self) {
        self.status.lock().connection = "Connected";
    }
    fn reconnecting(&self) {
        self.status.lock().connection = "Reconnecting";
    }
    fn alert(&self, message: &'static str) {
        self.status.lock().alert = message;
    }

    async fn serve(self: Arc<Self>) -> BotResult {
        if std::env::var_os("ALYP_OFFLINE").is_some() {
            return Err("Offline mode is enabled.");
        }
        let client = http::client().map_err(|_| GENERIC)?;
        let alerts = alerts::Alerts::new(&self).await;
        match self.config.platform {
            Platform::Telegram => telegram::serve(self, client, alerts).await,
            Platform::Discord => discord::serve(self, client, alerts).await,
        }
    }
}

struct Job {
    state: Arc<Mutex<Status>>,
    stopping: Arc<AtomicBool>,
    cancel: Option<oneshot::Sender<()>>,
    handle: JoinHandle<()>,
}

impl Job {
    fn start(
        paths: Paths,
        config: Config,
        controller: Controller,
        profile: Option<Profile>,
        language: Locale,
    ) -> Result<Self> {
        let state = Arc::new(Mutex::new(Status::new(
            controller.serial().to_owned(),
            &config,
        )));
        let stopping = Arc::new(AtomicBool::new(false));
        let control = Control::new(controller, profile, stopping.clone(), language);
        let bot = Arc::new(Bot {
            config,
            control,
            status: state.clone(),
            paths,
        });
        let (cancel, rx) = oneshot::channel();
        let handle = thread::Builder::new()
            .name(bot.config.platform.name().into())
            .spawn(move || {
                let result = (|| -> BotResult {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .max_blocking_threads(4)
                        .build()
                        .map_err(|_| GENERIC)?;
                    let result = runtime.block_on(async {
                        tokio::select! {
                            _ = rx => Ok(()),
                            result = bot.clone().serve() => result,
                        }
                    });
                    bot.control.cancel();
                    runtime.shutdown_timeout(Duration::from_secs(2));
                    result
                })();
                bot.control.close();
                bot.status.lock().connection = result.err().unwrap_or("Stopped");
            })?;
        Ok(Self {
            state,
            stopping,
            cancel: Some(cancel),
            handle,
        })
    }

    fn stop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(());
        }
    }
}

#[derive(Default)]
pub(crate) struct Bots {
    pub on_goal: Option<crate::session::GoalListener>,
    jobs: HashMap<Platform, Job>,
    closed: bool,
}

impl Bots {
    pub fn idle(&self) -> bool {
        self.jobs
            .values()
            .all(|j| j.handle.is_finished() && j.state.lock().connection == "Stopped")
    }

    pub fn request(
        &mut self,
        paths: &Paths,
        cmd: &str,
        data: &Value,
        profile: &Profile,
        language: &Locale,
    ) -> Result<Value> {
        ensure!(!self.closed, "This controller is closed.");
        if cmd != "bots" {
            let platform = Platform::parse(data["platform"].as_str().unwrap_or_default())?;
            if cmd == "botStop" {
                if let Some(job) = self.jobs.get_mut(&platform) {
                    job.stop();
                }
            } else {
                ensure!(
                    self.jobs
                        .get(&platform)
                        .is_none_or(|job| job.handle.is_finished()),
                    "This bot is already running or stopping."
                );
                let serial = data["serial"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .context("Select an Android device in Dashboard first.")?;
                let config = Config::parse(platform, &data["config"], false)?;
                let raw = data["profile"].as_str().context("Missing profile")?;
                let settings = Settings::parse(raw)?;
                let mut controller = Controller::new(paths.clone(), Some(serial), settings)?;
                controller.on_goal = self.on_goal.clone();
                *profile.write() = Arc::from(raw);
                self.jobs.insert(
                    platform,
                    Job::start(
                        paths.clone(),
                        config,
                        controller,
                        Some(profile.clone()),
                        language.clone(),
                    )?,
                );
            }
        }
        let mut result = json!({});
        for (platform, job) in &self.jobs {
            let running = !job.handle.is_finished();
            let state = job.state.lock();
            state.show(&mut result, platform.name(), running, job.cancel.is_none());
            if !running
                && matches!(
                    state.connection,
                    "Connecting" | "Connected" | "Reconnecting"
                )
                && !job.stopping.load(Ordering::Acquire)
            {
                result[platform.name()] = GENERIC.into();
            }
        }
        Ok(result)
    }

    pub fn close(&mut self) {
        self.closed = true;
        for job in self.jobs.values_mut() {
            job.stop();
        }
        for (_, job) in self.jobs.drain() {
            let _ = job.handle.join();
        }
    }
}

impl Drop for Bots {
    fn drop(&mut self) {
        self.close();
    }
}

pub fn serve(
    name: &str,
    paths: &Paths,
    language: Language,
    device: Option<&str>,
    settings: Settings,
) -> Result<()> {
    let platform = Platform::parse(name)?;
    let value = |key: &str| {
        std::env::var(format!("ALYP_{}_{key}", name.to_ascii_uppercase())).unwrap_or_default()
    };
    let data = json!({"owner":value("USER"),"guild":value("GUILD"),"token":value("TOKEN")});
    let config = Config::parse(platform, &data, true)
        .map_err(|error| anyhow::anyhow!(language.event(&error.to_string()).into_owned()))?;
    if config.owner.is_empty() {
        println!(
            "{}",
            language.text("Send /id in a private chat, set ALYP_TELEGRAM_USER and restart.")
        );
    }
    let controller = Controller::new(paths.clone(), device, settings)
        .map_err(|error| anyhow::anyhow!(language.event(&error.to_string()).into_owned()))?;
    let job = Job::start(
        paths.clone(),
        config,
        controller,
        None,
        Locale::new(language),
    )?;
    let state = job.state.clone();
    job.handle
        .join()
        .map_err(|_| anyhow::anyhow!(language.text(GENERIC)))?;
    let result = state.lock().connection;
    ensure!(result == "Stopped", "{}", language.text(result));
    Ok(())
}
