use crate::{frame::Frame, settings::Settings};

#[derive(Default)]
pub(super) struct Watch {
    sampled_at: Option<f64>,
    changed_at: f64,
    player_at: f64,
    shape: [usize; 2],
    sample: Vec<u8>,
    signature: Option<u128>,
}

impl Watch {
    pub fn check(
        &mut self,
        frame: &Frame,
        stamp: f64,
        player: bool,
        settings: &Settings,
    ) -> Option<&'static str> {
        let frozen = settings.frozen_screen_restart;
        let absent = settings.no_detections_restart;
        if frozen == 0 && absent == 0 {
            return None;
        }
        let interrupted = self.sampled_at.is_none_or(|t| stamp - t > 5.);
        if interrupted || player {
            self.player_at = stamp;
        }
        if absent > 0 && stamp - self.player_at >= f64::from(absent) {
            return Some("No player detected before timeout");
        }
        if self.sampled_at.is_some_and(|t| stamp - t < 1.) {
            return None;
        }
        if frozen == 0 {
            self.sampled_at = Some(stamp);
            return None;
        }
        let shape = [frame.w, frame.h];
        let mut changed = self.shape != shape;
        let mut offset = 0;
        if changed {
            self.sample.clear();
        }
        for y in (0..frame.h).step_by((frame.h / 12).max(1)) {
            let row = frame.row(y);
            for x in (0..frame.w).step_by((frame.w / 16).max(1)) {
                let pixel = &row[x * 3..x * 3 + 3];
                if offset >= self.sample.len() {
                    self.sample.extend_from_slice(pixel);
                } else if self.sample[offset..offset + 3] != *pixel {
                    changed = true;
                    self.sample[offset..offset + 3].copy_from_slice(pixel);
                }
                offset += 3;
            }
        }
        let signature = if changed && self.sampled_at.is_some() {
            None
        } else {
            Some(frame.digest())
        };
        if changed || interrupted || self.signature != signature {
            self.changed_at = stamp;
        }
        self.signature = signature;
        self.sampled_at = Some(stamp);
        self.shape = shape;
        (stamp - self.changed_at >= f64::from(frozen)).then_some("Game screen is frozen")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timers_are_independent_and_can_be_disabled() {
        let f = Frame::bgr(40, 30, vec![0; 40 * 30 * 3]).unwrap();
        for (frozen, absent, interrupted) in [(0, 0, false), (0, 3, true), (3, 0, true)] {
            let config = Settings {
                frozen_screen_restart: frozen,
                no_detections_restart: absent,
                ..Settings::default()
            };
            let mut watch = Watch::default();
            for t in 0..3 {
                assert!(watch.check(&f, f64::from(t), false, &config).is_none());
            }
            assert_eq!(watch.check(&f, 3., false, &config).is_some(), interrupted);
            assert!(watch.check(&f, 20., true, &config).is_none());
            if frozen == 0 {
                assert!(watch.sample.is_empty());
            }
        }
        assert!(Settings::parse("no_detections_restart=86401").is_err());
    }

    #[test]
    fn distinguishes_freezes_and_menu_loops_from_interruptions() {
        let settings = Settings::default();
        let a = Frame::bgr(64, 48, vec![1; 64 * 48 * 3]).unwrap();
        let mut bytes = a.copy_pixels();
        bytes[767] = 20;
        let b = Frame::bgr(64, 48, bytes).unwrap();
        let mut watch = Watch::default();
        for t in 0..60 {
            assert_eq!(watch.check(&a, t as f64, true, &settings), None);
        }
        for t in 60..120 {
            assert_eq!(watch.check(&b, t as f64, true, &settings), None);
        }
        assert_eq!(
            watch.check(&b, 120., true, &settings),
            Some("Game screen is frozen")
        );
        for t in 200..500 {
            assert_eq!(
                watch.check(if t % 2 == 0 { &a } else { &b }, t as f64, false, &settings),
                None
            );
        }
        assert_eq!(
            watch.check(&a, 500., false, &settings),
            Some("No player detected before timeout")
        );
        assert_eq!(watch.check(&a, 501., true, &settings), None);
    }
}
