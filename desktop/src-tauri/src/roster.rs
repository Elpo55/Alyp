use crate::{http, vault, workspace::Workspace};
pub use alyp_engine::settings::valid_tag;
use alyp_engine::settings::{brawler_key, valid_name};
use anyhow::{Result, bail, ensure};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Value, json};
use std::{collections::HashSet, time::Duration};
use tokio::sync::watch;

fn tag(data: &Value) -> String {
    let v = data["tag"].as_str().unwrap_or("").trim();
    v.strip_prefix('#').unwrap_or(v).to_ascii_uppercase()
}

fn validate(rows: &Value) -> Result<()> {
    let Some(rows) = rows.as_array().filter(|r| !r.is_empty()) else {
        bail!("The player response has no brawler roster.");
    };
    let mut keys = HashSet::with_capacity(rows.len());
    for row in rows {
        let name = row["name"].as_str().unwrap_or_default();
        let key = brawler_key(name);
        ensure!(
            valid_name(name)
                && row["trophies"]
                    .as_u64()
                    .is_some_and(|n| n <= 9_007_199_254_740_991),
            "The player response contains an invalid brawler. Refresh the roster to try again."
        );
        ensure!(
            keys.insert(key),
            "The player response contains duplicate brawlers. Refresh the roster to try again."
        );
    }
    Ok(())
}

pub fn snapshot(raw: &str) -> Value {
    let Ok(data) = serde_json::from_str::<Value>(raw) else {
        return Value::Null;
    };
    let tag = data["tag"].as_str().unwrap_or_default();
    if !valid_tag(tag) || validate(&data["roster"]).is_err() {
        return Value::Null;
    }
    let time = data["fetchedAt"]
        .as_str()
        .filter(|s| DateTime::parse_from_rfc3339(s).is_ok());
    json!({"tag":tag, "roster":data["roster"], "name":data["name"].as_str().unwrap_or_default(), "fetchedAt":time})
}

fn normalized(player: Value, requested: &str) -> Result<Value> {
    let returned = tag(&player);
    ensure!(
        !returned.is_empty(),
        "The player response is missing its tag."
    );
    ensure!(
        requested == returned,
        "The Brawl Stars API returned a different player."
    );
    validate(&player["brawlers"])?;
    let mut rows: Vec<_> = player["brawlers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let name = row["name"].as_str().unwrap().trim();
            let power = row["power"].as_u64().filter(|n| *n > 0);
            json!({"name":name,"power":power,"trophies":row["trophies"]})
        })
        .collect();
    rows.sort_by(|a, b| {
        b["trophies"]
            .as_u64()
            .cmp(&a["trophies"].as_u64())
            .then_with(|| a["name"].as_str().cmp(&b["name"].as_str()))
    });
    let name: String = player["name"]
        .as_str()
        .unwrap_or_default()
        .chars()
        .take(80)
        .collect();
    Ok(json!({
        "tag": requested,
        "name": name,
        "roster": rows,
        "fetchedAt": Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
    }))
}

pub const SUPERSEDED: &str = "Roster request superseded.";

pub struct RosterRequest {
    tag: String,
    goal: Option<u64>,
    token: String,
    supplied: bool,
    changes: watch::Receiver<()>,
}

impl RosterRequest {
    pub async fn fetch(&self) -> Result<Value> {
        self.until_changed(self.request()).await
    }

    async fn until_changed(&self, fetch: impl Future<Output = Result<Value>>) -> Result<Value> {
        let mut changes = self.changes.clone();
        tokio::select! {
            biased;
            _ = changes.changed() => bail!(SUPERSEDED),
            result = fetch => result,
        }
    }

    async fn request(&self) -> Result<Value> {
        ensure!(
            std::env::var_os("ALYP_OFFLINE").is_none(),
            "Roster refresh is disabled offline."
        );
        let response = http::client()?
            .get(format!(
                "https://api.brawlstars.com/v1/players/%23{}",
                self.tag
            ))
            .bearer_auth(&self.token)
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|error| {
                if error.is_timeout() {
                    anyhow::anyhow!("Brawl Stars took too long to respond. Try again.")
                } else {
                    anyhow::anyhow!("Could not reach the Brawl Stars API. Try again.")
                }
            })?;
        match response.status().as_u16() {
            200..=299 => {}
            401 | 403 => {
                bail!("Brawl Stars rejected the API key. Check the key and its allowed IP address.")
            }
            404 => bail!("Player tag not found."),
            429 => bail!("Brawl Stars API rate limit reached. Try again shortly."),
            _ => bail!("The Brawl Stars API is unavailable."),
        }
        let player = http::json(response, 1024 * 1024).await.map_err(|_| {
            anyhow::anyhow!(
                "The player response could not be read. Refresh the roster to try again."
            )
        })?;
        normalized(player, &self.tag)
    }
}

#[derive(Default)]
pub struct Roster {
    session_key: String,
    changes: watch::Sender<()>,
}

impl Roster {
    pub fn cancel(&mut self) {
        self.changes.send_replace(());
    }
    pub fn begin(&mut self, w: &Workspace, data: &Value) -> Result<RosterRequest> {
        self.cancel();
        let tag = tag(data);
        ensure!(valid_tag(&tag), "Enter a valid player tag.");
        let goal = data["goal"]
            .as_u64()
            .filter(|&n| (1..=9_007_199_254_740_991).contains(&n));
        ensure!(
            goal.is_some() || data.get("goal").is_none(),
            "Enter a positive trophy goal."
        );
        let given = data["token"].as_str().filter(|s| !s.is_empty());
        let token = if let Some(token) = given {
            token.to_owned()
        } else if !self.session_key.is_empty() {
            self.session_key.clone()
        } else {
            vault::read(&w.text("pushKeyV2")?, "Brawl Stars API key")?
        };
        ensure!(
            (1..=4096).contains(&token.len())
                && token
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
            "Enter a valid Brawl Stars API key."
        );
        Ok(RosterRequest {
            tag,
            goal,
            token,
            supplied: given.is_some(),
            changes: self.changes.subscribe(),
        })
    }
    pub fn complete(
        &mut self,
        w: &mut Workspace,
        req: RosterRequest,
        result: Result<Value>,
    ) -> Result<Value> {
        ensure!(matches!(req.changes.has_changed(), Ok(false)), SUPERSEDED);
        let value = result?;
        let raw = value.to_string();
        let goal = req.goal.map(|v| v.to_string());
        let mut patch = vec![("pushTag", req.tag.as_str()), ("pushRoster", raw.as_str())];
        if let Some(ref n) = goal {
            patch.push(("pushGoal", n));
        }
        let stored;
        if req.supplied {
            stored = if vault::available() {
                vault::protect(&req.token)?
            } else {
                String::new()
            };
            patch.push(("pushKeyV2", &stored));
        }
        w.save(&patch)?;
        if req.supplied {
            self.session_key = if vault::available() {
                String::new()
            } else {
                req.token
            };
        }
        Ok(value)
    }

    pub fn handle(&mut self, w: &mut Workspace, cmd: &str, data: &Value) -> Result<Value> {
        match cmd {
            "pushSettings" => {
                let tag = w.text("pushTag")?;
                let tag = if tag.is_empty() {
                    tag
                } else {
                    format!("#{tag}")
                };
                let goal = w
                    .text("pushGoal")?
                    .parse::<u64>()
                    .ok()
                    .filter(|&n| n <= 9_007_199_254_740_991)
                    .unwrap_or_default();
                let order = w.get("pushOrder")?.unwrap_or_else(|| "highest".into());
                Ok(json!({
                    "tag": tag,
                    "goal": goal,
                    "order": order,
                    "hasKey": !self.session_key.is_empty() || !w.text("pushKeyV2")?.is_empty(),
                    "snapshot": snapshot(&w.text("pushRoster")?),
                }))
            }
            "cachedRoster" => {
                let tag = tag(data);
                if !valid_tag(&tag) {
                    return Ok(Value::Null);
                }
                let cached = match w.roster(&tag)? {
                    Some(s) => s,
                    None => w.text("pushRoster")?,
                };
                let saved = snapshot(&cached);
                Ok(if saved["tag"] == tag {
                    saved
                } else {
                    Value::Null
                })
            }
            "savePushSettings" => {
                if data.get("tag").is_some() || data.get("goal").is_some() {
                    self.cancel();
                }
                let tag = tag(data);
                let mut patch = Vec::new();
                if valid_tag(&tag) || data["tag"] == "" {
                    patch.push(("pushTag", tag.as_str()));
                }
                let goal = data["goal"]
                    .as_u64()
                    .filter(|&n| n <= 9_007_199_254_740_991)
                    .map(|n| n.to_string());
                if let Some(ref n) = goal {
                    patch.push(("pushGoal", n.as_str()));
                }
                if let Some(order @ ("highest" | "lowest" | "name")) = data["order"].as_str() {
                    patch.push(("pushOrder", order));
                }
                w.stage(&patch, false)?;
                Ok(true.into())
            }
            "forgetPushKey" => {
                self.cancel();
                self.session_key.clear();
                w.save(&[("pushKeyV2", ""), ("pushKey", "")])?;
                Ok(true.into())
            }
            _ => bail!("Unknown command"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_wrong_players_duplicates_and_bad_values() {
        assert!(normalized(json!({"tag":"#PPP"}), "222").is_err());
        let mut player = json!({
            "tag": "#PPP",
            "brawlers": [{"name": "Édgar", "trophies": 1}, {"name": "EDGAR", "trophies": 5}]
        });
        assert!(normalized(player.clone(), "PPP").is_err());
        player["brawlers"][0]["name"] = json!("BULL");
        assert_eq!(
            normalized(player.clone(), "PPP").unwrap()["roster"][0]["name"],
            "EDGAR"
        );
        player["brawlers"][1]["trophies"] = json!(-1);
        assert!(normalized(player, "PPP").is_err());
    }
    #[tokio::test]
    async fn old_responses_cannot_replace_a_new_roster() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut w = Workspace::open(dir.path())?;
        let mut r = Roster::default();
        let old = r.begin(&w, &json!({"tag":"#PPP","token":"fake","goal":1000}))?;
        let fetch = old.until_changed(std::future::pending());
        let edit = async {
            tokio::task::yield_now().await;
            r.handle(&mut w, "savePushSettings", &json!({"tag":"#222"}))
        };
        let (response, edited) =
            tokio::time::timeout(Duration::from_secs(1), async { tokio::join!(fetch, edit) })
                .await?;
        edited?;
        assert_eq!(response.unwrap_err().to_string(), SUPERSEDED);
        assert!(r.complete(&mut w, old, Ok(json!({}))).is_err());
        assert_eq!(w.text("pushTag")?, "222");
        assert_eq!(w.get("pushKey")?, None);
        assert_eq!(w.get("pushKeyV2")?, None);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn saved_keys_survive_reopening_and_leave_the_other_version_usable() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut w = Workspace::open(dir.path())?;
        let mut roster = Roster::default();
        w.save(&[("pushKey", "encrypted:legacy")])?;
        let settings = roster.handle(&mut w, "pushSettings", &Value::Null)?;
        assert_eq!(settings["hasKey"], false);
        let request = roster.begin(&w, &json!({"tag": "PPP", "token": "test-key"}))?;
        let data = json!({"tag": "PPP", "roster": [{"name": "Bull", "trophies": 8}]});
        roster.complete(&mut w, request, Ok(data))?;
        drop(w);
        let mut w = Workspace::open(dir.path())?;
        let mut roster = Roster::default();
        assert_eq!(w.text("pushKey")?, "encrypted:legacy");
        assert!(!w.text("pushKeyV2")?.contains("test-key"));
        let settings = roster.handle(&mut w, "pushSettings", &Value::Null)?;
        assert_eq!(settings["hasKey"], true);
        assert!(!settings.to_string().contains("test-key"));
        let req = roster.begin(&w, &json!({"tag": "PPP"}))?;
        assert_eq!(req.token, "test-key");
        roster.handle(&mut w, "forgetPushKey", &Value::Null)?;
        assert!(roster.complete(&mut w, req, Ok(Value::Null)).is_err());
        assert!(w.text("pushKey")?.is_empty());
        assert!(w.text("pushKeyV2")?.is_empty());
        assert!(roster.begin(&w, &json!({"tag": "PPP"})).is_err());
        Ok(())
    }
}
