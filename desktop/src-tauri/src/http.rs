use anyhow::{Result, ensure};
use reqwest::{Client, Response, redirect::Policy};
use serde_json::Value;
use std::{sync::OnceLock, time::Duration};

pub fn client() -> Result<&'static Client> {
    static HTTP: OnceLock<Client> = OnceLock::new();
    if let Some(client) = HTTP.get() {
        return Ok(client);
    }
    let client = Client::builder()
        .user_agent(concat!("Alyp/", env!("CARGO_PKG_VERSION")))
        .redirect(Policy::none())
        .https_only(true)
        .connect_timeout(Duration::from_secs(5))
        .pool_idle_timeout(Duration::from_secs(20))
        .build()?;
    Ok(HTTP.get_or_init(|| client))
}

pub async fn json(mut response: Response, limit: usize) -> Result<Value> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(chunk.len() <= limit - body.len(), "Response too large");
        body.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&body)?)
}
