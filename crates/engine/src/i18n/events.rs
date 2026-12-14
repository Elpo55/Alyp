use super::Language;
use crate::settings::{CATALOG, brawler_key};
use serde::Deserialize;
use std::{borrow::Cow, collections::HashMap, sync::LazyLock};

#[derive(Deserialize)]
struct Events {
    aliases: HashMap<String, String>,
    templates: Vec<String>,
}

static EVENTS: LazyLock<Events> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../../locales/events.json"))
        .expect("Invalid Alyp events")
});

struct Pattern {
    key: &'static str,
    prefix: &'static str,
    field: &'static str,
    suffix: &'static str,
}

static PATTERNS: LazyLock<Vec<Pattern>> = LazyLock::new(|| {
    EVENTS
        .templates
        .iter()
        .map(|key| {
            let (prefix, rest) = key.split_once('{').expect("Missing event field");
            let (field, suffix) = rest.split_once('}').expect("Invalid event field");
            Pattern {
                key,
                prefix,
                field,
                suffix,
            }
        })
        .collect()
});

impl Language {
    pub fn event(self, raw: &str) -> Cow<'_, str> {
        if let Some(key) = EVENTS.aliases.get(raw) {
            return self.text(key).into();
        }
        if let Some(text) = self.lookup(raw) {
            return text.into();
        }
        if let Some(rank) = raw
            .strip_prefix("rank-")
            .filter(|s| (1..=2).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()))
        {
            return self.render("Rank {rank}", &[("rank", rank)]).into();
        }
        if let Some((addr, state)) = raw
            .strip_prefix("ADB reports ")
            .and_then(|s| s.strip_suffix('.'))
            .and_then(|s| s.split_once(" as "))
        {
            return self
                .render(
                    "ADB reports {addr} as {state}.",
                    &[("addr", addr), ("state", state)],
                )
                .into();
        }
        for pattern in PATTERNS.iter() {
            if let Some(value) = raw
                .strip_prefix(pattern.prefix)
                .and_then(|v| v.strip_suffix(pattern.suffix))
                .filter(|v| !v.is_empty())
            {
                let value = match pattern.field {
                    "brawler" => self.brawler(value),
                    "reason" => self.lookup(value).unwrap_or(value),
                    _ => value,
                };
                return self.render(pattern.key, &[(pattern.field, value)]).into();
            }
        }
        if !self.catalog().brawlers.is_empty()
            && raw.len() <= 80
            && CATALOG.contains_key(&brawler_key(raw))
        {
            return self.brawler(raw).into();
        }
        raw.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_technical_identifiers_and_translates_selection_errors() {
        let fr = Language::from_code("fr").unwrap();
        assert_eq!(fr.event("Vision ready (CUDA)"), "Détection prête (CUDA)");
        assert_eq!(
            fr.event("Touch service unavailable (service exited)"),
            "Service tactile indisponible (service arrêté)"
        );
        assert_eq!(
            fr.event("Select CROW in the lobby and confirm that name"),
            "Sélectionnez Corbac dans le salon, puis confirmez son nom"
        );
        assert_eq!(
            fr.event("Could not load {file}.png"),
            "Impossible de charger {file}.png"
        );
        assert_eq!(fr.event("Diagnostic @@{value}"), "Diagnostic @@{value}");
        assert_eq!(fr.event("trio-rank-3"), "3e place (égalité)");
        assert_eq!(fr.event("rank-7"), "Place : 7");
        assert_eq!(fr.event("win"), "Victoire");
        assert_eq!(fr.event("No active session"), "Aucune session en cours.");
        assert_eq!(fr.canonical("CORBAC").to_ascii_lowercase(), "crow");
    }
}
