use super::*;
use crate::settings::Settings;

#[derive(Default)]
struct Recognizer {
    words: Vec<Word>,
    count: Option<u64>,
    reads: usize,
}

impl Recognition for Recognizer {
    fn read(&mut self, _: &Frame) -> Result<Arc<[Word]>> {
        self.reads += 1;
        Ok(self.words.clone().into())
    }
    fn trophies(&mut self, _: &Frame, _: Region) -> Result<Option<u64>> {
        Ok(self.count)
    }
}

#[derive(Default)]
struct Controls {
    disabled: bool,
    taps: Vec<Point>,
    gestures: Vec<Gesture>,
    confirmation: Option<String>,
    sent: Option<f64>,
    typed: Vec<String>,
    expire_on_text: bool,
    entered: u32,
}

impl Input for Controls {
    fn enabled(&mut self) -> Result<bool> {
        Ok(!self.disabled)
    }
    fn tap(&mut self, p: Point) -> Result<()> {
        self.taps.push(p);
        Ok(())
    }
    fn text(&mut self, text: &str) -> Result<()> {
        self.typed.push(text.into());
        self.disabled = self.expire_on_text;
        Ok(())
    }
    fn enter(&mut self) -> Result<()> {
        self.entered += 1;
        Ok(())
    }
    fn keyboard(&mut self) -> Result<bool> {
        Ok(false)
    }
    fn reward(&mut self, action: Gesture) -> Result<Option<f64>> {
        self.gestures.push(action);
        if let Gesture::Drop(p) | Gesture::Hold(p) = action {
            self.tap(p)?;
        }
        Ok(self.sent)
    }
    fn confirmed(&mut self, id: &str) -> bool {
        self.confirmation.as_deref() == Some(id)
    }
    fn sent_at(&self) -> Option<f64> {
        self.sent
    }
}

fn word(text: &str, x: f64, y: f64) -> Word {
    Word {
        text: text.into(),
        point: [x, y],
        bounds: [x - 0.03, y - 0.01, x + 0.03, y + 0.01],
    }
}

fn fixture(options: &str) -> Result<(Menu<Recognizer>, Frame, Controls)> {
    from_profile(&format!("[[queue]]\nbrawler='Bull'\n{options}"))
}

fn from_profile(profile: &str) -> Result<(Menu<Recognizer>, Frame, Controls)> {
    let settings = Settings::parse(profile)?;
    let reader = Recognizer {
        words: vec![word("play", 0.9, 0.9)],
        ..Default::default()
    };
    let mut m = Menu::new(
        reader,
        Matches::replay(Arc::new(settings))?,
        Templates::default(),
    );
    m.lobby.selected = "Bull".into();
    Ok((
        m,
        Frame::bgr(160, 90, vec![120; 160 * 90 * 3])?,
        Controls::default(),
    ))
}

#[test]
fn two_matching_counts_are_required_before_play_and_after_a_win() -> Result<()> {
    let (mut m, f, mut input) = fixture("trophies=1000")?;
    m.evaluate(&f, &mut input, 0., 0., false)?;
    assert!(m.state.contains("Cannot read trophies"));
    for (t, n) in [(1., 1000), (2., 995), (3., 995)] {
        assert!(input.taps.is_empty());
        assert!(!m.evaluate_with_count(&f, &mut input, t, n)?);
    }
    assert!(m.match_requested);
    assert_eq!(input.taps, [[0.9, 0.9]]);
    m.matches.battle(6., "Bull", "auto");
    m.player_seen(45.);
    m.reader.words = vec![word("victory", 0.3, 0.32)];
    m.evaluate(&f, &mut input, 47., 47., false)?;
    assert_eq!(m.matches.progress.wins, 1);
    m.reader.words = vec![word("play", 0.9, 0.9)];
    assert!(!m.evaluate_with_count(&f, &mut input, 50., 1001)?);
    assert_eq!(m.state, "Reading post-match trophies");
    assert!(!m.evaluate_with_count(&f, &mut input, 51., 1000)?);
    assert!(m.evaluate_with_count(&f, &mut input, 52., 1000)?);
    assert_eq!(m.state, "Queue complete");
    assert_eq!(input.taps.len(), 1);
    Ok(())
}

impl Menu<Recognizer> {
    fn evaluate_with_count(
        &mut self,
        f: &Frame,
        controls: &mut Controls,
        now: f64,
        n: u64,
    ) -> Result<bool> {
        self.reader.count = Some(n);
        self.evaluate(f, controls, now, now, false)
    }
}

#[test]
fn blocked_and_stale_screens_cannot_start_or_advance_the_queue() -> Result<()> {
    let (mut m, f, mut input) = fixture("trophies=1000\n[[queue]]\nbrawler='Colt'")?;
    m.reader.words.push(word("friendly battle", 0.45, 0.24));
    for t in 0..3 {
        m.evaluate_with_count(&f, &mut input, t as f64, 1000)?;
    }
    assert!(m.blocked);
    m.reader.words.pop();
    input.disabled = true;
    for t in 3..6 {
        m.evaluate_with_count(&f, &mut input, t as f64, 1000)?;
    }
    assert_eq!(m.matches.progress.index, 0);
    input.disabled = false;
    assert!(!m.evaluate_with_count(&f, &mut input, 7., 1000)?);
    assert_eq!(m.matches.progress.index, 1);
    m.reader.words.push(word("brawlers", 0.1, 0.5));
    m.evaluate_with_count(&f, &mut input, 8., 1000)?;
    assert_eq!(m.state, "Choose a brawler");
    assert_eq!(input.taps.len(), 1);
    assert!(input.taps[0][0] < 0.2);
    Ok(())
}

#[test]
fn lost_connection_retries_and_discards_interrupted_match() -> Result<()> {
    let (mut m, f, mut input) = fixture("matches=1")?;
    m.matches.battle(1., "Bull", "auto");
    m.reader.words = vec![
        word("connection lost", 0.4, 0.38),
        word("retry login", 0.5, 0.62),
    ];
    for t in 3..9 {
        m.evaluate(&f, &mut input, t as f64, t as f64, true)?;
    }
    assert_eq!(input.taps, [[0.5, 0.62]; 2]);
    assert!(m.reconnecting);
    m.reader.words = vec![word("play", 0.9, 0.9)];
    m.evaluate(&f, &mut input, 10., 10., false)?;
    assert!(!m.reconnecting);
    assert!(m.matches.start.is_none());
    assert_eq!(m.matches.progress.count, 0);
    assert!(m.lobby.selected.is_empty());
    Ok(())
}

#[test]
fn manual_confirmation_is_bound_to_the_current_request() -> Result<()> {
    let (mut m, f, mut input) = fixture("manual_selection=true")?;
    m.evaluate(&f, &mut input, 0., 0., false)?;
    let first = m.selection.clone().unwrap();
    m.reset_lobby();
    input.confirmation = Some(first.id);
    m.evaluate(&f, &mut input, 1., 1., false)?;
    assert!(input.taps.is_empty());
    input.confirmation = m.selection.clone().map(|s| s.id);
    m.evaluate(&f, &mut input, 2., 2., false)?;
    assert!(m.match_requested);
    assert!(!m.waiting_for_selection());
    assert!(m.selection.is_none());
    Ok(())
}

#[test]
fn slow_intro_detection_yields_the_next_frame_to_combat() -> Result<()> {
    let (mut m, frame, _) = fixture("matches=1")?;
    m.reader.words.clear();
    assert!(!m.wait_for_intro(&frame, 1., || 1.9)?);
    assert!(!m.wait_for_intro(&frame, 2.3, || unreachable!())?);
    assert_eq!(m.reader.reads, 1);
    Ok(())
}

#[test]
fn intro_ends_after_two_clear_frames_and_player_loss_waits_for_respawn() -> Result<()> {
    let (mut m, frame, mut controls) = fixture("matches=1")?;
    let countdown = vec![word("match", 0.89, 0.90), word("starts in", 0.89, 0.96)];
    let banner = Word {
        bounds: [0.24, 0.35, 0.77, 0.65],
        ..word("braw1", 0.49, 0.50)
    };
    for (i, words) in [
        countdown.clone(),
        vec![],
        countdown,
        vec![banner],
        vec![],
        vec![],
    ]
    .into_iter()
    .enumerate()
    {
        m.reader.words = words;
        let stamp = i as f64 * 0.25;
        assert_eq!(m.wait_for_intro(&frame, stamp, || stamp)?, i < 5);
        assert!(m.matches.start.is_none());
    }
    m.matches.battle(2., "Bull", "auto");
    m.player_seen(2.);
    m.reader.words = vec![word("back in", 0.5, 0.37), word("4", 0.5, 0.43)];
    m.evaluate(&frame, &mut controls, 2.08, 2.08, false)?;
    assert_eq!(m.player_phase, Some("waiting-player"));
    assert_eq!(m.reader.reads, 6);
    m.player_seen(2.14);
    m.evaluate(&frame, &mut controls, 2.36, 2.36, false)?;
    assert_eq!(m.player_phase, Some("respawning"));
    assert!(controls.taps.is_empty());
    assert_eq!(m.matches.start, Some(2.));
    Ok(())
}

#[test]
fn automatic_mode_reads_the_event_when_play_is_pressed() -> Result<()> {
    let (mut m, frame, mut controls) = fixture("wins=3")?;
    for (index, (title, x, mode)) in [
        ("trio showdown", 0.56, TRIO),
        ("solo showdown", 0.56, SOLO),
        ("survivant duo", 0.56, DUO),
        ("trio showdown", 0.31, "auto"),
        ("brawl ball", 0.56, crate::settings::BRAWL_BALL),
    ]
    .into_iter()
    .enumerate()
    {
        let t = index as f64 * 20. + 1.;
        m.reader.words = vec![word("play", 0.85, 0.91), word(title, x, 0.91)];
        m.evaluate(&frame, &mut controls, t, t, false)?;
        assert!(m.match_requested, "{}", m.state);
        assert_eq!(m.game_mode, mode);
        m.matches.battle(t + 1., "Bull", &m.game_mode);
        m.reader.words = placement();
        m.evaluate(&frame, &mut controls, t + 10., t + 10., false)?;
        let outcome = if mode == TRIO {
            "trio-rank-2"
        } else {
            "rank-2"
        };
        assert_eq!(m.outcome.as_deref(), Some(outcome));
    }
    Ok(())
}

fn placement() -> Vec<Word> {
    vec![
        Word {
            bounds: [0.10, 0.12, 0.22, 0.16],
            ..word("rang", 0.16, 0.14)
        },
        Word {
            bounds: [0.23, 0.12, 0.27, 0.16],
            ..word("02", 0.25, 0.14)
        },
    ]
}

#[test]
fn explicit_mode_survives_other_titles_and_each_result_advances_once() -> Result<()> {
    let (mut m, frame, mut controls) = from_profile(
        "game_mode='trio_showdown'\n[[queue]]\nbrawler='Bull'\nwins=1\n[[queue]]\nbrawler='Nita'\nwins=1",
    )?;
    for (index, name) in ["Bull", "Nita"].into_iter().enumerate() {
        let t = index as f64 * 20. + 1.;
        m.lobby.selected = name.into();
        m.reader.words = vec![word("brawl ball", 0.56, 0.91), word("play", 0.85, 0.91)];
        m.evaluate(&frame, &mut controls, t, t, false)?;
        assert!(m.match_requested, "{}", m.state);
        assert_eq!(m.game_mode, TRIO);
        m.matches.battle(t + 1., name, &m.game_mode);
        m.reader.words = placement();
        for stamp in [t + 10., t + 12.] {
            m.evaluate(&frame, &mut controls, stamp, stamp, false)?;
            assert_eq!(m.outcome.as_deref(), Some("trio-rank-2"));
            assert_eq!(m.matches.progress.index, index + 1);
        }
    }
    assert!(m.matches.complete());
    Ok(())
}

#[test]
fn play_again_only_follows_wins_on_the_same_non_trophy_entry() -> Result<()> {
    let again = word("play again", 0.85, 0.9);
    let dismiss = word("continue", 0.6, 0.9);
    for (outcome, target, expected) in [
        ("victory", "wins=2", again.point),
        ("victory", "trophies=1000", dismiss.point),
        ("defeat", "wins=2", dismiss.point),
        (
            "victory",
            "wins=1\n[[queue]]\nbrawler='Nita'",
            dismiss.point,
        ),
        ("victory", "matches=1", dismiss.point),
    ] {
        let (mut m, frame, mut controls) = from_profile(&format!(
            "play_again_on_win=true\n[[queue]]\nbrawler='Bull'\n{target}"
        ))?;
        m.matches.battle(0., "Bull", "auto");
        m.reader.words = vec![
            word(outcome, 0.4, 0.1),
            word("play", 0.8, 0.85),
            again.clone(),
            dismiss.clone(),
        ];
        m.evaluate(&frame, &mut controls, 2., 2., false)?;
        assert_eq!(controls.taps, [expected], "{outcome} {target}");
    }
    Ok(())
}

#[test]
fn search_waits_for_input_and_a_matching_confirmation() -> Result<()> {
    for expire in [true, false] {
        let (mut m, frame, mut controls) = from_profile("[[queue]]\nbrawler='R T'\nmatches=1")?;
        controls.expire_on_text = expire;
        let search = word("search", 0.85, 0.08);
        let confirm = word("select", 0.2, 0.85);
        let card = word("r t", 0.45, 0.4);
        let play = word("play", 0.85, 0.9);
        m.reader.words = vec![word("brawlers", 0.25, 0.08), search.clone()];
        for t in [1., 3.] {
            m.evaluate(&frame, &mut controls, t, t, false)?;
        }
        assert_eq!(controls.taps, [search.point]);
        assert!(controls.typed.is_empty());
        m.reader.words = vec![search.clone()];
        m.evaluate(&frame, &mut controls, 5., 5., false)?;
        assert_eq!(controls.typed, ["R T"]);
        assert_eq!(controls.entered, u32::from(!expire));
        if expire {
            continue;
        }
        m.reader.words = vec![card.clone()];
        m.evaluate(&frame, &mut controls, 7., 7., false)?;
        m.reader.words = vec![word("shelly", 0.15, 0.2), confirm.clone()];
        m.evaluate(&frame, &mut controls, 9., 9., false)?;
        assert_eq!(controls.taps, [search.point, card.point]);
        m.reader.words = vec![word("rt", 0.15, 0.2), confirm.clone()];
        m.evaluate(&frame, &mut controls, 11., 11., false)?;
        assert_ne!(m.lobby.selected, "R T");
        m.reader.words = vec![play.clone()];
        m.evaluate(&frame, &mut controls, 13., 13., false)?;
        assert_eq!(m.lobby.selected, "R T");
        assert_eq!(
            controls.taps,
            [search.point, card.point, confirm.point, play.point]
        );
    }
    Ok(())
}

#[test]
fn no_second_tap_on_a_frame_captured_before_the_first_tap_settled() -> Result<()> {
    let (mut m, frame, mut input) = fixture("matches=1")?;
    input.sent = Some(11.5);
    m.evaluate(&frame, &mut input, 10., 10., false)?;
    m.evaluate(&frame, &mut input, 12., 11.7, false)?;
    assert_eq!(m.reader.reads, 1);
    assert_eq!(input.taps, [[0.9, 0.9]]);
    Ok(())
}

fn screen(m: &mut Menu<Recognizer>, group: &str, now: f64) {
    m.screen = (!group.is_empty()).then(|| Screen {
        group: group.into(),
        label: group.into(),
        point: Some(match group {
            "present" => [0.5, 590. / 1080.],
            "claw" => [1700. / 1920., 860. / 1080.],
            _ => [0.5, 0.5],
        }),
    });
    m.screen_at = now;
}

#[test]
fn present_swipes_rotate_and_stop_as_soon_as_the_screen_changes() -> Result<()> {
    let (mut m, frame, mut input) = fixture("")?;
    for (i, label) in [
        "present", "", "", "daily", "present", "", "daily", "present",
    ]
    .iter()
    .enumerate()
    {
        let t = i as f64;
        screen(&mut m, label, t);
        m.evaluate(&frame, &mut input, t, t, false)?;
        assert!(m.reward_input_sent());
    }
    assert_eq!(input.taps, [[0.5, 0.5]]);
    assert_eq!(input.gestures.len(), 7);
    let direction = |g| match g {
        Gesture::Swipe([x, y], [u, v]) => [(u - x).signum() as i32, (v - y).signum() as i32],
        _ => panic!(),
    };
    let Gesture::Swipe([x, y], [u, v]) = input.gestures[0] else {
        panic!()
    };
    assert_eq!((x, u), (0.5, 0.5));
    assert!((y * 1080. - 850.).abs() < 0.001 && (v * 1080. - 330.).abs() < 0.001);
    assert_eq!(input.gestures[1], input.gestures[6]);
    assert_eq!(direction(input.gestures[2])[0], 1);
    assert_eq!(direction(input.gestures[3])[0], -1);
    assert_eq!(m.reader.reads, 0);
    screen(&mut m, "passive", 8.);
    m.evaluate(&frame, &mut input, 8., 8., false)?;
    assert!(!m.opening_reward());
    assert_eq!(input.gestures.len(), 7);
    screen(&mut m, "present", 9.);
    m.evaluate(&frame, &mut input, 9., 9., false)?;
    screen(&mut m, "", 20.);
    m.evaluate(&frame, &mut input, 20., 20., false)?;
    assert!(!m.opening_reward());
    assert_eq!(input.gestures.len(), 8);
    Ok(())
}

#[test]
fn buffie_rewards_handle_themes_without_tapping_unrelated_screens() -> Result<()> {
    for (w, h) in [(640, 360), (1280, 720), (1333, 910), (1920, 1080)] {
        let sky = [245, 203, 125];
        let yellow = [0, 230, 255];
        let mut pixels = sky.repeat(w * h);
        let mut paint = |bounds: [usize; 4], color: [u8; 3]| -> Result<Frame> {
            let [x0, y0, x1, y1] = bounds;
            for y in y0 * h / 1080..y1 * h / 1080 {
                for x in x0 * w / 1920..x1 * w / 1920 {
                    let i = (y * w + x) * 3;
                    pixels[i..i + 3].copy_from_slice(&color);
                }
            }
            Frame::bgr(w, h, pixels.clone())
        };
        let empty = paint([0, 0, 1920, 1080], sky)?;
        assert_eq!(rewards::buffie_scene(&empty), None);
        let balls = paint([400, 720, 1200, 1000], yellow)?;
        assert_eq!(rewards::buffie_scene(&balls), Some("claw"));
        let ambiguous = paint([800, 200, 1050, 320], yellow)?;
        assert_eq!(rewards::buffie_scene(&ambiguous), None);
        let capsule = paint([800, 200, 1150, 480], yellow)?;
        assert_eq!(rewards::buffie_scene(&capsule), Some("capsule"));
        let menu = paint([1600, 0, 1880, 325], [25, 25, 25])?;
        assert_eq!(rewards::buffie_scene(&menu), None);
    }
    Ok(())
}

#[test]
fn claw_requires_a_granted_reward_and_releases_before_capsule_taps() -> Result<()> {
    let (mut m, frame, mut input) = fixture("")?;
    let mut visit = |name, t| -> Result<()> {
        screen(&mut m, name, t);
        m.evaluate(&frame, &mut input, t, t, false)?;
        Ok(())
    };
    visit("claw", 0.)?;
    visit("daily", 1.)?;
    visit("claw", 2.)?;
    visit("", 2.5)?;
    visit("capsule", 2.8)?;
    visit("capsule", 3.)?;
    visit("capsule", 3.1)?;
    visit("capsule", 3.5)?;
    assert!(matches!(
        input.gestures.as_slice(),
        [Gesture::Claw { .. }, Gesture::Release]
    ));
    assert_eq!(input.taps.len(), 3);
    assert_eq!(m.reader.reads, 0);
    for t in 4..50 {
        let t = t as f64;
        screen(&mut m, "capsule", t);
        m.evaluate(&frame, &mut input, t, t, false)?;
    }
    assert_eq!(input.taps.len(), 31);
    assert!(!m.reward_input_sent());
    Ok(())
}

#[test]
fn reconnecting_can_finish_an_earned_reward_before_the_lobby() -> Result<()> {
    let (mut m, frame, mut input) = fixture("")?;
    m.reconnecting = true;
    screen(&mut m, "present", 1.);
    input.sent = Some(1.3);
    m.evaluate(&frame, &mut input, 1., 1., false)?;
    assert!(matches!(input.gestures.as_slice(), [Gesture::Swipe(..)]));
    screen(&mut m, "present", 1.4);
    m.evaluate(&frame, &mut input, 1.4, 1.2, false)?;
    assert!(!m.reward_input_sent());
    assert_eq!(input.gestures.len(), 1);
    screen(&mut m, "capsule", 2.);
    m.evaluate(&frame, &mut input, 2., 2., false)?;
    assert_eq!(input.taps, [[0.5, 0.5]]);
    assert!(m.reconnecting);
    assert_eq!(m.reader.reads, 0);
    Ok(())
}

#[test]
fn reward_input_stops_on_focus_loss_stale_frames_and_hold_timeout() -> Result<()> {
    for (time, disabled) in [(1.4, true), (13., false)] {
        let (mut m, f, mut input) = fixture("")?;
        screen(&mut m, "daily", 0.);
        m.evaluate(&f, &mut input, 0., 0., false)?;
        screen(&mut m, "claw", 1.);
        m.evaluate(&f, &mut input, 1., 1., false)?;
        screen(&mut m, "claw", 1.2);
        m.evaluate(&f, &mut input, 1.2, 0.5, false)?;
        input.disabled = disabled;
        screen(&mut m, "claw", time);
        m.evaluate(&f, &mut input, time, time, false)?;
        assert!(matches!(
            input.gestures.as_slice(),
            [Gesture::Claw { .. }, Gesture::Release]
        ));
        assert!(!m.opening_reward());
    }
    Ok(())
}

#[test]
fn showdown_exit_respects_friendly_games_visible_players_and_profile() -> Result<()> {
    for enabled in [true, false] {
        let (mut m, f, mut input) = from_profile(&format!(
            "press_showdown_exit={enabled}\n[[queue]]\nbrawler='Rey'"
        ))?;
        screen(&mut m, "showdown", 1.);
        assert!(m.needs_vision(&f, 1., false)?);
        m.friendly_match = true;
        assert!(m.classify(&f, 1.)?.is_none());
        m.friendly_match = false;
        m.evaluate(&f, &mut input, 1., 1., false)?;
        assert_eq!(!input.taps.is_empty(), enabled);
    }
    Ok(())
}

#[test]
fn new_brawler_names_resolve_from_profiles_and_split_menu_labels() -> Result<()> {
    for name in ["Rey", "Ruby", "Thunder Frogs"] {
        let key = name.to_ascii_uppercase().replace(' ', "");
        assert_eq!(crate::settings::catalog_name(&key), name);
        let settings = Settings::parse(&format!("[[queue]]\nbrawler='{name}'"))?;
        assert_eq!(settings.queue[0].brawler, name);
        assert!(settings.queue[0].reach > 0.);
        let names = name
            .split_whitespace()
            .enumerate()
            .map(|(i, part)| word(&part.to_lowercase(), 0.1 + i as f64 * 0.07, 0.2))
            .collect::<Vec<_>>();
        assert!(words::brawler(&names, name, words::ALL, false).is_some());
        assert!(words::brawler(&names, "Bull", words::ALL, false).is_none());
    }
    Ok(())
}

#[test]
fn recognized_menus_skip_models_and_a_changed_screen_resumes_them() -> Result<()> {
    let (mut m, frame, _) = fixture("")?;
    for (i, group) in ["lobby", "passive", "result", "drop", "present", "capsule"]
        .iter()
        .enumerate()
    {
        let stamp = i as f64;
        screen(&mut m, group, stamp);
        assert!(!m.needs_vision(&frame, stamp, false)?, "{group}");
        assert!(m.needs_vision(&frame, stamp + 0.51, false)?);
    }
    assert!(!m.needs_vision(&frame, 10., true)?);
    assert!(m.needs_vision(&frame, 10., false)?);
    screen(&mut m, "lobby", 12.);
    m.next_capture = 12.35;
    m.next_scan = 13.;
    assert!(!m.needs_vision(&frame, 12.2, false)?);
    assert!(m.needs_vision(&frame, 12.4, false)?);
    Ok(())
}

#[test]
fn short_names_do_not_match_longer_cards_or_split_labels() {
    for suffix in ["nnie", "lt"] {
        let mut cards = vec![
            word("bo", 0.2, 0.3),
            word(suffix, 0.27, 0.3),
            word(&format!("bo{suffix}"), 0.35, 0.6),
        ];
        assert!(words::brawler(&cards, "Bo", words::ALL, true).is_none());
        cards.push(word("bo", 0.6, 0.3));
        assert_eq!(
            words::brawler(&cards, "Bo", words::ALL, false)
                .unwrap()
                .point,
            [0.6, 0.3]
        );
    }
}

#[test]
fn the_result_screen_wins_over_a_concurrent_player_detection() -> Result<()> {
    let (mut menu, _, _) = fixture("")?;
    let assets = crate::test_support::source().join("assets");
    menu.templates = Templates::new(&assets)?;
    let icon = Frame::read(&assets.join("menus/result-first.png"))?;
    let mut pixels = vec![0; 1920 * 1080 * 3];
    for y in 0..icon.h {
        let start = 3 * ((15 + y) * 1920 + 25);
        pixels[start..start + icon.w * 3].copy_from_slice(icon.row(y));
    }
    let frame = Frame::bgr(1920, 1080, pixels)?;
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build()?;
    menu.matches.battle(1., "Bull", SOLO);
    menu.player_seen(1.);
    menu.screen_at = 0.5;
    menu.result_scan_at = 0.5;
    let mut calls = 0;
    let mut detect = || {
        calls += 1;
        Ok("player")
    };
    assert_eq!(
        menu.inspect(&frame, 1.1, false, Some(&pool), &mut detect)?,
        None
    );
    assert_eq!(menu.screen.as_ref().unwrap().label, "rank-1");
    assert_eq!(
        menu.inspect(&frame, 1.2, false, Some(&pool), &mut detect)?,
        None
    );
    assert_eq!(
        menu.inspect(&frame, 1.3, true, Some(&pool), &mut detect)?,
        None
    );
    assert_eq!(calls, 1);
    Ok(())
}
