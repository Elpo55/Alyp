use super::{
    Bot, BotResult, GENERIC,
    alerts::Alerts,
    commands::{Action, Message, NAMES},
    http::{self, Failure},
    valid_id,
};
use futures_util::StreamExt;
use reqwest::{Client, RequestBuilder, multipart::Form};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::Semaphore,
    time::{sleep, timeout},
};
use twilight_gateway::{Intents, Message as Gateway, Shard, ShardId};

const ROOT: &str = "https://discord.com/api/v10";
const DENIED: &str = "Discord denied access. Check the server ID and bot permissions.";
const LOGIN: &str = "Discord rejected the bot token.";

fn definition() -> Value {
    let choices = NAMES.map(|name| json!({"name":name,"value":name}));
    json!({"type":1,"name":"alyp","description":"Control the local session","options":[
        {"type":3,"name":"action","description":"Action to perform","required":true,"choices":choices},
        {"type":3,"name":"brawler","description":"Name of the brawler selected in the lobby (confirm only)"},
        {"type":4,"name":"page","description":"Queue page to display (starts at 1)","min_value":1}
    ]})
}

fn payload(message: &Message) -> Value {
    let mut payload = json!({"allowed_mentions":{"parse":[]}});
    if !message.text.is_empty() {
        payload["content"] = message.text.chars().take(2000).collect::<String>().into();
    }
    if message.photo.is_some() {
        payload["attachments"] = json!([{"id":0,"filename":"alyp.jpg"}]);
    }
    payload
}

fn attach(request: RequestBuilder, message: &Message) -> RequestBuilder {
    let body = payload(message);
    if let Some(photo) = &message.photo {
        request.multipart(
            Form::new()
                .text("payload_json", body.to_string())
                .part("files[0]", http::photo(photo.clone())),
        )
    } else {
        request.json(&body)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Request {
    Denied,
    Command(Action),
}

fn parse(data: &Value, owner: &str, guild: &str) -> Option<Request> {
    if data["type"] != 2 || data["data"]["name"] != "alyp" {
        return None;
    }
    if data["guild_id"] != guild || data["member"]["user"]["id"] != owner {
        return Some(Request::Denied);
    }
    let options = data["data"]["options"].as_array()?;
    let option = |name: &str| {
        options
            .iter()
            .find(|o| o["name"] == name)
            .map(|v| &v["value"])
    };
    let name = option("action")?.as_str()?;
    let brawler = option("brawler")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let page = option("page").map_or(Some(1), Value::as_u64)?;
    Action::parse(name, brawler, usize::try_from(page).ok()?).map(Request::Command)
}

#[derive(Clone)]
struct Api {
    client: Client,
    root: Arc<str>,
    bot: Arc<Bot>,
}

impl Api {
    fn post(&self, path: &str) -> RequestBuilder {
        self.client
            .post(format!("{}{path}", self.root))
            .header("Authorization", format!("Bot {}", self.bot.config.token))
    }

    async fn register(&self, app: &str) -> BotResult {
        if !valid_id(app) {
            return Err(GENERIC);
        }
        let endpoint = format!(
            "/applications/{app}/guilds/{}/commands",
            self.bot.config.guild
        );
        let mut delay = 1;
        loop {
            match http::send(self.post(&endpoint).json(&definition())).await {
                Ok(_) => return Ok(()),
                Err(e) if e.code == 401 => return Err(LOGIN),
                Err(e) if matches!(e.code, 403 | 404) => return Err(DENIED),
                Err(e) if e.temporary() => {
                    self.bot.reconnecting();
                    sleep(e.retry.max(Duration::from_secs(delay))).await;
                    delay = (delay * 2).min(30);
                }
                Err(_) => return Err(GENERIC),
            }
        }
    }

    async fn dm(&self, channel: &mut Option<String>, message: &Message) -> Result<(), Failure> {
        if channel.is_none() {
            let body = json!({"recipient_id":self.bot.config.owner});
            let value = http::send(self.post("/users/@me/channels").json(&body)).await?;
            *channel = Some(
                value["id"]
                    .as_str()
                    .filter(|s| valid_id(s))
                    .ok_or_else(Failure::network)?
                    .to_owned(),
            );
        }
        let id = channel.as_deref().unwrap();
        let request = self.post(&format!("/channels/{id}/messages"));
        http::send(attach(request, message)).await?;
        Ok(())
    }

    async fn edit(&self, path: &str, message: &Message) -> Result<(), Failure> {
        let send = || http::send(attach(self.client.patch(path), message));
        match send().await {
            Err(e) if e.temporary() && e.retry < Duration::from_secs(30) => {
                sleep(e.retry).await;
                send().await?;
            }
            result => {
                result?;
            }
        }
        Ok(())
    }

    async fn interaction(&self, data: Value, request: Request) -> Result<(), Failure> {
        let id = data["id"]
            .as_str()
            .filter(|v| valid_id(v))
            .ok_or_else(Failure::network)?;
        let app = data["application_id"]
            .as_str()
            .filter(|v| valid_id(v))
            .ok_or_else(Failure::network)?;
        let code = data["token"]
            .as_str()
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 1024
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b".:_-".contains(&b))
            })
            .ok_or_else(Failure::network)?;
        let endpoint = format!("{}/interactions/{id}/{code}/callback", self.root);
        let callback = self
            .client
            .post(endpoint)
            .timeout(Duration::from_millis(2700));
        let Request::Command(action) = request else {
            http::send(callback.json(&json!({
                "type": 4,
                "data": {
                    "flags": 64,
                    "content": "Access denied.",
                    "allowed_mentions": {"parse": []},
                },
            })))
            .await?;
            return Ok(());
        };
        http::send(callback.json(&json!({"type":5,"data":{"flags":64}}))).await?;
        let original = format!("{}/webhooks/{app}/{code}/messages/@original", self.root);
        let mut message = self.bot.control.command(action).await;
        if let Some(revision) = message.starting.take() {
            let _ = self.edit(&original, &message).await;
            let startup = self.bot.control.started(revision);
            tokio::pin!(startup);
            message = if let Ok(text) = timeout(Duration::from_secs(60), &mut startup).await {
                Message::new(text)
            } else {
                let still = format!(
                    "Alyp is still starting on {}. Use /alyp action:status for progress.",
                    self.bot.control.serial
                );
                let _ = self.edit(&original, &Message::new(still)).await;
                let Ok(text) = timeout(Duration::from_secs(760), startup).await else {
                    return Ok(());
                };
                Message::new(text)
            };
        }
        self.edit(&original, &message).await
    }
}

struct DirectMessages {
    api: Api,
    channel: Option<String>,
}

impl super::alerts::Delivery for DirectMessages {
    async fn send(&mut self, message: &Message) -> Result<(), Failure> {
        self.api.dm(&mut self.channel, message).await
    }
}

pub(super) async fn serve(bot: Arc<Bot>, client: Client, alerts: Alerts) -> BotResult {
    let api = Api {
        client,
        root: ROOT.into(),
        bot: bot.clone(),
    };
    tokio::spawn(alerts.deliver(
        bot.clone(),
        DirectMessages {
            api: api.clone(),
            channel: None,
        },
    ));
    let mut shard = Shard::new(ShardId::ONE, bot.config.token.clone(), Intents::empty());
    let slots = Arc::new(Semaphore::new(8));
    let mut registered = false;
    let (result, mut registration) = tokio::sync::mpsc::channel(1);
    let mut started = false;
    let mut online = false;
    loop {
        let next = tokio::select! {
            message = shard.next() => message,
            Some(sync) = registration.recv() => {
                sync?;
                registered = true;
                if online {
                    bot.connected();
                }
                continue;
            }
        };
        let text = match next {
            Some(Ok(Gateway::Text(text))) => text,
            Some(Ok(Gateway::Close(Some(frame)))) if frame.code == 4004 => return Err(LOGIN),
            Some(_) => {
                online = false;
                bot.reconnecting();
                continue;
            }
            None => return Err(GENERIC),
        };
        let Ok(mut event) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        match event["t"].as_str() {
            Some("READY" | "RESUMED") => {
                online = true;
                if !started && let Some(app) = event["d"]["application"]["id"].as_str() {
                    started = true;
                    let result = result.clone();
                    let api = api.clone();
                    let app = app.to_owned();
                    tokio::spawn(async move {
                        let _ = result.send(api.register(&app).await).await;
                    });
                }
                if registered {
                    bot.connected();
                }
            }
            Some("INTERACTION_CREATE") => {
                let data = event["d"].take();
                if let Some(command) = parse(&data, &bot.config.owner, &bot.config.guild)
                    && let Ok(permit) = slots.clone().try_acquire_owned()
                {
                    let api = api.clone();
                    tokio::spawn(async move {
                        let _permit = permit;
                        let _ = api.interaction(data, command).await;
                    });
                }
            }
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn private_commands_and_alerts_use_different_endpoints() -> anyhow::Result<()> {
        let folder = tempfile::tempdir()?;
        let bot = crate::bots::tests::bot(folder.path(), "discord")?;
        let (root, mut calls) = crate::bots::tests::server(vec![
            json!({}),
            json!({}),
            json!({}),
            json!({"id":"34"}),
            json!({}),
        ])
        .await;
        let api = Api {
            client: Client::builder().no_proxy().build()?,
            root,
            bot,
        };
        api.register("120").await.unwrap();
        let registration = calls.recv().await.unwrap();
        assert!(registration.authorized);
        assert_eq!(registration.path, "/applications/120/guilds/99/commands");
        assert_eq!(registration.json(), definition());
        api.interaction(
            json!({"application_id":"120","id":"17","token":"sample"}),
            Request::Command(Action::Queue(1)),
        )
        .await
        .unwrap();
        let ack = calls.recv().await.unwrap();
        assert_eq!(ack.json(), json!({"type":5,"data":{"flags":64}}));
        assert!(!ack.authorized);
        let edit = calls.recv().await.unwrap();
        assert_eq!(edit.method, "PATCH");
        assert_eq!(edit.path, "/webhooks/120/sample/messages/@original");
        assert_eq!(edit.json()["content"], "1. Shelly (balanced)");
        assert!(!edit.authorized);
        let mut channel = None;
        api.dm(&mut channel, &Message::new("Goal reached."))
            .await
            .unwrap();
        let dm = calls.recv().await.unwrap();
        assert_eq!(dm.json()["recipient_id"], "42");
        let message = calls.recv().await.unwrap();
        assert_eq!(message.path, "/channels/34/messages");
        assert_eq!(message.json()["allowed_mentions"]["parse"], json!([]));
        assert!(dm.authorized && message.authorized);
        Ok(())
    }
    #[test]
    fn checks_the_server_and_the_owner_before_running_any_command() {
        let mut event = json!({"type":2,"guild_id":"11","member":{"user":{"id":"22"}},"data":{"name":"alyp","options":[
            {"name":"action","value":"queue"},{"name":"page","value":2}
        ]}});
        assert_eq!(
            parse(&event, "22", "11"),
            Some(Request::Command(Action::Queue(2)))
        );
        assert_eq!(parse(&event, "33", "11"), Some(Request::Denied));
        assert_eq!(parse(&event, "22", "33"), Some(Request::Denied));
        event["data"]["name"] = "other".into();
        assert_eq!(parse(&event, "22", "11"), None);
        assert_eq!(
            definition()["options"][0]["choices"]
                .as_array()
                .unwrap()
                .len(),
            9
        );
        assert_eq!(
            payload(&Message::new("@everyone"))["allowed_mentions"]["parse"],
            json!([])
        );
    }
}
