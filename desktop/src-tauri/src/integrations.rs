use crate::{vault, workspace::Workspace};
use alyp_engine::bots::valid_token;
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};

fn platform(data: &Value) -> Result<&str> {
    match data["platform"].as_str() {
        Some(s @ ("discord" | "telegram")) => Ok(s),
        _ => bail!("Unknown bot platform."),
    }
}

fn settings(w: &Workspace, platform: &str) -> Result<Value> {
    let read = |field: &str| w.text(&format!("{platform}{field}"));
    let mut result = json!({
        "hasToken": !read("TokenV2")?.is_empty(),
        "owner": read("Owner")?,
        "goal_alerts": read("GoalAlerts")? == "1",
        "failure_alerts": read("FailureAlerts")? == "1",
        "report_minutes": read("ReportMinutes")?.parse::<u32>().unwrap_or_default(),
    });
    if platform == "discord" {
        result["guild"] = read("Guild")?.into();
    }
    Ok(result)
}

pub fn start(w: &Workspace, data: &mut Value) -> Result<()> {
    let platform = platform(data)?;
    let config = &data["config"];
    ensure!(config.is_object(), "Missing bot configuration.");
    if config["token"].as_str().is_none_or(str::is_empty) {
        let stored = w.text(&format!("{platform}TokenV2"))?;
        ensure!(!stored.is_empty(), "Enter a bot token.");
        data["config"]["token"] = vault::read(&stored, "bot token")?.into();
    }
    Ok(())
}

pub fn handle(w: &mut Workspace, cmd: &str, data: &Value) -> Result<Value> {
    if cmd == "integrationSettings" {
        return Ok(json!({
            "canSaveToken": vault::available(),
            "discord": settings(w, "discord")?,
            "telegram": settings(w, "telegram")?,
        }));
    }
    let platform = platform(data)?;
    match cmd {
        "saveBotToken" => {
            let token = data["token"].as_str().unwrap_or_default();
            ensure!(valid_token(platform, token), "Enter a valid bot token.");
            w.save(&[(&format!("{platform}TokenV2"), &vault::protect(token)?)])?;
        }
        "forgetBotToken" => {
            w.save(&[
                (&format!("{platform}TokenV2"), ""),
                (&format!("{platform}Token"), ""),
            ])?;
        }
        "saveIntegrationSetting" => {
            let value = &data["value"];
            let owner = || {
                value
                    .as_str()
                    .filter(|s| {
                        s.is_empty()
                            || s.len() <= 20
                                && !s.starts_with('0')
                                && s.bytes().all(|c| c.is_ascii_digit())
                    })
                    .map(String::from)
            };
            let alerts = || value.as_bool().map(|b| u8::from(b).to_string());
            let (field, stored) = match data["field"].as_str() {
                Some("owner") => ("Owner", owner()),
                Some("guild") if platform == "discord" => ("Guild", owner()),
                Some("goal_alerts") => ("GoalAlerts", alerts()),
                Some("failure_alerts") => ("FailureAlerts", alerts()),
                Some("report_minutes") => (
                    "ReportMinutes",
                    value
                        .as_u64()
                        .filter(|n| matches!(n, 0 | 5 | 15 | 30 | 60))
                        .map(|n| n.to_string()),
                ),
                _ => bail!("Unknown bot setting."),
            };
            if let Some(value) = stored {
                w.stage(&[(&format!("{platform}{field}"), &value)], false)?;
            }
        }
        _ => bail!("Unknown command"),
    }
    Ok(true.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_expose_existence_only() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut w = Workspace::open(dir.path())?;
        w.save(&[("telegramToken", "encrypted:opaque")])?;
        let mut data = json!({"platform":"telegram","field":"report_minutes","value":15});
        assert_eq!(settings(&w, "telegram")?["hasToken"], false);
        assert!(w.save(&[("telegramTokenV2", "plain")]).is_err());
        w.save(&[("telegramTokenV2", "encrypted:alyp1:opaque")])?;
        assert_eq!(w.text("telegramToken")?, "encrypted:opaque");
        handle(&mut w, "saveIntegrationSetting", &data)?;
        data["value"] = 14.into();
        handle(&mut w, "saveIntegrationSetting", &data)?;
        let reply = handle(&mut w, "integrationSettings", &json!({}))?;
        assert!(!reply.to_string().contains("opaque"));
        assert_eq!(reply["telegram"]["hasToken"], true);
        assert_eq!(reply["telegram"]["report_minutes"], 15);
        assert_eq!(reply["discord"]["hasToken"], false);
        handle(&mut w, "forgetBotToken", &data)?;
        assert_eq!(w.text("telegramToken")?, "");
        assert_eq!(w.text("telegramTokenV2")?, "");
        Ok(())
    }
}
