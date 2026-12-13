use crate::settings::{BRAWL_BALL, DUO, Point, Region, SOLO, TRIO, TROPHY_REGION};
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

pub const ALL: Region = [0., 0., 1., 1.];
pub const COLLECTION: [&str; 4] = [
    "brawlers",
    "combattants",
    "brawler collection",
    "collection de combattants",
];
pub const SEARCH: [&str; 4] = [
    "search",
    "rechercher",
    "search brawlers",
    "rechercher un combattant",
];
pub const DISMISS: [&str; 14] = [
    "continue",
    "proceed",
    "continuer",
    "suivant",
    "next",
    "exit",
    "quitter",
    "passer",
    "skip",
    "collect",
    "recuperer",
    "reclamer",
    "claim",
    "ok",
];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Word {
    pub text: String,
    pub point: Point,
    pub bounds: Region,
}

impl Word {
    pub fn inside(&self, [x1, y1, x2, y2]: Region) -> bool {
        (x1..=x2).contains(&self.point[0]) && (y1..=y2).contains(&self.point[1])
    }
    fn key(&self) -> String {
        self.text.replace(' ', "")
    }
    fn width(&self) -> f64 {
        self.bounds[2] - self.bounds[0]
    }
}

pub fn normalize(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let mut space = false;
    for ch in s.nfkd().flat_map(char::to_lowercase) {
        if is_combining_mark(ch) {
            continue;
        }
        if ch.is_ascii_alphanumeric() || ch == 'ß' {
            if space && !result.is_empty() {
                result.push(' ');
            }
            if ch == 'ß' {
                result.push_str("ss");
            } else {
                result.push(ch);
            }
            space = false;
        } else {
            space = true;
        }
    }
    result
}

pub fn find<'a>(words: &'a [Word], values: &[&str], bounds: Region) -> Option<&'a Word> {
    words
        .iter()
        .find(|w| values.contains(&w.text.as_str()) && w.inside(bounds))
}

pub fn intro(words: &[Word]) -> bool {
    let area = [0.73, 0.81, 1., 1.];
    if find(words, &["match starts in", "le match commence dans"], area).is_some()
        || find(words, &["match", "le match"], area).is_some()
            && find(words, &["starts in", "commence dans"], area).is_some()
    {
        return true;
    }
    let center = || words.iter().filter(|w| (0.38..=0.62).contains(&w.point[0]));
    center().any(|w| {
        let [x, y] = w.point;
        if !(0.40..=0.53).contains(&y) || w.bounds[3] - w.bounds[1] < 0.026 {
            return false;
        }
        let width = w.width();
        w.text == "vs" && width >= 0.035
            || width >= 0.28
                && matches!(
                    w.text.as_str(),
                    "brawl" | "braw1" | "brawi" | "braw" | "combat"
                )
            || width >= 0.10
                && center().any(|s| {
                    (y + 0.04..=y + 0.12).contains(&s.point[1])
                        && (s.point[0] - x).abs() <= 0.08
                        && s.width() >= 0.14
                        && s.text
                            .as_bytes()
                            .windows(3)
                            .any(|s| s.iter().all(u8::is_ascii_lowercase))
                })
    })
}

pub fn respawn(words: &[Word]) -> bool {
    static PROMPT: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r"^(?:back\s*in|respawning in|retour dans|reapparition dans)(?:\s*\d{1,2})?$",
        )
        .unwrap()
    });
    words
        .iter()
        .any(|w| w.inside([0.40, 0.30, 0.6, 0.49]) && PROMPT.is_match(&w.text))
}

fn ordered<'a>(words: impl Iterator<Item = &'a Word>) -> Vec<&'a Word> {
    let mut rows: Vec<_> = words.collect();
    rows.sort_by(|a, b| a.bounds[0].total_cmp(&b.bounds[0]));
    rows
}

fn following<'a>(first: &'a Word, words: &[&'a Word], overlap: f64) -> Vec<&'a Word> {
    let mut prev = first;
    let mut line = vec![];
    for &w in words {
        let [l, t, _, b] = w.bounds;
        if w.text.is_empty() || l <= first.bounds[0] {
            continue;
        }
        let [x, y, r, d] = prev.bounds;
        let h = (d - y).max(b - t);
        if h <= 0. || d.min(b) - y.max(t) < 0.65 * h {
            continue;
        }
        let width = (r - x) / prev.text.len().max(1) as f64;
        if !(-overlap * width..=2.5 * width).contains(&(l - r)) {
            break;
        }
        line.push(w);
        prev = w;
    }
    line
}

fn label<'a>(words: &'a [Word], keys: &[&str], area: Region) -> Option<&'a Word> {
    let words = words
        .iter()
        .filter(|w| w.inside(area) && !w.text.is_empty());
    let mut candidates = Vec::new();
    for w in words {
        let key = w.key();
        if keys.contains(&key.as_str()) {
            return Some(w);
        }
        candidates.push(w);
    }
    let mut sorted = None;
    for &first in &candidates {
        let mut prefix = first.key();
        if !keys.iter().any(|key| key.starts_with(&prefix)) {
            continue;
        }
        let row = sorted.get_or_insert_with(|| ordered(candidates.iter().copied()));
        for next in following(first, row, 0.5) {
            prefix.push_str(&next.key());
            if keys.contains(&prefix.as_str()) {
                return Some(first);
            }
            if !keys.iter().any(|key| key.starts_with(&prefix)) {
                break;
            }
        }
    }
    None
}

pub fn login(words: &[Word]) -> Option<Option<Point>> {
    const MESSAGES: [&str; 7] = [
        "connectionlost",
        "lostconnection",
        "idledisconnect",
        "connexionperdue",
        "pertedeconnexion",
        "pleasetrylogginginagain",
        "veuillezvousreconnecter",
    ];
    const BUTTONS: [&str; 8] = [
        "retrylogin",
        "reessayerlaconnexion",
        "sereconnecter",
        "reessayer",
        "reconnect",
        "reload",
        "reconnexion",
        "recharger",
    ];
    label(words, &MESSAGES, [0.2, 0.3, 0.78, 0.72])?;
    Some(label(words, &BUTTONS, [0.2, 0.49, 0.78, 0.72]).map(|w| w.point))
}

fn ambiguous_name<'a>(words: &'a [Word], key: &str, area: Region) -> Option<&'a Word> {
    let line = ordered(
        words
            .iter()
            .filter(|w| w.inside(area) && !w.text.is_empty()),
    );
    for &first in &line {
        let mut candidate = first.key();
        if !key.starts_with(&candidate) {
            continue;
        }
        let mut matched = candidate == key;
        for next in following(first, &line, 0.5) {
            candidate.push_str(&next.key());
            if candidate.len() > key.len() && crate::settings::CATALOG.contains_key(&candidate) {
                matched = false;
                break;
            }
            matched |= candidate == key;
        }
        if matched {
            return Some(first);
        }
    }
    None
}

pub fn brawler<'a>(words: &'a [Word], name: &str, area: Region, skin: bool) -> Option<&'a Word> {
    let key = normalize(name).replace(' ', "");
    if key.is_empty() {
        return None;
    }
    let exact = if crate::settings::CATALOG
        .keys()
        .any(|other| other.len() > key.len() && other.starts_with(&key))
    {
        ambiguous_name(words, &key, area)
    } else {
        label(words, &[&key], area)
    };
    exact.or_else(|| {
        if !skin {
            return None;
        }
        let suffix = format!(" {key}");
        words.iter().find(|w| {
            w.inside(area)
                && (w.text.ends_with(&suffix) || key.len() >= 4 && w.key().ends_with(&key))
        })
    })
}

pub fn friendly(words: &[Word]) -> bool {
    label(
        words,
        &["friendlybattle", "combatamical"],
        [0.25, 0.12, 0.75, 0.35],
    )
    .is_some()
}

pub fn trophies(words: &[Word], region: Region) -> Option<u64> {
    let mut numbers = words.iter().filter(|w| w.inside(region)).filter_map(|w| {
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        let value = if let Some((a, b)) = w.text.split_once(' ') {
            if a.len() > 2 || b.len() != 3 || !digits(a) || !digits(b) {
                return None;
            }
            w.key().parse().ok()?
        } else {
            if w.text.len() > 5 || !digits(&w.text) {
                return None;
            }
            w.text.parse::<u64>().ok()?
        };
        Some((w.point, value))
    });
    let mut first = numbers.next()?;
    let Some(mut other) = numbers.next() else {
        let badge = region == TROPHY_REGION
            && (0.52..=0.61).contains(&first.0[0])
            && (1..=11).contains(&first.1);
        return (!badge).then_some(first.1);
    };
    if numbers.next().is_some() || region != TROPHY_REGION {
        return None;
    }
    if other < first {
        std::mem::swap(&mut first, &mut other);
    }
    let ([x, y], count) = first;
    let ([bx, by], badge) = other;
    ((0.44..=0.55).contains(&x)
        && (0.52..=0.61).contains(&bx)
        && (0.04..=0.14).contains(&(bx - x))
        && (y - by).abs() <= 0.04
        && (1..=11).contains(&badge))
    .then_some(count)
}

pub fn result(words: &[Word], showdown: bool) -> Option<String> {
    for w in words.iter().filter(|w| w.point[1] <= 0.55) {
        let s = w.text.as_str();
        match s {
            "victory" | "victoire" => return Some("win".into()),
            "defeat" | "defaite" => return Some("loss".into()),
            "draw" | "egalite" | "match nul" => return Some("draw".into()),
            _ => {}
        }
        let number = |keys: &[&str]| keys.iter().find_map(|k| s.strip_prefix(k)).map(str::trim);
        if let Some(raw) = number(&["rank", "rang", "classement"]) {
            let digits = if raw.is_empty() {
                let row = ordered(words.iter().filter(|w| w.point[1] <= 0.55));
                following(w, &row, 0.5)
                    .first()
                    .map_or("", |w| w.text.as_str())
            } else {
                raw
            };
            if digits.len() <= 2
                && let Ok(rank @ 1..=99) = digits.parse::<u8>()
            {
                return Some(format!("rank-{rank}"));
            }
        }
        if showdown
            && w.inside([0.02, 0., 0.30, 0.15])
            && let Some(n) = number(&["ank", "nk", "k"])
            && (n == "10" || n.len() == 1 && matches!(n.parse::<u8>(), Ok(1..=9)))
            && find(words, &["exit", "quitter"], [0.75, 0.8, 1., 1.]).is_some()
        {
            return Some(format!("rank-{n}"));
        }
    }
    None
}

fn title(s: &str) -> Option<&'static str> {
    match s {
        "soloshowdown" | "showdownsolo" | "survivantsolo" => Some(SOLO),
        "duoshowdown" | "showdownduo" | "survivantduo" => Some(DUO),
        "trioshowdown" | "showdowntrio" | "survivanttrio" => Some(TRIO),
        _ => None,
    }
}

pub fn showdown(words: &[Word]) -> Option<&'static str> {
    let mut modes = std::collections::BTreeSet::new();
    let mut sorted = None;
    for w in words {
        if let Some(mode) = title(&w.key()) {
            modes.insert(mode);
        }
        let (head, suffix) = w.text.split_once(' ').unwrap_or((&w.text, ""));
        if !matches!(head, "solo" | "duo" | "trio" | "survivant" | "showdown") {
            continue;
        }
        let row = sorted.get_or_insert_with(|| ordered(words.iter()));
        if let Some(next) = following(w, row, suffix.len() as f64 + 0.5).first()
            && (suffix.is_empty() || next.text.starts_with(suffix) && next.bounds[0] < w.bounds[2])
            && let Some(mode) = title(&format!("{head}{}", next.text))
        {
            modes.insert(mode);
        }
    }
    if modes.len() == 1 {
        modes.first().copied()
    } else {
        None
    }
}

pub fn game_mode(words: &[Word]) -> Option<&'static str> {
    if label(words, &["brawlball"], ALL).is_some() {
        Some(BRAWL_BALL)
    } else {
        showdown(words)
    }
}

pub fn collection(words: &[Word]) -> bool {
    static COUNT: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\s*\d+\s+\d+$").unwrap());
    words.iter().any(|w| {
        w.inside([0., 0., 0.65, 0.15]) && COLLECTION.contains(&COUNT.replace(&w.text, "").as_ref())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn word(s: &str, x: f64, y: f64, w: f64) -> Word {
        Word {
            text: normalize(s),
            point: [x, y],
            bounds: [x - w * 0.5, y - 0.01, x + w * 0.5, y + 0.01],
        }
    }
    #[test]
    fn distinguishes_level_and_trophies() {
        let mut words = vec![word("8", 0.58, 0.2, 0.02)];
        assert_eq!(trophies(&words, TROPHY_REGION), None);
        words.push(word("1,036", 0.48, 0.2, 0.05));
        assert_eq!(trophies(&words, TROPHY_REGION), Some(1036));
        words.push(word("280", 0.42, 0.19, 0.05));
        assert_eq!(trophies(&words, TROPHY_REGION), None);
    }
    #[test]
    fn split_titles_and_confirmation() {
        let labels = [
            word("Trio", 0.35, 0.6, 0.1),
            word("Showdown", 0.52, 0.6, 0.2),
        ];
        assert_eq!(game_mode(&labels), Some(TRIO));
        let labels = [
            word("Connexion perdue", 0.5, 0.4, 0.3),
            word("Réessayer", 0.52, 0.55, 0.15),
        ];
        assert_eq!(login(&labels), Some(Some([0.52, 0.55])));
    }
}
