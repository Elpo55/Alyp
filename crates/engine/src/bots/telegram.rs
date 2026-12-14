use super::{
    Bot, BotResult, GENERIC,
    alerts::Alerts,
    commands::{Action, COMMANDS, Message},
    http::{self, Failure},
};
use crate::i18n::Language;
use reqwest::{Client, multipart::Form};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{sync::watch, time::sleep};

fn descriptions(language: Language) -> impl Iterator<Item = (&'static str, &'static str)> {
    COMMANDS
        .into_iter()
        .chain([("id", "Show your Telegram ID"), ("help", "List commands")])
        .map(move |(name, key)| (name, language.text(key)))
}

fn help(language: Language) -> String {
    descriptions(language)
        .map(|(name, description)| {
            let usage = match name {
                "queue" => format!(" [{0}]", language.text("page")),
                "confirm" => format!(" <{0}>", language.text("brawler")),
                _ => String::new(),
            };
            format!("/{name}{usage} — {description}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[derive(PartialEq, Eq, Debug)]
enum Request {
    Text(String),
    Command(Action),
}

fn parse(message: &Value, owner: &str, language: Language) -> Option<(u64, Request)> {
    let chat = &message["chat"];
    let sender = message["from"]["id"].as_u64()?;
    if sender == 0
        || chat["type"] != "private"
        || chat["id"] != sender
        || message["from"]["is_bot"] == true
    {
        return None;
    }
    let text = message["text"].as_str()?.trim().strip_prefix('/')?;
    let (name, argument) = text
        .split_once(char::is_whitespace)
        .map_or((text, ""), |(n, a)| (n, a.trim()));
    let name = name.to_ascii_lowercase();
    if !argument.is_empty() && !matches!(name.as_str(), "queue" | "confirm") {
        return None;
    }
    let request = if name == "id" {
        Request::Text(language.render(
            "Your Telegram user ID is {sender}.",
            &[("sender", &sender.to_string())],
        ))
    } else if owner != sender.to_string() {
        return None;
    } else if name == "help" {
        Request::Text(help(language))
    } else if name == "queue" && !argument.is_empty() {
        if argument.len() > 9 || !argument.bytes().all(|b| b.is_ascii_digit()) {
            Request::Text(
                language
                    .text("Use /queue followed by a page number.")
                    .into(),
            )
        } else {
            Request::Command(Action::Queue(argument.parse().ok()?))
        }
    } else {
        Request::Command(Action::parse(&name, argument, 1)?)
    };
    Some((sender, request))
}

fn unpack(mut value: Value) -> Result<Value, Failure> {
    if value["ok"] == true && value.get("result").is_some() {
        return Ok(value["result"].take());
    }
    let code = value["error_code"]
        .as_u64()
        .and_then(|v| u16::try_from(v).ok())
        .filter(|v| *v >= 400)
        .unwrap_or(502);
    Err(Failure::from(code, &value))
}

#[derive(Clone)]
struct Api {
    client: Client,
    root: Arc<str>,
}

impl Api {
    async fn sync_menu(self, owner: u64, mut selected: watch::Receiver<Language>) {
        loop {
            let current = *selected.borrow_and_update();
            let commands = descriptions(current)
                .map(|(name, description)| json!({"command":name,"description":description}))
                .collect::<Vec<_>>();
            let request = json!({"scope":{"type":"chat","chat_id":owner},"commands":commands});
            for attempt in 0..3 {
                match self.call("setMyCommands", request.clone()).await {
                    Err(error) if error.temporary() && attempt < 2 => {
                        sleep(error.retry).await;
                        if selected.has_changed().unwrap_or(true) {
                            break;
                        }
                    }
                    _ => break,
                }
            }
            if selected.changed().await.is_err() {
                break;
            }
        }
    }

    async fn call(&self, method: &str, data: Value) -> Result<Value, Failure> {
        unpack(
            http::send(
                self.client
                    .post(format!("{}/{method}", self.root))
                    .json(&data),
            )
            .await?,
        )
    }

    async fn send(&self, id: u64, message: &Message) -> Result<Value, Failure> {
        if let Some(photo) = &message.photo {
            let mut form = Form::new()
                .text("chat_id", id.to_string())
                .part("photo", http::photo(photo.clone()));
            if !message.text.is_empty() {
                form = form.text(
                    "caption",
                    message.text.chars().take(1024).collect::<String>(),
                );
            }
            let request = self
                .client
                .post(format!("{}/sendPhoto", self.root))
                .multipart(form);
            return unpack(http::send(request).await?);
        }
        let text = message.text.chars().take(4000).collect::<String>();
        self.call("sendMessage", json!({"chat_id":id,"text":text}))
            .await
    }

    async fn report(&self, id: u64, message_id: u64, text: String) {
        let data = json!({"chat_id":id,"message_id":message_id,"text":text.chars().take(4000).collect::<String>()});
        for attempt in 0..2 {
            match self.call("editMessageText", data.clone()).await {
                Err(e) if e.code == 400 && !e.unchanged => {
                    let _ = self.send(id, &Message::new(text)).await;
                    return;
                }
                Err(e) if e.temporary() && attempt == 0 => sleep(e.retry).await,
                _ => return,
            }
        }
    }

    async fn handle(&self, bot: &Arc<Bot>, message: &Value) -> Result<(), Failure> {
        let Some((sender, command)) = parse(message, &bot.config.owner, bot.control.language.get())
        else {
            return Ok(());
        };
        let reply = match command {
            Request::Text(text) => Message::new(text),
            Request::Command(action) => bot.control.command(action).await,
        };
        let sent = self.send(sender, &reply).await?;
        if let Some(revision) = reply.starting
            && let Some(message_id) = sent["message_id"].as_u64()
        {
            let control = bot.control.clone();
            let api = self.clone();
            tokio::spawn(async move {
                let text = control.started(revision).await;
                api.report(sender, message_id, text).await;
            });
        }
        Ok(())
    }
}

struct Updates {
    started: i64,
    offset: i64,
}

impl Updates {
    fn take<'a>(&mut self, update: &'a Value) -> Option<&'a Value> {
        let id = update["update_id"].as_i64()?;
        if id < self.offset {
            return None;
        }
        self.offset = id.saturating_add(1);
        let message = update.get("message")?;
        (message["date"].as_i64()? >= self.started).then_some(message)
    }

    async fn receive(&mut self, api: &Api, bot: &Arc<Bot>) -> Result<(), Failure> {
        let updates = api
            .call(
                "getUpdates",
                json!({"offset":self.offset,"timeout":5,"allowed_updates":["message"]}),
            )
            .await?;
        bot.connected();
        for update in updates.as_array().ok_or_else(Failure::network)? {
            let Some(message) = self.take(update) else {
                continue;
            };
            if let Err(e) = api.handle(bot, message).await
                && !matches!(e.code, 400 | 403 | 404)
            {
                return Err(e);
            }
        }
        Ok(())
    }
}

struct PrivateChat {
    api: Api,
    owner: u64,
}

impl super::alerts::Delivery for PrivateChat {
    async fn send(&mut self, message: &Message) -> Result<(), Failure> {
        self.api.send(self.owner, message).await.map(|_| ())
    }
}

pub(super) async fn serve(bot: Arc<Bot>, client: Client, alerts: Alerts) -> BotResult {
    let api = Api {
        client,
        root: format!("https://api.telegram.org/bot{}", bot.config.token).into(),
    };
    let mut updates = Updates {
        started: chrono::Utc::now().timestamp(),
        offset: 0,
    };
    let mut delay = 1;
    let mut identified = false;
    if let Ok(owner) = bot.config.owner.parse::<u64>() {
        tokio::spawn(alerts.deliver(
            bot.clone(),
            PrivateChat {
                api: api.clone(),
                owner,
            },
        ));
    }
    loop {
        let result = if identified {
            updates.receive(&api, &bot).await
        } else {
            api.call("getMe", json!({})).await.map(|_| {
                bot.connected();
                identified = true;
                if let Ok(owner) = bot.config.owner.parse() {
                    tokio::spawn(
                        api.clone()
                            .sync_menu(owner, bot.control.language.subscribe()),
                    );
                }
            })
        };
        match result {
            Ok(()) => delay = 1,
            Err(e) if e.code == 401 => return Err("Telegram rejected the bot token."),
            Err(e) if e.code == 409 => {
                return Err(
                    "Telegram is receiving updates elsewhere. Stop the other bot instance or remove its webhook.",
                );
            }
            Err(e) if e.temporary() => {
                if e.code != 429 {
                    bot.reconnecting();
                }
                sleep(e.retry.max(Duration::from_secs(delay))).await;
                delay = (delay * 2).min(30);
            }
            Err(_) => return Err(GENERIC),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn private_menu_and_help_follow_language_changes() -> anyhow::Result<()> {
        let (root, mut calls) = crate::bots::tests::server(vec![
            json!({"ok":true,"result":true}),
            json!({"ok":true,"result":true}),
        ])
        .await;
        let api = Api {
            client: Client::builder().no_proxy().build()?,
            root,
        };
        let language = crate::i18n::Locale::default();
        let task = tokio::spawn(api.sync_menu(42, language.subscribe()));
        for (code, label) in [
            ("en", "Start the current queue"),
            ("fr", "Démarrer la file actuelle"),
        ] {
            let current = Language::from_code(code).unwrap();
            language.set(current);
            let call = tokio::time::timeout(Duration::from_secs(3), calls.recv())
                .await?
                .unwrap();
            assert_eq!(call.path, "/setMyCommands");
            let data = call.json();
            assert_eq!(data["scope"], json!({"type":"chat","chat_id":42}));
            assert_eq!(
                data["commands"][0],
                json!({"command":"start","description":label})
            );
            let help = help(current);
            for entry in data["commands"].as_array().unwrap() {
                assert!(help.contains(entry["description"].as_str().unwrap()));
            }
        }
        let update =
            json!({"chat":{"type":"private","id":42},"from":{"id":42},"text":"/queue xyz"});
        assert_eq!(
            parse(&update, "42", language.get()),
            Some((
                42,
                Request::Text("Indiquez le numéro de page après /queue.".into())
            ))
        );
        drop(language);
        tokio::time::timeout(Duration::from_secs(3), task).await??;
        Ok(())
    }

    #[tokio::test]
    async fn private_queue_and_photo_use_the_same_owner() -> anyhow::Result<()> {
        let folder = tempfile::tempdir()?;
        let bot = crate::bots::tests::bot(folder.path(), "telegram")?;
        let (root, mut calls) = crate::bots::tests::server(vec![
            json!({"ok":true,"result":{"message_id":1}}),
            json!({"ok":true,"result":true}),
        ])
        .await;
        let client = Client::builder().no_proxy().build()?;
        let api = Api { client, root };
        let update = json!({"chat":{"type":"private","id":42},"from":{"id":42},"text":"/queue"});
        api.handle(&bot, &update).await.unwrap();
        let call = calls.recv().await.unwrap();
        assert_eq!(call.path, "/sendMessage");
        assert_eq!(
            call.json(),
            json!({"chat_id":42,"text":"1. Shelly (balanced)"})
        );
        api.send(
            42,
            &Message {
                photo: Some(Arc::from(&b"jpeg"[..])),
                ..Message::new("Preview")
            },
        )
        .await
        .unwrap();
        let call = calls.recv().await.unwrap();
        assert_eq!(call.path, "/sendPhoto");
        let body = String::from_utf8_lossy(&call.body);
        assert!(body.contains("alyp.jpg") && body.contains("Preview") && body.contains("jpeg"));
        Ok(())
    }
    #[test]
    fn only_direct_messages_from_the_owner_can_run_commands() {
        let mut msg = json!({"chat":{"type":"private","id":123},"from":{"id":123},"text":"/start"});
        assert_eq!(
            parse(&msg, "123", Language::default()),
            Some((123, Request::Command(Action::Start)))
        );
        assert_eq!(parse(&msg, "456", Language::default()), None);
        msg["text"] = "/id".into();
        assert_eq!(
            parse(&msg, "456", Language::default()),
            Some((123, Request::Text("Your Telegram user ID is 123.".into())))
        );
        msg["text"] = "/queue 3".into();
        assert_eq!(
            parse(&msg, "123", Language::default()),
            Some((123, Request::Command(Action::Queue(3))))
        );
        msg["text"] = "/queue x".into();
        assert!(matches!(
            parse(&msg, "123", Language::default()),
            Some((_, Request::Text(_)))
        ));
        msg["text"] = "/confirm Larry & Lawrie".into();
        assert_eq!(
            parse(&msg, "123", Language::default()),
            Some((
                123,
                Request::Command(Action::Confirm("Larry & Lawrie".into()))
            ))
        );
        msg["chat"]["type"] = "group".into();
        assert!(parse(&msg, "123", Language::default()).is_none());
        msg["chat"]["type"] = "private".into();
        msg["chat"]["id"] = 456.into();
        assert!(parse(&msg, "123", Language::default()).is_none());
    }
    #[test]
    fn skips_old_or_duplicate_updates_and_honors_rate_limits() {
        let mut updates = Updates {
            started: 1234,
            offset: 0,
        };
        assert!(
            updates
                .take(&json!({"update_id":42,"message":{"date":1233}}))
                .is_none()
        );
        let next = json!({"update_id":43,"message":{"date":1234}});
        assert!(updates.take(&next).is_some());
        assert!(updates.take(&next).is_none());
        let failure = unpack(json!({"ok":false,"error_code":429,"parameters":{"retry_after":31}}))
            .unwrap_err();
        assert_eq!(failure.retry.as_secs(), 31);
        assert!(failure.temporary());
    }
}
