use alyp_engine::{
    frame::Frame,
    settings::Settings,
    strategy::{Strategy, Tick, super_target},
    vision::{Detection, Terrain},
};
use serde_json::{Value, json};
use std::io::{Cursor, Read};
use std::sync::Arc;
use zip::ZipArchive;

fn compare(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            (x.as_f64().unwrap() - y.as_f64().unwrap()).abs() < 1e-8
        }
        (Value::Object(o), Value::Object(p)) => {
            o.len() == p.len() && o.iter().all(|(k, v)| compare(v, &p[k]))
        }
        (Value::Array(o), Value::Array(p)) => {
            o.len() == p.len() && o.iter().zip(p).all(|(a, b)| compare(a, b))
        }
        _ => a == b,
    }
}

#[test]
fn reference_strategy() -> anyhow::Result<()> {
    let mut reference = ZipArchive::new(Cursor::new(include_bytes!("fixtures/decisions.zip")))?;
    let mut lines = String::new();
    reference
        .by_name("strategy.jsonl")?
        .read_to_string(&mut lines)?;
    assert_eq!(lines.lines().count(), 1600);
    let mut current = usize::MAX;
    let mut engine = Strategy::default();
    let mut source = None;
    let mut mismatch = 0;
    for (i, line) in lines.lines().enumerate() {
        let (s, w, h, entry, mode, priorities, now, objects, expected, expected_super): (
            usize,
            usize,
            usize,
            _,
            String,
            _,
            f64,
            Vec<Value>,
            Value,
            Value,
        ) = serde_json::from_str(line)?;
        if s != current {
            let mut data = vec![0; w * h * 3];
            for y in 0..h {
                for x in 0..w {
                    if s % 3 == 0 && x < w / 2 || s % 7 == 0 && y < h / 2 {
                        data[(y * w + x) * 3..(y * w + x) * 3 + 3]
                            .copy_from_slice(&[135, 230, 193]);
                    } else if s % 10 == 0 {
                        data[(y * w + x) * 3..(y * w + x) * 3 + 3].copy_from_slice(&[255, 164, 50]);
                    }
                }
            }
            let mut field = Vec::with_capacity(w * h);
            reference
                .by_name(&format!("map{s}.bin"))?
                .read_to_end(&mut field)?;
            assert_eq!(field.len(), w * h);
            source = Some((
                Frame::bgr(w, h, data)?,
                Terrain {
                    w,
                    h,
                    data: Arc::new(field),
                },
            ));
            current = s;
            engine = Strategy::default();
        }
        let (frame, mask) = source.as_ref().unwrap();
        let objects: Vec<_> = objects
            .iter()
            .map(|o| Detection {
                label: [
                    "player",
                    "teammate",
                    "ball",
                    "enemy",
                    "enemy_spawnable",
                    "teammate_indicator",
                    "power_cube",
                    "box",
                ]
                .iter()
                .find(|&&s| s == o["label"])
                .unwrap(),
                score: o["score"].as_f64().unwrap() as f32,
                point: serde_json::from_value(o["point"].clone()).unwrap(),
                bounds: serde_json::from_value(o["box"].clone()).unwrap(),
            })
            .collect();
        let settings = Settings {
            custom_priorities: priorities,
            ..Default::default()
        };
        let output = engine.decide(&Tick {
            frame,
            objects: &objects,
            terrain: Some(mask),
            entry: &entry,
            settings: &settings,
            now,
            captured_at: now - 0.01,
            showdown: mode.ends_with("showdown"),
            ball: mode == "brawl_ball",
        })?;
        let aim = super_target(
            &objects,
            mask,
            frame.ratio(),
            &entry,
            mode.ends_with("showdown"),
        );
        engine.movement(output.direction, now);
        if !compare(&json!(output), &expected) || !compare(&json!(aim), &expected_super) {
            mismatch += 1;
            if mismatch < 10 {
                eprintln!(
                    "#{i}: {} vs {}. dir {:?} vs {}; aim {:?} vs {}; path {} vs {}",
                    output.reason,
                    expected["reason"],
                    output.direction,
                    expected["direction"],
                    output.aim,
                    expected["aim"],
                    output.path.len(),
                    expected["path"].as_array().unwrap().len()
                );
            }
        }
    }
    assert_eq!(mismatch, 0);
    Ok(())
}
