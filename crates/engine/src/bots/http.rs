use reqwest::{Client, RequestBuilder, multipart::Part};
use serde_json::Value;
use std::{sync::Arc, time::Duration};

#[derive(Clone, Copy, Debug)]
pub(super) struct Failure {
    pub code: u16,
    pub retry: Duration,
    pub unchanged: bool,
}

impl Failure {
    pub fn from(code: u16, value: &Value) -> Self {
        let seconds = value["retry_after"]
            .as_f64()
            .or_else(|| value["parameters"]["retry_after"].as_f64())
            .unwrap_or(1.)
            .clamp(1., 86400.);
        let unchanged = value["description"]
            .as_str()
            .is_some_and(|s| s.to_ascii_lowercase().contains("message is not modified"));
        Self {
            code,
            retry: Duration::from_secs_f64(seconds),
            unchanged,
        }
    }
    pub fn network() -> Self {
        Self {
            code: 502,
            retry: Duration::from_secs(2),
            unchanged: false,
        }
    }
    pub fn temporary(self) -> bool {
        self.code >= 500 || self.code == 429
    }
}

pub(super) fn client() -> reqwest::Result<Client> {
    Client::builder()
        .user_agent(concat!(
            "DiscordBot (https://github.com/sonREvenge/Alyp, ",
            env!("CARGO_PKG_VERSION"),
            ")"
        ))
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .https_only(true)
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(12))
        .build()
}

pub(super) fn photo(bytes: Arc<[u8]>) -> Part {
    Part::stream(hyper::body::Bytes::from_owner(bytes))
        .file_name("alyp.jpg")
        .mime_str("image/jpeg")
        .unwrap()
}

pub(super) async fn send(request: RequestBuilder) -> Result<Value, Failure> {
    let mut response = request.send().await.map_err(|_| Failure::network())?;
    let status = response.status();
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Failure::network())? {
        if body.len() + chunk.len() > 8 << 20 {
            return Err(Failure::network());
        }
        body.extend_from_slice(&chunk);
    }
    if status.as_u16() == 204 {
        return Ok(Value::Null);
    }
    let result = serde_json::from_slice::<Value>(&body);
    if !status.is_success() {
        return Err(Failure::from(status.as_u16(), &result.unwrap_or_default()));
    }
    result.map_err(|_| Failure::network())
}
