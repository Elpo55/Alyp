use crate::http;
use anyhow::{Result, ensure};
use parking_lot::Mutex;
use serde_json::Value;
use std::time::{Duration, Instant};

const REPO: &str = "sonREvenge/Alyp";

fn version(s: &str) -> Option<[u64; 3]> {
    let part = |text: &str| {
        if text.starts_with('0') && text.len() > 1 || !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        text.parse()
            .ok()
            .filter(|n: &u64| *n <= 9_007_199_254_740_991)
    };
    let mut parts = s.strip_prefix('v').unwrap_or(s).split('.');
    let result = [
        part(parts.next()?)?,
        part(parts.next()?)?,
        part(parts.next().unwrap_or("0"))?,
    ];
    parts.next().is_none().then_some(result)
}

fn newer(release: &Value, installed: &str) -> Option<String> {
    if release["draft"] != false || release["prerelease"] != false {
        return None;
    }
    let tag = release["tag_name"].as_str()?;
    (version(tag)? > version(installed)?).then(|| tag.to_owned())
}

async fn fetch() -> Result<Option<String>> {
    let response = http::client()?
        .get(format!(
            "https://api.github.com/repos/{REPO}/releases/latest"
        ))
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(8))
        .send()
        .await?;
    if response.status() == 404 {
        return Ok(None);
    }
    ensure!(response.status().is_success(), "Release check failed");
    let release = http::json(response, 512 * 1024).await?;
    Ok(newer(&release, env!("CARGO_PKG_VERSION")))
}

#[derive(Default)]
pub struct Updates(Mutex<Cache>);

#[derive(Default)]
struct Cache {
    last: Option<String>,
    due: Option<Instant>,
}

impl Updates {
    pub async fn check(&self) -> Option<String> {
        if std::env::var_os("ALYP_OFFLINE").is_some() {
            return None;
        }
        {
            let mut cache = self.0.lock();
            if cache.due.is_some_and(|t| t > Instant::now()) {
                return cache.last.clone();
            }
            cache.due = Some(Instant::now() + Duration::from_secs(300));
        }
        if let Ok(latest) = fetch().await {
            let mut cache = self.0.lock();
            cache.last = latest;
            cache.due = Some(Instant::now() + Duration::from_secs(3600));
        }
        self.0.lock().last.clone()
    }
    pub fn open(&self) -> Result<()> {
        let version = self.0.lock().last.clone();
        if let Some(version) = version {
            open::that_detached(format!("https://github.com/{REPO}/releases/tag/{version}"))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_announces_stable_newer_versions() {
        let mut raw = json!({"draft":false,"prerelease":false,"tag_name":"v1.1"});
        assert_eq!(newer(&raw, "1.0.49").as_deref(), Some("v1.1"));
        for tag in [
            "v2.00",
            "v1.0.9",
            "v1.0.11",
            "v9.0.1-test",
            "v2..",
            "v2.0.0/",
            "v20.1.1.1",
        ] {
            raw["tag_name"] = tag.into();
            assert_eq!(newer(&raw, "1.0.11"), None);
        }
        raw["tag_name"] = "v1.0.12".into();
        raw["prerelease"] = true.into();
        assert_eq!(newer(&raw, "1.0.11"), None);
    }
}
