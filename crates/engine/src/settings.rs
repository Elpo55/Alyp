use crate::files;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;

pub type Point = [f64; 2];
pub type Region = [f64; 4];
pub type Controls = BTreeMap<String, Point>;
pub const TROPHY_REGION: Region = [0.36, 0.10, 0.64, 0.33];
pub const MENU_MAX_AGE: f64 = 2.5;
pub const BRAWL_BALL: &str = "brawl_ball";
pub const SOLO: &str = "solo_showdown";
pub const DUO: &str = "duo_showdown";
pub const TRIO: &str = "trio_showdown";
pub const GAME_MODES: [&str; 4] = [BRAWL_BALL, SOLO, DUO, TRIO];
pub const PRIORITIES: [&str; 5] = ["objectives", "opponents", "allies", "explore", "hold"];
pub const ABILITIES: [&str; 3] = ["super", "gadget", "hypercharge"];
pub const BUTTONS: [&str; 5] = ["move", "attack", "super", "gadget", "hypercharge"];
const POINTS: [Point; 5] = [
    [0.094, 0.833],
    [0.897, 0.734],
    [0.788, 0.816],
    [0.857, 0.916],
    [0.729, 0.916],
];

pub static CATALOG: LazyLock<HashMap<String, Value>> = LazyLock::new(|| {
    let rows: Vec<Value> = serde_json::from_str(include_str!("../../../assets/brawlers.json"))
        .expect("Invalid brawler catalog");
    rows.into_iter()
        .map(|row| (brawler_key(row["name"].as_str().unwrap()), row))
        .collect()
});

pub fn brawler_key(name: &str) -> String {
    if name.is_ascii() {
        let mut key = String::with_capacity(name.len());
        for b in name.bytes().filter(u8::is_ascii_alphanumeric) {
            key.push(b.to_ascii_lowercase() as char);
        }
        return key;
    }
    fold_case(name)
        .nfkd()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

pub(crate) fn fold_case(text: &str) -> String {
    unicase::UniCase::new(text).to_folded_case()
}

pub fn valid_tag(tag: &str) -> bool {
    (3..=20).contains(&tag.len()) && tag.bytes().all(|b| b"0289PYLQGRJCUV".contains(&b))
}

pub fn valid_name(name: &str) -> bool {
    name.chars().count() <= 40
        && name.chars().any(char::is_alphanumeric)
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || "_ &'’.-".contains(c))
}

pub fn valid_package(id: &str) -> bool {
    id.contains('.')
        && id.split('.').all(|segment| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}

pub fn catalog_name(name: &str) -> &str {
    CATALOG
        .get(&brawler_key(name))
        .and_then(|v| v["name"].as_str())
        .unwrap_or(name)
}

fn builtin(style: &str) -> bool {
    matches!(style, "balanced" | "survive" | "support" | "custom")
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Entry {
    pub brawler: String,
    pub matches: u64,
    pub style: String,
    pub reach: f64,
    pub wins: u64,
    pub trophies: u64,
    pub abilities: Vec<String>,
    pub projectile_speed: f64,
    pub lob: bool,
    pub super_reach: f64,
    pub super_lob: bool,
    pub hold_seconds: f64,
    pub retreat_range: f64,
    pub manual_selection: bool,
}

impl Default for Entry {
    fn default() -> Self {
        Self {
            brawler: String::new(),
            matches: 0,
            style: "balanced".into(),
            reach: 0.43,
            wins: 0,
            trophies: 0,
            abilities: ABILITIES.map(String::from).into(),
            projectile_speed: 0.,
            lob: false,
            super_reach: 0.43,
            super_lob: false,
            hold_seconds: 0.,
            retreat_range: 0.,
            manual_selection: false,
        }
    }
}

impl Entry {
    pub fn targeted(&self) -> bool {
        self.matches > 0 || self.wins > 0 || self.trophies > 0
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.projectile_speed.is_finite() && self.projectile_speed >= 0.,
            "Invalid projectile speed"
        );
        ensure!(
            (0.05..=2.).contains(&self.reach) && (0.05..=2.).contains(&self.super_reach),
            "Attack and Super range must be between 0.05 and 2"
        );
        ensure!(
            (0.0..=8.).contains(&self.hold_seconds),
            "Attack hold time must be between 0 and 8 seconds"
        );
        ensure!(
            (0.0..=2.).contains(&self.retreat_range),
            "Retreat range must be between 0 and 2"
        );
        ensure!(
            self.abilities
                .iter()
                .all(|a| ABILITIES.contains(&a.as_str())),
            "Unknown ability"
        );
        ensure!(
            self.brawler.is_empty() || valid_name(&self.brawler),
            "Invalid brawler name"
        );
        ensure!(
            !self.manual_selection || !self.brawler.is_empty(),
            "Manual selection requires a named brawler"
        );
        ensure!(
            builtin(&self.style) || self.style.starts_with("pyla:"),
            "Unknown playstyle {}",
            self.style
        );
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub provider: String,
    pub threads: usize,
    pub ocr_threads: usize,
    pub combat_fps: u32,
    pub menu_fps: u32,
    pub minutes: f64,
    pub confidence: f64,
    pub max_frame_age: f64,
    pub controls: Controls,
    pub queue: Vec<Entry>,
    pub trophy_region: Region,
    pub viewport: Region,
    pub capture: String,
    pub capture_max_dimension: u32,
    pub capture_bitrate: u32,
    pub input: String,
    pub package: String,
    pub record_trace: bool,
    pub record_fps: u32,
    pub record_limit_mb: u32,
    pub recover_game: bool,
    pub notify_goals: bool,
    pub reconnect_seconds: u32,
    pub frozen_screen_restart: u32,
    pub no_detections_restart: u32,
    pub play_again_on_win: bool,
    pub press_showdown_exit: bool,
    pub low_memory_cpu: bool,
    pub gpu_fp16: bool,
    pub resume_queue: bool,
    pub player_tag: String,
    pub game_mode: String,
    pub pyla_styles: BTreeMap<String, String>,
    pub custom_priorities: [String; 5],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_playstyle: Option<String>,
    pub brawler_playstyles: BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            provider: "auto".into(),
            threads: 4,
            ocr_threads: 2,
            combat_fps: 20,
            menu_fps: 4,
            minutes: 0.,
            confidence: 0.7,
            max_frame_age: 0.7,
            controls: BUTTONS.map(String::from).into_iter().zip(POINTS).collect(),
            queue: vec![Entry::default()],
            trophy_region: TROPHY_REGION,
            viewport: [0., 0., 1., 1.],
            capture: "auto".into(),
            capture_max_dimension: 0,
            capture_bitrate: 6_000_000,
            input: "auto".into(),
            package: "com.supercell.brawlstars".into(),
            record_trace: false,
            record_fps: 2,
            record_limit_mb: 128,
            recover_game: false,
            notify_goals: false,
            reconnect_seconds: 30,
            frozen_screen_restart: 60,
            no_detections_restart: 300,
            play_again_on_win: false,
            press_showdown_exit: true,
            low_memory_cpu: false,
            gpu_fp16: false,
            resume_queue: false,
            player_tag: String::new(),
            game_mode: "auto".into(),
            pyla_styles: BTreeMap::new(),
            custom_priorities: PRIORITIES.map(String::from),
            default_playstyle: None,
            brawler_playstyles: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub fn load(file: Option<&Path>) -> Result<Self> {
        let Some(file) = file else {
            return Ok(Self::default());
        };
        Self::parse(std::str::from_utf8(&files::read_limited(file, 1 << 20)?)?)
    }

    pub fn parse(raw: &str) -> Result<Self> {
        let data: Value = toml::from_str(raw.trim_start_matches('\u{feff}'))
            .map_err(|e: toml::de::Error| anyhow::anyhow!("Invalid profile. {}", e.message()))?;
        Self::from_value(data)
    }

    pub fn from_value(mut data: Value) -> Result<Self> {
        let root = data
            .as_object_mut()
            .context("The profile must contain TOML tables")?;
        if let Some(queue) = root.get_mut("queue") {
            let rows = queue
                .as_array_mut()
                .context("Each brawler needs its own [[queue]] table")?;
            let mut trio = !rows.is_empty();
            for row in rows {
                let row = row
                    .as_object_mut()
                    .context("Each brawler needs its own [[queue]] table")?;
                let flag = row.remove(TRIO).unwrap_or(Value::Bool(false));
                trio &= flag
                    .as_bool()
                    .context("Trio Showdown scoring must be a boolean")?;
                if let Some(name) = row.get("brawler").and_then(Value::as_str)
                    && let Some(details) = CATALOG
                        .get(&brawler_key(name))
                        .and_then(|b| b["combat"].as_object())
                {
                    for (key, value) in details {
                        row.entry(key).or_insert_with(|| value.clone());
                    }
                }
            }
            if trio {
                root.entry("game_mode").or_insert(TRIO.into());
            }
        }
        if let Some(input) = root.get_mut("controls") {
            let map = input
                .as_object_mut()
                .context("Controls must be a TOML table")?;
            for (key, point) in BUTTONS.into_iter().zip(POINTS) {
                map.entry(key).or_insert_with(|| json!(point));
            }
        }
        let mut settings: Self = serde_json::from_value(data)
            .map_err(|e| anyhow::anyhow!("Invalid profile settings: {e}"))?;
        settings.normalize()?;
        Ok(settings)
    }

    fn normalize(&mut self) -> Result<()> {
        ensure!(
            PRIORITIES
                .iter()
                .all(|p| self.custom_priorities.iter().any(|a| a == p)),
            "Custom playstyle priorities must contain each action once"
        );
        ensure!(
            self.pyla_styles.len() <= 32
                && self.pyla_styles.iter().all(|(name, code)| {
                    !name.trim().is_empty()
                        && !name.chars().any(char::is_control)
                        && name.chars().count() <= 80
                        && !matches!(name.as_str(), "__proto__" | "prototype" | "constructor")
                        && !code.trim().is_empty()
                        && code.len() <= 65536
                }),
            "Invalid Pyla playstyle library"
        );
        ensure!(
            self.game_mode == "auto" || GAME_MODES.contains(&self.game_mode.as_str()),
            "Unknown game mode"
        );
        let tag = self.player_tag.trim();
        self.player_tag = tag.strip_prefix('#').unwrap_or(tag).to_ascii_uppercase();
        ensure!(
            self.player_tag.is_empty() || valid_tag(&self.player_tag),
            "Invalid player tag"
        );
        ensure!(
            self.frozen_screen_restart <= 86400 && self.no_detections_restart <= 86400,
            "Restart intervals must be between 0 and 86400 seconds"
        );
        ensure!(
            self.reconnect_seconds <= 120,
            "ADB reconnect timeout must be between 0 and 120 seconds"
        );
        ensure!(
            (1..=3).contains(&self.ocr_threads),
            "Menu OCR threads must be between 1 and 3"
        );
        ensure!(
            (1..=10).contains(&self.record_fps),
            "Diagnostic recording requires 1-10 sampled FPS"
        );
        ensure!(
            (16..=1024).contains(&self.record_limit_mb),
            "Recording limit must be between 16 and 1024 MB"
        );
        ensure!(
            (1..=32).contains(&self.threads)
                && (1..=60).contains(&self.combat_fps)
                && (1..=10).contains(&self.menu_fps),
            "Threads must be 1-32, combat FPS 1-60 and menu FPS 1-10"
        );
        ensure!(
            matches!(
                self.provider.as_str(),
                "auto" | "cpu" | "cuda" | "dml" | "coreml" | "rocm" | "migraphx"
            ),
            "Unknown ONNX provider"
        );
        ensure!(
            self.capture_max_dimension == 0 || (320..=8192).contains(&self.capture_max_dimension),
            "Invalid capture size"
        );
        ensure!(
            (250_000..=64_000_000).contains(&self.capture_bitrate),
            "Invalid capture bitrate"
        );
        ensure!(
            matches!(self.capture.as_str(), "auto" | "video" | "snapshot")
                && matches!(self.input.as_str(), "auto" | "bridge" | "shell"),
            "Unknown capture or input mode"
        );
        ensure!(valid_package(&self.package), "Invalid Android package name");
        ensure!(
            self.minutes.is_finite()
                && self.minutes >= 0.
                && self.confidence > 0.
                && self.confidence < 1.,
            "Invalid duration or confidence threshold"
        );
        ensure!(
            (0.05..=5.).contains(&self.max_frame_age),
            "Maximum frame age must be between 0.05 and 5 seconds"
        );
        for [l, t, r, b] in [self.trophy_region, self.viewport] {
            ensure!(
                0. <= l && l < r && r <= 1. && 0. <= t && t < b && b <= 1.,
                "Invalid image region"
            );
        }
        ensure!(
            self.controls.len() == 5 && BUTTONS.iter().all(|&k| self.controls.contains_key(k)),
            "Invalid control names"
        );
        ensure!(
            self.controls
                .values()
                .flatten()
                .all(|v| (0.0..=1.).contains(v)),
            "Invalid control coordinates"
        );
        ensure!(
            !self.queue.is_empty(),
            "The queue must contain at least one brawler"
        );
        let allowed = |s: &str| {
            builtin(s)
                || s.strip_prefix("pyla:")
                    .is_some_and(|name| self.pyla_styles.contains_key(name))
        };
        ensure!(
            self.brawler_playstyles
                .iter()
                .all(|(k, s)| !k.is_empty() && *k == brawler_key(k) && allowed(s)),
            "Invalid brawler playstyle"
        );
        if !self.brawler_playstyles.is_empty() && self.default_playstyle.is_none() {
            self.default_playstyle = Some("balanced".to_owned());
        }
        if let Some(style) = &self.default_playstyle {
            ensure!(allowed(style), "Invalid default playstyle");
        }
        let len = self.queue.len();
        for (i, e) in self.queue.iter_mut().enumerate() {
            e.validate()?;
            if let Some(base) = &self.default_playstyle {
                e.style = self
                    .brawler_playstyles
                    .get(&brawler_key(&e.brawler))
                    .unwrap_or(base)
                    .clone();
            }
            if let Some(name) = e.style.strip_prefix("pyla:") {
                ensure!(
                    self.pyla_styles.contains_key(name),
                    "Missing imported playstyle: {name}"
                );
            }
            ensure!(
                self.combat_fps >= 2 || e.hold_seconds == 0.,
                "Charged attacks require at least 2 combat FPS"
            );
            ensure!(
                i + 1 == len || e.targeted(),
                "Only the last queue entry can run indefinitely"
            );
        }
        Ok(())
    }

    pub fn calibrate(&mut self, values: &Value) -> Result<()> {
        let points = values
            .as_array()
            .filter(|p| p.len() == 7)
            .context("Mark all seven calibration points")?;
        let labels = [
            "Top-left corner of the play area",
            "Bottom-right corner of the play area",
            "Movement joystick center",
            "Attack button center",
            "Super button center",
            "Gadget button center",
            "Hypercharge button center",
        ];
        let mut positions = [[0.; 2]; 7];
        for (i, p) in points.iter().enumerate() {
            let v: Point = serde_json::from_value(p.clone())
                .ok()
                .filter(|p: &Point| p.iter().all(|v| (0.0..=1.).contains(v)))
                .with_context(|| format!("{} must be inside the screenshot", labels[i]))?;
            positions[i] = v;
        }
        let [[x, y], [right, bottom], ..] = positions;
        ensure!(
            x < right && y < bottom,
            "The two corners must enclose the play area"
        );
        let mut controls = Controls::new();
        for (i, &key) in BUTTONS.iter().enumerate() {
            let [a, b] = positions[i + 2];
            ensure!(
                (x..=right).contains(&a) && (y..=bottom).contains(&b),
                "{} must be inside the game area",
                labels[i + 2]
            );
            controls.insert(key.into(), [(a - x) / (right - x), (b - y) / (bottom - y)]);
        }
        self.viewport = [x, y, right, bottom];
        self.controls = controls;
        Ok(())
    }

    pub fn save(&self, file: Option<&Path>) -> Result<String> {
        let mut table = toml::Table::try_from(self)?;
        if self.default_playstyle.is_none() {
            table.remove("brawler_playstyles");
        } else if let Some(rows) = table.get_mut("queue").and_then(toml::Value::as_array_mut) {
            for row in rows {
                if let Some(map) = row.as_table_mut() {
                    map.remove("style");
                }
            }
        }
        let raw = toml::to_string(&table)?;
        if let Some(path) = file {
            files::save(path, raw.as_bytes())?;
        }
        Ok(raw)
    }
}

fn count(value: &Value) -> Option<u64> {
    let Some(text) = value.as_str() else {
        return value.as_u64();
    };
    let text = text.trim();
    if text.is_empty() {
        return Some(0);
    }
    if !text.contains('_') {
        return text.parse().ok();
    }
    let digits = text.strip_prefix('+').unwrap_or(text);
    if digits.split('_').any(str::is_empty) {
        return None;
    }
    digits.replace('_', "").parse().ok()
}

fn previous_wins(value: &Value) -> Option<u64> {
    match value {
        Value::Null | Value::Bool(false) => Some(0),
        Value::Number(n) if n.as_f64() == Some(0.) => Some(0),
        Value::Array(values) if values.is_empty() => Some(0),
        Value::Object(values) if values.is_empty() => Some(0),
        _ => count(value),
    }
}

fn pyla_entry(row: &Value) -> Option<Value> {
    let name = row["brawler"].as_str()?.trim();
    let metric = row
        .get("type")
        .map_or(Some("trophies"), Value::as_str)?
        .trim()
        .to_ascii_lowercase();
    let mut goal = count(&row["push_until"])?;
    if name.is_empty() || goal == 0 || !matches!(metric.as_str(), "wins" | "trophies") {
        return None;
    }
    if metric == "wins" {
        let current = previous_wins(&row["wins"])?;
        if current >= goal {
            return Some(Value::Null);
        }
        goal -= current;
    }
    if !valid_name(name) {
        return None;
    }
    let mut result = json!({"brawler":name,metric:goal});
    if let Some(value) = row.get("automatically_pick") {
        let flag = value
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| value.to_string());
        if !matches!(
            flag.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ) {
            result["manual_selection"] = true.into();
        }
    }
    Some(result)
}

pub fn import_pyla_queue(path: &Path) -> Result<Value> {
    if path.metadata()?.len() > 1 << 20 {
        bail!("Choose a Pyla queue under 1 MB.");
    }
    let bytes = files::read_limited(path, 1 << 20)?;
    let input: Value =
        serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))
            .map_err(|_| anyhow::anyhow!("This file is not a valid Pyla JSON queue."))?;
    let rows = input
        .get("items")
        .unwrap_or(&input)
        .as_array()
        .filter(|r| r.len() <= 500)
        .context("A Pyla queue must be a list of up to 500 entries.")?;
    let mut result = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let entry = pyla_entry(row).with_context(|| {
            format!(
                "Pyla queue entry {} needs a brawler and a positive target.",
                i + 1
            )
        })?;
        if !entry.is_null() {
            result.push(entry);
        }
    }
    Ok(Value::Array(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_catalog_entry_can_round_trip_and_keep_individual_defaults() -> Result<()> {
        for row in CATALOG.values() {
            let s = Settings::parse(&format!("[[queue]]\nbrawler={}", row["name"]))?;
            assert_eq!(s.queue[0].matches, 0);
            assert_eq!(s.queue[0].abilities, ABILITIES);
            assert_eq!(s, Settings::parse(&s.save(None)?)?);
        }
        Ok(())
    }

    #[test]
    fn retains_custom_styles_and_migrates_old_trio_entries() -> Result<()> {
        let s = Settings::parse(
            "player_tag = '#qq2'
             default_playstyle = 'support'
             [brawler_playstyles]
             bull = 'survive'
             [[queue]]
             brawler = 'Colt'
             trophies = 1000
             trio_showdown = true
             [[queue]]
             brawler = 'BULL'
             trio_showdown = true",
        )?;
        assert_eq!(s.game_mode, TRIO);
        assert_eq!(s.player_tag, "QQ2");
        assert_eq!(s.queue[0].style, "support");
        assert_eq!(s.queue[1].style, "survive");
        assert_eq!(s.queue[0].reach, 0.50556);
        assert_eq!(s, Settings::parse(&s.save(None)?)?);
        Ok(())
    }

    #[test]
    fn malformed_profiles_are_not_silently_reset() {
        for raw in [
            "[[queue]]\n[[queue]]",
            "queue=[]",
            "confidence=nan",
            "confidence=true",
            "provider='other'",
            "threads=0",
            "viewport=[1,0,1,1]",
            "[controls]\nattack=[2,2]",
            "[[queue]]\nwins=-1",
            "[[queue]]\nstyle='pyla:missing'",
            "package='example;bad'",
            "fps=10",
            "[[queue]]\nunknown=true",
        ] {
            assert!(Settings::parse(raw).is_err(), "{raw}");
        }
    }

    #[test]
    fn calibrates_relative_to_the_cropped_viewport() -> Result<()> {
        let mut s = Settings::default();
        s.calibrate(&json!([
            [0.25, 0],
            [0.75, 1],
            [0.5, 0.5],
            [0.75, 0.6],
            [0.6, 0.6],
            [0.5, 0.6],
            [0.5, 0.7]
        ]))?;
        assert_eq!(s.controls["move"], [0.5, 0.5]);
        assert_eq!(s.controls["attack"], [1., 0.6]);
        assert_eq!(s, Settings::parse(&s.save(None)?)?);
        Ok(())
    }

    #[test]
    fn pyla_numbers_support_digit_separators_and_empty_progress() {
        for empty in [
            json!([]),
            json!({}),
            json!(false),
            json!(null),
            json!(""),
            json!(0.0),
        ] {
            let row = json!({"brawler":"Max", "type":"wins", "push_until":" 1_000 ", "wins":empty});
            assert_eq!(pyla_entry(&row), Some(json!({"brawler":"Max","wins":1000})));
        }
        for invalid in [
            json!("1_"),
            json!("_1"),
            json!("+_1"),
            json!("1__0"),
            json!([1]),
            json!(true),
        ] {
            assert_eq!(previous_wins(&invalid), None);
        }
    }

    #[test]
    fn imports_absolute_trophy_goals_and_remaining_wins() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let file = directory.path().join("old.json");
        files::save(
            &file,
            br#"{"items":[{"brawler":"Colt","push_until":"1000","trophies":707},
            {"brawler":"Bull","type":"wins","push_until":5,"wins":"2","automatically_pick":"no"},
            {"brawler":"Ash","type":"wins","push_until":3,"wins":3}]}"#,
        )?;
        assert_eq!(
            import_pyla_queue(&file)?,
            json!([{"brawler":"Colt","trophies":1000},{"brawler":"Bull","wins":3,"manual_selection":true}])
        );
        Ok(())
    }
}
