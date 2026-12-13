use super::{Scene, Tick};
use crate::{
    child::{Lines, companion},
    files, hud,
    settings::{CATALOG, Point, Region, brawler_key},
    vision::{Detection, GAS, Terrain},
};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

const MAX_BYTES: u64 = 64 * 1024;

pub fn import(path: &Path) -> Result<Value> {
    ensure!(
        path.extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("pyla")),
        "Choose a .pyla playstyle"
    );
    let raw = files::read_limited(path, MAX_BYTES).context("Playstyles must be under 64 KiB")?;
    let text = std::str::from_utf8(&raw)?.trim_start_matches('\u{feff}');
    const INVALID: &str = "Expected a Pyla JSON header with a name, followed by a script";
    let (meta, code) = text.split_once('\n').context(INVALID)?;
    let value: Value = serde_json::from_str(meta).context(INVALID)?;
    let name = value["name"].as_str().context(INVALID)?.trim();
    ensure!(
        !name.is_empty()
            && name.chars().count() <= 80
            && !name
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() && c != ' ')
            && !matches!(name, "__proto__" | "prototype" | "constructor")
            && !code.trim().is_empty(),
        INVALID
    );
    start(code).context("Invalid playstyle")?;
    Ok(json!({"name":name,"code":code}))
}

fn response(worker: &mut Lines, deadline: Instant) -> Result<Value> {
    let message = worker.recv(deadline.saturating_duration_since(Instant::now()))?;
    if let Some(error) = message["error"].as_str() {
        bail!("{error}");
    }
    Ok(message)
}

fn start(source: &str) -> Result<Lines> {
    ensure!(
        source.len() <= MAX_BYTES as usize,
        "Playstyles must be under 64 KiB"
    );
    let mut cmd = companion("alyp-style")?;
    let mut worker = Lines::spawn(&mut cmd, 16 * 1024)?;
    worker.send(source)?;
    ensure!(
        response(&mut worker, Instant::now() + Duration::from_secs(3))? == true,
        "Invalid playstyle"
    );
    Ok(worker)
}

pub(crate) fn check_worker() -> Result<()> {
    start("movement = (0, 0)")?;
    Ok(())
}

#[derive(Serialize)]
struct Geometry {
    walls: Vec<Region>,
    bushes: Vec<Region>,
}

fn rectangles(terrain: &Terrain, ratio: f64, accept: impl Fn(u8) -> bool) -> Vec<Region> {
    let cols = ((40. * ratio).round_ties_even() as usize).clamp(12, 1024);
    let scale = 1080. * ratio / cols as f64;
    let mut boxes: Vec<Region> = Vec::new();
    let mut active = BTreeMap::new();
    for y in 0..40 {
        let mut next = BTreeMap::new();
        let mut x = 0;
        let row = (y * terrain.h / 40) * terrain.w;
        let tile = |x: usize| accept(terrain.data[row + x * terrain.w / cols]);
        while x < cols {
            if !tile(x) {
                x += 1;
                continue;
            }
            let left = x;
            while x < cols && tile(x) {
                x += 1;
            }
            let index = active.get(&(left, x)).copied().unwrap_or_else(|| {
                boxes.push([left as f64 * scale, (y * 27) as f64, x as f64 * scale, 0.]);
                boxes.len() - 1
            });
            boxes[index][3] = ((y + 1) * 27) as f64;
            next.insert((left, x), index);
        }
        active = next;
    }
    boxes
}

fn gas_counts(tick: &Tick, player: &Detection, threshold: f64, radius: f64) -> Value {
    let mut counts = [0usize; 4];
    let mask = tick.terrain.filter(|m| {
        !tick.ball && (tick.showdown || tick.settings.game_mode == "auto") && m.data.contains(&GAS)
    });
    if tick.showdown || mask.is_some() {
        let frame = tick.frame;
        let (w, h) = mask.map_or((frame.w, frame.h), |m| (m.w, m.h));
        let scale = h as f64 / 1080.;
        let [l, _, r, b] = player.bounds;
        let x = ((l + r) * w as f64 * 0.5).round_ties_even() as usize;
        let y = (b * h as f64 - 53. * scale).round_ties_even() as usize;
        let extent = ((0.5 + radius.clamp(0., 10.)) * 106. * scale).round_ties_even() as usize;
        let color = hud::Hsv(30, 57, 90, 114, 221, 235);
        let x0 = x.saturating_sub(extent);
        let x1 = x.saturating_add(extent).min(w);
        for j in y.saturating_sub(extent)..y.saturating_add(extent).min(h) {
            let mut add = |i| {
                counts[(j >= y) as usize] += 1;
                counts[2 + (i >= x) as usize] += 1;
            };
            if let Some(m) = mask {
                let row = m.row(j);
                for (i, &cell) in row.iter().enumerate().take(x1).skip(x0) {
                    if cell == GAS {
                        add(i);
                    }
                }
            } else {
                let row = frame.row(j);
                for i in x0..x1 {
                    if color.matches(&row[i * 3..i * 3 + 3]) {
                        add(i);
                    }
                }
            }
        }
        counts = counts.map(|n| {
            let scaled = (n as f64 / (scale * scale)).round_ties_even();
            if scaled > threshold {
                scaled as usize
            } else {
                0
            }
        });
    }
    json!({"up":counts[0],"down":counts[1],"left":counts[2],"right":counts[3]})
}

pub(super) struct Style {
    worker: Lines,
    name: String,
    brawler: String,
    source: String,
    terrain: Option<(f64, Terrain)>,
}

impl Style {
    pub fn new(tick: &Tick, name: &str) -> Result<Self> {
        let source = tick
            .settings
            .pyla_styles
            .get(name)
            .context("Missing playstyle")?;
        let worker = start(source)?;
        Ok(Self {
            worker,
            name: name.into(),
            brawler: tick.entry.brawler.clone(),
            source: source.clone(),
            terrain: None,
        })
    }
    pub fn matches(&self, tick: &Tick) -> bool {
        tick.entry.brawler == self.brawler
            && tick.entry.style.strip_prefix("pyla:") == Some(self.name.as_str())
            && tick.settings.pyla_styles.get(&self.name) == Some(&self.source)
    }
    pub fn run(&mut self, tick: &Tick, scene: &Scene) -> Result<(Point, Vec<String>)> {
        self.invoke(tick, scene)
            .map_err(|e| anyhow::anyhow!("Playstyle {}: {e}", self.name))
    }
    fn invoke(&mut self, tick: &Tick, scene: &Scene) -> Result<(Point, Vec<String>)> {
        let entry = tick.entry;
        let width = 1080. * scene.ratio;
        let bounds = |d: &Detection| {
            let [l, t, r, b] = d.bounds;
            [l * width, t * 1080., r * width, b * 1080.]
        };
        let terrain = match &self.terrain {
            Some((ratio, mask))
                if *ratio == scene.ratio && Arc::ptr_eq(&mask.data, &scene.mask.data) =>
            {
                None
            }
            _ => Some(Geometry {
                walls: rectangles(scene.mask, scene.ratio, |v| {
                    matches!(v, 1 | 3 | 4 | 5 | 6 | 13)
                }),
                bushes: rectangles(scene.mask, scene.ratio, |v| v == 2),
            }),
        };
        let name = if self.brawler.is_empty() {
            "player".into()
        } else {
            self.brawler.to_lowercase()
        };
        let kind = CATALOG
            .get(&brawler_key(&name))
            .and_then(|v| v["super_type"].as_str())
            .unwrap_or("damage");
        let info = json!({
            "safe_range":(if entry.retreat_range==0.{entry.reach*0.45}else{entry.retreat_range})*1080.,
            "attack_range":entry.reach*1080.,"super_range":entry.super_reach*1080.,"hold_attack":entry.hold_seconds,
            "ignore_walls_for_attacks":entry.lob,"ignore_walls_for_supers":entry.super_lob,"super_type":kind
        });
        let mut context = json!({
            "now": tick.now,
            "width": width,
            "brawler": name,
            "brawlers_info": {(name): info},
            "player_data": bounds(scene.player),
        });
        for (key, label) in [
            ("enemy_brawler_data", "enemy"),
            ("teammate_data", "teammate"),
            ("enemy_spawnable_data", "enemy_spawnable"),
            ("teammate_spawnable_data", "teammate_spawnable"),
            ("ignored_spawnable_data", "ignored_spawnable"),
        ] {
            context[key] = Value::Array(
                scene
                    .objects
                    .iter()
                    .filter(|o| o.label == label)
                    .map(|o| json!(bounds(o)))
                    .collect(),
            );
        }
        for (key, hue) in [
            ("super", [17, 35]),
            ("hypercharge", [130, 168]),
            ("gadget", [39, 90]),
        ] {
            context[format!("is_{key}_ready")] = Value::Bool(
                entry.abilities.iter().any(|a| a == key)
                    && hud::charged(tick.frame, tick.settings.controls[key], hue),
            );
        }
        #[derive(Serialize)]
        struct Input<'a> {
            #[serde(flatten)]
            context: Value,
            #[serde(skip_serializing_if = "Option::is_none")]
            terrain: Option<&'a Geometry>,
        }
        self.worker.send(Input {
            context,
            terrain: terrain.as_ref(),
        })?;
        if terrain.is_some() {
            self.terrain = Some((scene.ratio, scene.mask.clone()));
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut cache: Vec<([f64; 2], Value)> = Vec::new();
        loop {
            let reply = response(&mut self.worker, deadline)?;
            if let Some(gas) = reply.get("gas") {
                let params: [f64; 2] = serde_json::from_value(gas.clone())?;
                if let Some((_, counts)) = cache.iter().find(|(k, _)| *k == params) {
                    self.worker.send(counts)?;
                } else {
                    let counts = gas_counts(tick, scene.player, params[0], params[1]);
                    self.worker.send(&counts)?;
                    if cache.len() < 4 {
                        cache.push((params, counts));
                    }
                }
            } else {
                return Ok((
                    serde_json::from_value(reply["movement"].clone())?,
                    serde_json::from_value(reply["actions"].clone())?,
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{frame::Frame, settings::Settings, strategy::Strategy};
    use std::fs;

    #[test]
    fn rejects_invalid_imports_before_execution() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("style.pyla");
        for source in [
            "no header",
            "{\"name\":\"bad\"}\n",
            "{\"name\":\"__proto__\"}\nmovement=(0,0)",
        ] {
            fs::write(&file, source)?;
            assert!(import(&file).is_err());
        }
        fs::write(&file, vec![b'a'; 65537])?;
        assert!(import(&file).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires the built alyp-style companion"]
    fn real_worker_keeps_state_and_answers_gas_requests() -> Result<()> {
        let file = tempfile::tempdir()?;
        let path = file.path().join("style.pyla");
        let body = "persistent_data['count'] = persistent_data.get('count', 0) + 1\n\
                    movement = (persistent_data['count'], time_now())\n\
                    if is_there_poison_gas(player_data)['left'] == 0: use_super()";
        fs::write(&path, format!("{{\"name\":\"Demo\"}}\n{body}"))?;
        let imported = import(&path)?;
        assert_eq!(imported["code"], body);
        let mut settings = Settings::parse("[[queue]]\nbrawler='Colt'")?;
        settings.pyla_styles.insert("Demo".into(), body.into());
        settings.queue[0].style = "pyla:Demo".into();
        let objects = [Detection {
            label: "player",
            point: [0.5, 0.5],
            score: 1.,
            bounds: [0.4, 0.35, 0.6, 0.5],
        }];
        let field = Terrain {
            w: 256,
            h: 160,
            data: Arc::new(vec![0; 256 * 160]),
        };
        let frame = Frame::bgr(640, 360, vec![0; 640 * 360 * 3])?;
        let tick = Tick {
            frame: &frame,
            objects: &objects,
            terrain: Some(&field),
            entry: &settings.queue[0],
            settings: &settings,
            now: 4.,
            captured_at: 4.,
            showdown: true,
            ball: false,
        };
        let mut cloud = field.clone();
        for row in Arc::make_mut(&mut cloud.data).chunks_exact_mut(cloud.w) {
            row[..cloud.w / 2].fill(GAS);
        }
        let danger = gas_counts(
            &Tick {
                terrain: Some(&cloud),
                ..tick
            },
            &objects[0],
            7000.,
            1.5,
        );
        assert!(danger["left"].as_u64().unwrap() > 7000);
        assert_eq!(danger["right"], 0);
        let mut strategy = Strategy::default();
        for n in 1..=4 {
            let action = strategy.decide(&tick)?;
            assert_eq!(action.script_actions.unwrap(), ["super"]);
            let [x, y] = action.direction.unwrap();
            assert!((x / y - n as f64 / 4.).abs() < 1e-10);
        }
        Ok(())
    }
}
