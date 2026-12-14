use super::*;
use http_body_util::{BodyExt, Full};
use hyper::{
    Request, Response,
    body::{Bytes, Incoming},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use std::convert::Infallible;
use tokio::{net::TcpListener, sync::mpsc};

pub(super) struct Observed {
    pub path: String,
    pub method: String,
    pub authorized: bool,
    pub body: Bytes,
}

impl Observed {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

pub(super) async fn server(responses: Vec<Value>) -> (Arc<str>, mpsc::Receiver<Observed>) {
    let socket = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let (tx, rx) = mpsc::channel(16);
    tokio::spawn(async move {
        for response in responses {
            let (stream, _) = socket.accept().await.unwrap();
            let tx = tx.clone();
            let handler = service_fn(move |req: Request<Incoming>| {
                let tx = tx.clone();
                let response = response.to_string();
                async move {
                    let path = req.uri().path().to_owned();
                    let method = req.method().to_string();
                    let authorized = req.headers().contains_key("authorization");
                    let body = req.into_body().collect().await.unwrap().to_bytes();
                    tx.send(Observed {
                        path,
                        method,
                        authorized,
                        body,
                    })
                    .await
                    .unwrap();
                    Ok::<_, Infallible>(Response::new(Full::new(Bytes::from(response))))
                }
            });
            http1::Builder::new()
                .keep_alive(false)
                .serve_connection(TokioIo::new(stream), handler)
                .await
                .unwrap();
        }
    });
    (url.into(), rx)
}

pub(super) fn bot(root: &Path, platform: &str) -> Result<Arc<Bot>> {
    let paths = Paths::isolated(root);
    let config = Config::parse(
        Platform::parse(platform)?,
        &json!({"guild":"99","owner":"42","token":"7:example","goal_alerts":true}),
        false,
    )?;
    let settings = Settings::default();
    let controller = Controller::new(paths.clone(), Some("mock"), settings)?;
    let status = Arc::new(Mutex::new(Status::new("mock".into(), &config)));
    let profile = Arc::new(RwLock::new(Arc::from(
        "[[queue]]\nbrawler='Shelly'\ntrophies=1000",
    )));
    Ok(Arc::new(Bot {
        paths,
        config,
        status,
        control: Control::new(controller, Some(profile), Arc::default(), Locale::default()),
    }))
}

use std::path::Path;

#[test]
fn rejects_missing_or_invalid_platform_settings() {
    let valid = json!({"owner":"42","token":"7:example","report_minutes":15});
    assert!(Config::parse(Platform::Telegram, &valid, false).is_ok());
    assert!(Config::parse(Platform::Discord, &valid, false).is_err());
    for (name, value) in [
        ("owner", json!("0")),
        ("owner", json!("1x")),
        ("token", json!("7:")),
        ("token", json!("7:/path")),
        ("report_minutes", json!(10)),
        ("report_minutes", json!("30")),
    ] {
        let mut data = valid.clone();
        data[name] = value;
        assert!(Config::parse(Platform::Telegram, &data, false).is_err());
    }
}

#[tokio::test]
async fn queue_uses_the_current_profile_and_pages_are_validated() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let bot = bot(folder.path(), "telegram")?;
    let first = bot.control.command(commands::Action::Queue(1)).await;
    assert_eq!(first.text, "1. Shelly (balanced)");
    let invalid = bot.control.command(commands::Action::Queue(2)).await;
    assert_eq!(invalid.text, "Choose a queue page between 1 and 1.");
    bot.control.language.set(Language::from_code("fr").unwrap());
    let first = bot.control.command(commands::Action::Queue(1)).await;
    assert_eq!(first.text, "1. Shelly (Équilibré)");
    let invalid = bot.control.command(commands::Action::Queue(0)).await;
    assert_eq!(invalid.text, "Choisissez une page entre 1 et 1.");
    Ok(())
}
