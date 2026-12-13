use super::*;
use crate::{
    frame::Frame,
    settings::{Entry, Settings},
};
use std::cell::Cell;

fn tick<'a>(frame: &'a Frame, settings: &'a Settings, entry: &'a Entry) -> Tick<'a> {
    Tick {
        frame,
        objects: &[],
        terrain: None,
        entry,
        settings,
        now: 1.,
        captured_at: 1.,
        showdown: false,
        ball: false,
    }
}

fn action() -> Decision {
    Decision {
        direction: Some([0., 1.]),
        ability: Some("attack"),
        aim: Some([1., 0.]),
        ..Default::default()
    }
}

fn expires_after(n: u32) -> impl Fn() -> bool {
    let calls = Cell::new(0);
    move || {
        calls.set(calls.get() + 1);
        calls.get() <= n
    }
}

#[test]
fn stale_input_resets_contacts_and_only_delivered_actions_consume_cooldown() -> Result<()> {
    let settings = Settings::default();
    let entry = Entry::default();
    let frame = Frame::bgr(24, 16, [0, 255, 0].repeat(24 * 16))?;
    let t = tick(&frame, &settings, &entry);
    for last_fresh in 0..=3 {
        let mut touch = SimulatedTouch::default();
        let mut control = Combat::new(&settings.controls);
        let result = control.apply(&mut touch, &action(), &t, expires_after(last_fresh))?;
        assert_eq!(result, "Input suspended");
        assert!(!control.active());
        assert_eq!(touch.actions.last(), Some(&json!({"cancel_controls":true})));
        let delivered = last_fresh == 3;
        assert_eq!(
            touch.actions.iter().any(|a| a.get("tap").is_some()),
            delivered
        );
        assert_eq!(control.cooldowns.contains_key("gadget"), delivered);
        let retry = control.apply(&mut touch, &action(), &t, || true)?;
        assert_eq!(retry, if delivered { "Moving" } else { "gadget" });
    }
    Ok(())
}

#[test]
fn stale_charge_cancels_the_contact_before_start_or_release() -> Result<()> {
    let settings = Settings::default();
    let entry = Entry {
        hold_seconds: 0.5,
        ..Default::default()
    };
    let frame = Frame::bgr(10, 10, vec![0; 300])?;
    for (started, sent) in [(false, 3), (true, 0), (true, 2), (true, 3)] {
        let mut t = tick(&frame, &settings, &entry);
        let mut touch = SimulatedTouch::default();
        let mut control = Combat::new(&settings.controls);
        if started {
            assert_eq!(
                control.apply(&mut touch, &action(), &t, || true)?,
                "Charging attack"
            );
            assert!(control.active());
            t.now += 0.6;
        }
        let result = control.apply(&mut touch, &action(), &t, expires_after(sent))?;
        assert_eq!(result, "Input suspended");
        assert!(!control.active());
        assert_eq!(touch.actions.last(), Some(&json!({"cancel_controls":true})));
        let delivered = started && sent == 3;
        assert_eq!(
            touch.actions.iter().any(|a| a["release_attack"] == true),
            delivered
        );
        if delivered {
            assert_eq!(control.apply(&mut touch, &action(), &t, || true)?, "Moving");
        }
    }
    Ok(())
}

#[test]
fn a_charge_tracks_the_latest_target_and_expires_without_a_heartbeat() -> Result<()> {
    let settings = Settings::default();
    let entry = Entry {
        hold_seconds: 1.0,
        ..Default::default()
    };
    let frame = Frame::bgr(10, 10, vec![0; 300])?;
    let mut t = tick(&frame, &settings, &entry);
    let mut touch = SimulatedTouch::default();
    let mut control = Combat::new(&settings.controls);
    let mut d = action();
    assert_eq!(
        control.apply(&mut touch, &d, &t, || true)?,
        "Charging attack"
    );
    t.now += 0.9;
    assert_eq!(
        control.apply(&mut touch, &d, &t, || true)?,
        "Charge cancelled"
    );
    assert!(!control.active());
    for elapsed in [2., 2.6, 3.1] {
        t.now = elapsed;
        d.aim = Some([elapsed - 2., 0.25]);
        let result = control.apply(&mut touch, &d, &t, || true)?;
        assert_eq!(
            result,
            if elapsed < 3. {
                "Charging attack"
            } else {
                "attack"
            }
        );
    }
    let len = touch.actions.len();
    assert_eq!(touch.actions[len - 2]["aim"], json!(d.aim));
    assert_eq!(touch.actions[len - 1], json!({"release_attack":true}));
    Ok(())
}

#[test]
fn a_pass_never_charges_and_boxes_do_not_spend_abilities() -> Result<()> {
    let settings = Settings::default();
    let frame = Frame::bgr(24, 16, [0, 255, 0].repeat(24 * 16))?;
    for target in ["box", "enemy_spawnable", "ball"] {
        let passing = target == "ball";
        let entry = Entry {
            hold_seconds: if passing { 1. } else { 0. },
            ..Default::default()
        };
        let mut t = tick(&frame, &settings, &entry);
        t.ball = passing;
        let d = Decision {
            holding_ball: passing,
            target_label: Some(target),
            ability: Some(if passing { "pass" } else { "attack" }),
            ..action()
        };
        let mut control = Combat::new(&settings.controls);
        let mut touch = SimulatedTouch::default();
        assert_eq!(
            control.apply(&mut touch, &d, &t, || true)?,
            d.ability.unwrap()
        );
        assert_eq!(
            touch.actions[1],
            json!({"tap":settings.controls["attack"],"aim":d.aim})
        );
        assert!(control.cooldowns.is_empty());
    }
    Ok(())
}

#[test]
fn custom_actions_follow_profile_permissions_and_independent_cooldowns() -> Result<()> {
    let settings = Settings::default();
    let frame = Frame::bgr(10, 10, vec![0; 300])?;
    let entry = Entry {
        abilities: vec!["super".into()],
        ..Default::default()
    };
    let mut t = tick(&frame, &settings, &entry);
    let mut d = Decision {
        script_actions: Some(vec!["gadget".into(), "attack".into(), "super".into()]),
        ..action()
    };
    let mut control = Combat::new(&settings.controls);
    let mut touch = SimulatedTouch::default();
    for (time, result) in [
        (1., "super"),
        (1.1, "Moving"),
        (1.4, "attack"),
        (1.9, "super"),
    ] {
        t.now = time;
        assert_eq!(control.apply(&mut touch, &d, &t, || true)?, result);
    }
    d.target_label = Some("enemy_spawnable");
    t.now = 3.;
    assert_eq!(control.apply(&mut touch, &d, &t, || true)?, "attack");
    assert!(
        touch
            .actions
            .iter()
            .all(|a| a["tap"] != json!(settings.controls["gadget"]))
    );
    Ok(())
}
