use crate::settings::{brawler_key, catalog_name};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::OnceLock;
use tokio::sync::watch;

mod events;

#[derive(Deserialize)]
struct Catalog {
    messages: HashMap<String, Value>,
    brawlers: HashMap<String, String>,
    runtime: HashMap<String, String>,
}

struct Source {
    code: &'static str,
    json: &'static str,
    catalog: OnceLock<Catalog>,
}

macro_rules! languages {
    ($($code:literal),+) => {
        static SOURCES: [Source; [$($code),+].len()] = [$(Source {
            code: $code,
            json: include_str!(concat!("../../../../locales/", $code, ".json")),
            catalog: OnceLock::new(),
        }),+];
    };
}

languages!(
    "en", "de", "es", "fr", "it", "ja", "ko", "pl", "pt-BR", "ru", "tr"
);

#[derive(Clone, Copy)]
pub struct Language(&'static Source);

impl Default for Language {
    fn default() -> Self {
        Self(&SOURCES[0])
    }
}

#[derive(Clone)]
pub struct Locale(watch::Sender<Language>);

impl Default for Locale {
    fn default() -> Self {
        Self::new(Language::default())
    }
}

impl Locale {
    pub fn new(language: Language) -> Self {
        Self(watch::channel(language).0)
    }

    pub fn get(&self) -> Language {
        *self.0.borrow()
    }

    pub fn set(&self, language: Language) {
        self.0.send_if_modified(|current| {
            if current.code() == language.code() {
                return false;
            }
            *current = language;
            true
        });
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<Language> {
        self.0.subscribe()
    }
}

impl Language {
    pub fn from_code(code: &str) -> Option<Self> {
        SOURCES.iter().find(|source| source.code == code).map(Self)
    }

    pub fn code(self) -> &'static str {
        self.0.code
    }

    pub fn json(self) -> &'static str {
        self.0.json
    }

    pub(crate) fn command_labels() -> impl Iterator<Item = (&'static str, HashMap<String, String>)>
    {
        #[derive(Deserialize)]
        struct Labels {
            runtime: HashMap<String, String>,
        }
        SOURCES.iter().skip(1).map(|src| {
            let labels: Labels = serde_json::from_str(src.json).expect("Invalid Alyp translations");
            (src.code, labels.runtime)
        })
    }

    fn catalog(self) -> &'static Catalog {
        self.0
            .catalog
            .get_or_init(|| serde_json::from_str(self.json()).expect("Invalid Alyp translations"))
    }

    fn lookup(self, key: &str) -> Option<&'static str> {
        let catalog = self.catalog();
        catalog
            .runtime
            .get(key)
            .map(String::as_str)
            .or_else(|| catalog.messages.get(key).and_then(Value::as_str))
    }

    pub fn text(self, key: &str) -> &str {
        self.lookup(key)
            .unwrap_or_else(|| key.split_once("@@").map_or(key, |(label, _)| label))
    }

    pub(crate) fn render(self, key: &str, values: &[(&str, &str)]) -> String {
        interpolate(self.text(key), values)
    }

    pub fn brawler(self, name: &str) -> &str {
        if name.is_empty() {
            return self.text("Current brawler");
        }
        self.catalog()
            .brawlers
            .get(&brawler_key(name))
            .map_or(name, String::as_str)
    }

    pub fn canonical(self, name: &str) -> &str {
        let key = brawler_key(name);
        if crate::settings::CATALOG.contains_key(&key) {
            return name;
        }
        self.catalog()
            .brawlers
            .iter()
            .find(|(_, label)| brawler_key(label) == key)
            .map_or(name, |(id, _)| catalog_name(id))
    }

    pub(crate) fn playstyle(self, style: &str) -> &str {
        match style {
            "balanced" => self.text("Balanced"),
            "support" => self.text("Support"),
            "survive" => self.text("Survival"),
            "custom" => self.text("Custom@@playstyle"),
            other => other.strip_prefix("pyla:").unwrap_or(other),
        }
    }

    fn plural(self, n: u64) -> &'static str {
        match self.code() {
            "ja" | "ko" => "other",
            "fr" | "pt-BR" if n == 0 => "one",
            "ru" if n % 10 == 1 && n % 100 != 11 => "one",
            _ if n == 1 => "one",
            "ru" | "pl" if (2..=4).contains(&(n % 10)) && !(12..=14).contains(&(n % 100)) => "few",
            "ru" | "pl" => "many",
            _ => "other",
        }
    }

    pub(crate) fn count(self, key: &str, n: u64) -> String {
        let value = self.catalog().messages.get(key);
        let text = value
            .and_then(|v| {
                v.as_str()
                    .or_else(|| v[self.plural(n)].as_str())
                    .or_else(|| v["other"].as_str())
            })
            .unwrap_or(key);
        text.replace("{count}", &n.to_string())
    }

    pub fn goal(self, name: &str, metric: &str, target: u64) -> String {
        if self.code() == "en" {
            return crate::history::matches::goal_message(name, metric, target);
        }
        let label = match metric {
            "wins" => "{count} wins",
            "matches" => "{count} matches",
            _ => "{count} trophies",
        };
        format!("{} ({})", self.brawler(name), self.count(label, target))
    }
}

fn interpolate(template: &str, values: &[(&str, &str)]) -> String {
    let mut output = String::with_capacity(template.len());
    let mut rest = template;
    while let Some((prefix, tail)) = rest.split_once('{')
        && let Some((key, suffix)) = tail.split_once('}')
    {
        output.push_str(prefix);
        if let Some((_, value)) = values.iter().find(|(k, _)| *k == key) {
            output.push_str(value);
        } else {
            output.push('{');
            output.push_str(key);
            output.push('}');
        }
        rest = suffix;
    }
    output.push_str(rest);
    output
}
