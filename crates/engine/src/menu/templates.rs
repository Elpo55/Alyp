use super::correlation::Template;
use crate::{
    frame::{Frame, Rect, WeakFrame},
    settings::Point,
};
use anyhow::{Context, Result};
use serde::Deserialize;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub group: String,
    pub label: String,
    pub point: Option<Point>,
}

#[derive(Deserialize)]
struct Rule(String, String, [usize; 4], String, Option<Point>);

impl Rule {
    fn screen(&self) -> Screen {
        Screen {
            group: self.1.clone(),
            label: self.3.clone(),
            point: self.4.map(|[x, y]| [x / 1920., y / 1080.]),
        }
    }
}

struct Prepared {
    region: Rect,
    pattern: Template,
    popup: Option<Template>,
    last: Option<(u128, bool)>,
}

struct Entry {
    rule: Rule,
    prepared: Option<Prepared>,
}

#[derive(Default)]
pub struct Templates {
    folder: PathBuf,
    entries: Vec<Entry>,
    dimensions: [usize; 2],
    miss: Option<WeakFrame>,
}

fn gray(frame: &Frame) -> Frame {
    let mut pixels = frame.copy_pixels();
    for p in pixels.as_chunks_mut::<3>().0 {
        let lum = (3735 * p[0] as u32 + 19235 * p[1] as u32 + 9798 * p[2] as u32 + 16384) >> 15;
        p.fill(lum as u8);
    }
    Frame::bgr(frame.w, frame.h, pixels).unwrap()
}

impl Prepared {
    fn new(rule: &Rule, folder: &Path, w: usize, h: usize) -> Result<Self> {
        let image = Frame::read(&folder.join(&rule.0))
            .with_context(|| format!("Could not load {}", rule.0))?;
        let (sx, sy) = (w as f64 / 1920., h as f64 / 1080.);
        let scale = |x: f64, y: f64| {
            image.resize(
                ((image.w as f64 * x) as usize).max(1),
                ((image.h as f64 * y) as usize).max(1),
            )
        };
        let threshold = if rule.1 == "result" && rule.3.starts_with("rank-") {
            0.90
        } else {
            0.75
        };
        let [x, y, width, height] = rule.2;
        let x = (x as f64 * sx) as usize;
        let y = (y as f64 * sy) as usize;
        let region = Rect {
            x,
            y,
            w: ((width as f64 * sx) as usize).min(w.saturating_sub(x)),
            h: ((height as f64 * sy) as usize).min(h.saturating_sub(y)),
        };
        let popup = (rule.1 == "overlay").then(|| {
            let ratio = sx.min(sy);
            Template::new(gray(&scale(ratio, ratio)), 0.80)
        });
        Ok(Self {
            region,
            pattern: Template::new(scale(sx, sy), threshold),
            popup,
            last: None,
        })
    }

    fn popup_center(&self, frame: &Frame, area: &Frame) -> Option<Point> {
        let template = self.popup.as_ref()?;
        let [x, y] = template
            .find(&gray(area), true)
            .map(|[x, y]| [x + self.region.x, y + self.region.y])
            .or_else(|| template.find(&gray(frame), true))?;
        Some([x as f64 / frame.w as f64, y as f64 / frame.h as f64])
    }
}

impl Templates {
    pub fn invalidate(&mut self) {
        self.miss = None;
        for entry in &mut self.entries {
            if let Some(prepared) = &mut entry.prepared {
                prepared.last = None;
            }
        }
    }

    pub(super) fn clear(&mut self) {
        self.miss = None;
        for entry in &mut self.entries {
            entry.prepared = None;
        }
    }

    pub fn new(assets: &Path) -> Result<Self> {
        let rules: Vec<Rule> =
            serde_json::from_str(include_str!("../../../../assets/menus/rules.json"))?;
        let entries = rules
            .into_iter()
            .map(|rule| Entry {
                rule,
                prepared: None,
            })
            .collect();
        Ok(Self {
            folder: assets.join("menus"),
            entries,
            ..Self::default()
        })
    }

    pub fn find(&mut self, frame: &Frame, filter: Option<&str>) -> Result<Option<Screen>> {
        let [w, h] = [frame.w, frame.h];
        if w > 3840 || h > 2160 {
            let scale = (3840. / w as f64).min(2160. / h as f64);
            return self.find(
                &frame.resize(
                    ((w as f64 * scale) as usize).max(1),
                    ((h as f64 * scale) as usize).max(1),
                ),
                filter,
            );
        }
        if self.dimensions != [w, h] {
            self.clear();
            self.dimensions = [w, h];
        }
        if filter.is_none() && self.miss.as_ref().is_some_and(|last| last.matches(frame)) {
            self.miss = Some(frame.downgrade());
            return Ok(None);
        }
        let mut digests = HashMap::new();
        let mut buffie = None;
        for entry in &mut self.entries {
            let rule = &entry.rule;
            if filter.is_some_and(|group| group != rule.1) {
                continue;
            }
            if matches!(rule.1.as_str(), "claw" | "capsule")
                && let Some(scene) =
                    *buffie.get_or_insert_with(|| super::rewards::buffie_scene(frame))
            {
                if scene != rule.1 {
                    continue;
                }
                return Ok(Some(rule.screen()));
            }
            if entry.prepared.is_none() {
                entry.prepared = Some(Prepared::new(rule, &self.folder, w, h)?);
            }
            let data = entry.prepared.as_mut().unwrap();
            let area = frame.view(data.region);
            let digest = *digests.entry(rule.2).or_insert_with(|| area.digest());
            if !data.last.is_some_and(|(key, _)| key == digest) {
                data.last = Some((digest, data.pattern.find(&area, false).is_some()));
            }
            if data.last.is_some_and(|(_, found)| found) {
                let mut screen = rule.screen();
                if data.popup.is_some() {
                    screen.point = data.popup_center(frame, &area);
                }
                return Ok(Some(screen));
            }
        }
        if filter.is_none() {
            self.miss = Some(frame.downgrade());
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_full_scan_can_remember_an_empty_screen() -> Result<()> {
        let mut menus = Templates::new(&crate::test_support::source().join("assets"))?;
        let image = crate::test_support::training()?.resize(960, 540);
        assert!(menus.find(&image, Some("result"))?.is_none());
        assert!(menus.miss.is_none());
        assert!(menus.find(&image, None)?.is_none());
        let copy = Frame::bgr(image.w, image.h, image.copy_pixels())?;
        assert!(menus.find(&copy, None)?.is_none());
        drop(image);
        assert!(menus.miss.as_ref().is_some_and(|last| last.matches(&copy)));
        let mut pixels = copy.copy_pixels();
        let symbol = Frame::read(&menus.folder.join("result-first.png"))?;
        let patch = symbol.resize(symbol.w / 2, symbol.h / 2);
        for y in 0..patch.h {
            let at = ((y + 5) * copy.w + 10) * 3;
            pixels[at..at + 3 * patch.w].copy_from_slice(patch.row(y));
        }
        let result = Frame::bgr(copy.w, copy.h, pixels)?;
        assert_eq!(menus.find(&result, None)?.unwrap().label, "rank-1");
        assert!(menus.find(&copy, None)?.is_none());
        menus.invalidate();
        assert!(menus.miss.is_none());
        Ok(())
    }

    #[test]
    #[ignore = "tests every template at four resolutions"]
    fn all_menu_templates() -> Result<()> {
        let base = crate::test_support::training()?;
        for (w, h) in [(1920, 1080), (1280, 720), (960, 540), (1333, 910)] {
            let mut menus = Templates::new(&crate::test_support::source().join("assets"))?;
            let frame = base.resize(w, h);
            assert!(menus.find(&frame, None)?.is_none());
            for i in 0..menus.entries.len() {
                let entry = &menus.entries[i];
                let rule = &entry.rule;
                let image = Frame::read(&menus.folder.join(&rule.0))?;
                let [left, top, rw, rh] = rule.2;
                let (sx, sy) = (w as f64 / 1920., h as f64 / 1080.);
                let patch = image.resize(
                    (image.w as f64 * sx) as usize,
                    (image.h as f64 * sy) as usize,
                );
                let mut data = frame.copy_pixels();
                let x = ((left as f64 * sx) as usize + (rw as f64 * sx) as usize).min(w) - patch.w;
                let y = ((top as f64 * sy) as usize + (rh as f64 * sy) as usize).min(h) - patch.h;
                for j in 0..patch.h {
                    let p = ((j + y) * w + x) * 3;
                    data[p..p + patch.w * 3].copy_from_slice(patch.row(j));
                }
                let (group, label) = (rule.1.clone(), rule.3.clone());
                let result = menus.find(&Frame::bgr(w, h, data)?, Some(&group))?;
                assert_eq!(
                    result.as_ref().map(|r| &r.label),
                    Some(&label),
                    "{w}x{h}, index {i}"
                );
                if group == "overlay" {
                    assert!(result.unwrap().point.is_some());
                }
            }
        }
        Ok(())
    }
}
