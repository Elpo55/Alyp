use crate::{
    frame::Rect,
    settings::{Point, Region},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Deserializer, Serialize};

type Label = &'static str;

pub const ENTITIES: [Label; 6] = [
    "player",
    "teammate",
    "enemy",
    "teammate_spawnable",
    "enemy_spawnable",
    "ignored_spawnable",
];
pub const OBJECTIVES: [Label; 4] = ["ball", "power_cube", "box", "teammate_indicator"];

fn known(value: &str) -> Option<Label> {
    ENTITIES
        .iter()
        .chain(&OBJECTIVES)
        .copied()
        .find(|&name| name == value)
}

fn label<'de, D: Deserializer<'de>>(input: D) -> Result<Label, D::Error> {
    known(&String::deserialize(input)?)
        .ok_or_else(|| serde::de::Error::custom("Invalid detection label"))
}

pub(super) fn labels(folder: &std::path::Path, kind: &str) -> Result<Vec<Label>> {
    use anyhow::Context;
    let bytes = crate::files::read_limited(&folder.join(format!("{kind}.json")), 1 << 20)?;
    let data: serde_json::Value = serde_json::from_slice(&bytes)?;
    let classes = data["classes"]
        .as_object()
        .filter(|v| !v.is_empty())
        .context("Missing model classes")?;
    (0..classes.len())
        .map(|i| {
            let name = classes
                .get(&i.to_string())
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty())
                .context("Invalid model class")?;
            Ok(known(name).unwrap_or("unknown"))
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Detection {
    #[serde(deserialize_with = "label")]
    pub label: Label,
    pub score: f32,
    pub point: Point,
    #[serde(rename = "box")]
    pub bounds: Region,
}

#[derive(Clone, Copy)]
struct Candidate {
    anchor: usize,
    class: usize,
    score: f32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Candidate {
    fn overlaps(&self, b: &Self) -> bool {
        if self.class != b.class {
            return false;
        }
        let area = self.w as f64 * self.h as f64 + b.w as f64 * b.h as f64;
        if area <= f64::EPSILON {
            return true;
        }
        let w =
            (self.x as f64 + self.w as f64).min(b.x as f64 + b.w as f64) - self.x.max(b.x) as f64;
        let h =
            (self.y as f64 + self.h as f64).min(b.y as f64 + b.h as f64) - self.y.max(b.y) as f64;
        if w <= 0. || h <= 0. {
            return false;
        }
        let intersection = w * h;
        let complement = (1. - intersection / (area - intersection)) as f32;
        1. - complement > 0.55
    }
}

pub fn decode(
    values: &[f32],
    labels: &[&'static str],
    view: Rect,
    confidence: f32,
) -> Result<Vec<Detection>> {
    let channels = 7 + labels.len();
    let anchors = values.len() / channels;
    ensure!(
        anchors > 0 && anchors * channels == values.len() && !labels.is_empty(),
        "Unexpected pose model output shape"
    );
    let mut candidates = Vec::new();
    for anchor in 0..anchors {
        let at = |field: usize| values[field * anchors + anchor];
        let mut class = 0;
        let mut score = at(4);
        for i in 1..labels.len() {
            let v = at(4 + i);
            if v > score {
                score = v;
                class = i;
            }
        }
        if score < confidence || score <= 0. || !(0..channels).all(|i| at(i).is_finite()) {
            continue;
        }
        let (w, h) = (at(2), at(3));
        candidates.push(Candidate {
            anchor,
            class,
            score,
            x: at(0) - w * 0.5,
            y: at(1) - h * 0.5,
            w,
            h,
        });
    }
    candidates.sort_unstable_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(a.class.cmp(&b.class))
            .then(a.anchor.cmp(&b.anchor))
    });
    let mut kept = Vec::<Candidate>::new();
    let mut detections = Vec::new();
    for c in candidates {
        if kept.iter().any(|a| a.overlaps(&c)) {
            continue;
        }
        kept.push(c);
        let at = |end: usize| values[(channels - end) * anchors + c.anchor];
        let point = if at(1) >= 0.4 {
            view.point(at(3).into(), at(2).into())
        } else {
            view.point((c.x + c.w * 0.5).into(), (c.y + c.h).into())
        };
        let [left, top] = view.point(c.x.into(), c.y.into());
        let [right, bottom] = view.point((c.x + c.w).into(), (c.y + c.h).into());
        detections.push(Detection {
            label: labels[c.class],
            score: c.score,
            point,
            bounds: [left, top, right, bottom],
        });
    }
    Ok(detections)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn suppresses_overlap_per_class_and_handles_missing_ground_points() -> Result<()> {
        let view = Rect {
            x: 0,
            y: 10,
            w: 100,
            h: 100,
        };
        let values = [
            50., 50., 50., 50., 50., 50., 30., 30., 30., 30., 30., 30., 0.6, 0.9, 0., 0., 0., 0.7,
            10., 20., 30., 30., 40., 50., 1., 0., 1.,
        ];
        let d = decode(&values, &["player", "teammate"], view, 0.4)?;
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].point, [0.5, 0.55]);
        assert_eq!(d[1].point, [0.3, 0.4]);
        Ok(())
    }
}
