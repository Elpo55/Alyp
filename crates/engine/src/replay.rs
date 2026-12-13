use crate::{
    combat::{Combat, SimulatedTouch, Touch},
    frame::{Frame, Resize},
    history::matches::{Matches, Progress},
    hud,
    media::{VideoReader, VideoWriter},
    menu::{Gesture, HOLD_SECONDS, Input, Menu, Templates},
    ocr::Reader,
    overlay,
    paths::Paths,
    recording::Recording,
    runtime::Runtime,
    settings::{BRAWL_BALL, GAME_MODES, Point, Settings, TRIO},
    strategy::{Strategy, Tick},
    vision::Vision,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{io::Write, path::Path, sync::Arc, time::Instant};

fn image(path: &Path) -> bool {
    path.extension().and_then(|v| v.to_str()).is_some_and(|s| {
        matches!(
            s.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "bmp"
        )
    })
}

struct InputSimulation<'a> {
    touch: &'a mut SimulatedTouch,
    now: f64,
}

impl Input for InputSimulation<'_> {
    fn enabled(&mut self) -> Result<bool> {
        Ok(true)
    }
    fn tap(&mut self, _: Point) -> Result<()> {
        Ok(())
    }
    fn text(&mut self, _: &str) -> Result<()> {
        Ok(())
    }
    fn enter(&mut self) -> Result<()> {
        Ok(())
    }
    fn keyboard(&mut self) -> Result<bool> {
        Ok(false)
    }
    fn confirmed(&mut self, _: &str) -> bool {
        false
    }
    fn sent_at(&self) -> Option<f64> {
        None
    }
    fn reward(&mut self, action: Gesture) -> Result<Option<f64>> {
        let elapsed = match action {
            Gesture::Drop(p) => {
                for _ in 0..8 {
                    self.touch.press(p, 0.05)?;
                }
                1.1
            }
            Gesture::Hold(p) => {
                self.touch.press(p, HOLD_SECONDS)?;
                HOLD_SECONDS
            }
            Gesture::Swipe(from, to) => {
                self.touch.swipe(from, to, 150)?;
                0.15
            }
            Gesture::Claw { point: p, .. } => {
                self.touch.hold(p, [0.; 2])?;
                0.
            }
            Gesture::Release => {
                self.touch.release()?;
                0.
            }
        };
        Ok(Some(self.now + elapsed))
    }
}

pub enum Source {
    Still(Option<Frame>),
    Video(Box<VideoReader>),
    Trace(Box<Recording>),
}

impl Source {
    pub fn open(
        paths: &Paths,
        path: &Path,
        profile: Option<&Path>,
    ) -> Result<(Self, Settings, f64)> {
        let trace = path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("zip"));
        let still = image(path);
        Ok(if trace {
            let recording = Recording::open(path)?;
            let data = &recording.manifest["settings"];
            let settings = if profile.is_some() {
                Settings::load(profile)?
            } else {
                ensure!(
                    data.is_object(),
                    "The recording has no session settings. Supply a profile with --config."
                );
                Settings::from_value(data.clone())?
            };
            let fps = if let Some(value) = data.get("record_fps") {
                Settings::from_value(json!({"record_fps":value}))?.record_fps
            } else {
                settings.record_fps
            };
            (Source::Trace(Box::new(recording)), settings, fps as f64)
        } else if still {
            (
                Source::Still(Some(Frame::read(path)?)),
                Settings::load(profile)?,
                1.,
            )
        } else {
            let reader = VideoReader::open(paths, path)?;
            let fps = reader.fps;
            (
                Source::Video(Box::new(reader)),
                Settings::load(profile)?,
                fps,
            )
        })
    }
    pub fn read(&mut self) -> Result<Option<(f64, Frame, Option<Value>)>> {
        Ok(match self {
            Self::Still(frame) => frame.take().map(|f| (0., f, None)),
            Self::Video(reader) => reader.read()?.map(|(stamp, f)| (stamp, f, None)),
            Self::Trace(reader) => reader
                .read()?
                .map(|(stamp, f, data)| (stamp, f, Some(data))),
        })
    }
}

struct Export<'a> {
    path: &'a Path,
    tmp: tempfile::TempPath,
    writer: Option<VideoWriter>,
    resize: Resize,
    fps: f64,
}

impl<'a> Export<'a> {
    fn new(path: &'a Path, fps: f64) -> Result<Self> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let suffix = path
            .extension()
            .and_then(|e| e.to_str())
            .context("Choose an output file with an extension")?;
        let tmp = tempfile::Builder::new()
            .prefix(".alyp-")
            .suffix(&format!(".{suffix}"))
            .tempfile_in(parent)?
            .into_temp_path();
        Ok(Self {
            path,
            tmp,
            writer: None,
            resize: Resize::default(),
            fps,
        })
    }

    fn write(&mut self, paths: &Paths, elapsed: f64, frame: &Frame) -> Result<bool> {
        if image(self.path) {
            frame.save(&self.tmp)?;
            return Ok(true);
        }
        let dimensions = [frame.w, frame.h];
        if self.writer.is_none() {
            self.writer = Some(VideoWriter::new(paths, &self.tmp, dimensions, self.fps)?);
        }
        let writer = self.writer.as_mut().unwrap();
        let [w, h] = writer.size();
        if dimensions == [w, h] {
            writer.write(elapsed, frame)?;
        } else {
            let mut canvas = Vec::new();
            self.resize.letterbox(frame, &mut canvas, w, h);
            writer.write(elapsed, &Frame::bgr(w, h, canvas)?)?;
        }
        Ok(false)
    }

    fn finish(self) -> Result<()> {
        if let Some(writer) = self.writer {
            writer.finish()?;
        }
        self.tmp.persist(self.path).map_err(|e| e.error)?;
        Ok(())
    }
}

fn restore(menu: &mut Menu, event: &Value, restore_mode: bool) -> Result<()> {
    let index = event["entry"]
        .as_u64()
        .and_then(|n| n.checked_sub(1))
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n < menu.matches.settings.queue.len())
        .context("Recorded queue entry is missing from the replay profile")?;
    if !menu.matches.complete() && menu.matches.progress.index != index {
        menu.matches.progress = Progress {
            index,
            ..Default::default()
        };
        menu.matches.discard_battle();
    }
    if restore_mode {
        if let Some(flag) = event.get("showdown_hud") {
            menu.showdown_hud = flag == true;
        }
        if let Some(mode) = event["game_mode"]
            .as_str()
            .filter(|m| GAME_MODES.contains(m) || *m == "auto")
        {
            menu.game_mode = mode.into();
        } else if let Some(trio) = event["trio_showdown"].as_bool() {
            menu.game_mode = if trio { TRIO } else { "auto" }.into();
        }
    }
    Ok(())
}

pub fn run(
    paths: &Paths,
    path: &Path,
    output: Option<&Path>,
    profile: Option<&Path>,
    mut stream: impl Write,
) -> Result<usize> {
    if let Some(dest) = output
        && dest.exists()
    {
        ensure!(
            dunce::canonicalize(path)? != dunce::canonicalize(dest)?,
            "Choose an output file different from the source"
        );
    }
    let (mut frames, settings, fps) = Source::open(paths, path, profile)?;
    let trace = matches!(frames, Source::Trace(_));
    let still = matches!(frames, Source::Still(_));
    let settings = Arc::new(settings);
    let mut export = output.map(|p| Export::new(p, fps)).transpose()?;
    let cuda = crate::runtime::select_runtime(paths, &settings, &crate::cancel::Cancel::default())?;
    let runtime = Runtime::load(paths, cuda)?;
    let mut model = None;
    let mut menu = Menu::new(
        Reader::new(runtime.clone(), settings.ocr_threads),
        Matches::replay(settings.clone())?,
        Templates::new(&paths.assets())?,
    );
    let mut strategy = Strategy::default();
    let mut combat = Combat::new(&settings.controls);
    let mut touch = SimulatedTouch::default();
    let mut first = None;
    let mut count = 0;
    while let Some((stamp, raw, recorded)) = frames.read()? {
        let elapsed = stamp - *first.get_or_insert(stamp);
        if settings.minutes > 0. && elapsed >= settings.minutes * 60. {
            break;
        }
        let now = if trace { stamp } else { elapsed };
        touch.actions.clear();
        if let Some(event) = &recorded {
            restore(&mut menu, event, profile.is_none())?;
        }
        let index = menu.matches.progress.index.min(settings.queue.len() - 1);
        if model.is_none() {
            model = Some(Vision::new(paths, &runtime, &settings, false)?);
        }
        let vision = model.as_mut().unwrap();
        let start = Instant::now();
        let frame = raw.crop(settings.viewport);
        let captured = recorded
            .as_ref()
            .and_then(|v| v["captured"].as_f64())
            .unwrap_or(now);
        let connection = !menu.lobby.selecting() && hud::connection_panel(&frame);
        let (labels, terrain) = if !menu.needs_vision(&frame, captured, connection)? {
            (Vec::new(), None)
        } else {
            vision.analyze(&frame, settings.confidence, true, Some(captured))?
        };
        menu.reader.use_provider(vision.provider());
        let battle = labels.iter().any(|o| o.label == "player");
        if battle || connection {
            menu.cancel_reward(&mut touch)?;
        }
        let intro = !still && battle && menu.wait_for_intro(&frame, captured, || captured)?;
        let tick = Tick {
            frame: &frame,
            objects: if intro { &[] } else { &labels },
            terrain: if intro { None } else { terrain.as_ref() },
            entry: &settings.queue[index],
            settings: &settings,
            now,
            captured_at: captured,
            showdown: battle && menu.in_showdown(&labels),
            ball: menu.game_mode == BRAWL_BALL,
        };
        let decision = strategy.decide(&tick)?;
        let mut complete = false;
        let action = if intro {
            json!({"state":"Waiting for match to start","tap":null,"text":null,"result":null})
        } else if battle {
            menu.reconnecting = false;
            combat.apply(&mut touch, &decision, &tick, || true)?;
            strategy.movement(combat.direction, now);
            menu.matches
                .battle(now, &menu.lobby.selected, &menu.game_mode);
            menu.player_seen(captured);
            Value::Null
        } else {
            if combat.active() {
                combat.reset(&mut touch)?;
            }
            complete = menu.evaluate(
                &frame,
                &mut InputSimulation {
                    touch: &mut touch,
                    now,
                },
                now,
                captured,
                connection,
            )?;
            if menu.in_lobby {
                vision.release(settings.low_memory_cpu);
                strategy = Strategy::default();
            }
            let action = menu.action.as_ref();
            json!({
                "state": menu.state,
                "tap": action.and_then(|a| a.point),
                "text": action.and_then(|a| a.text.as_deref()),
                "result": menu.outcome,
            })
        };
        let ms = (start.elapsed().as_secs_f64() * 100000.).round_ties_even() / 100.;
        let mut data = json!({
            "frame": count,
            "ms": ms,
            "time": now,
            "entry": index + 1,
            "completed": menu.matches.complete(),
            "decision": decision,
            "simulated_controls": touch.actions,
            "provider": vision.provider().name(),
            "menu": action,
            "objects": labels,
        });
        if let Some(recorded) = recorded {
            data["recorded"] = recorded;
        }
        serde_json::to_writer(&mut stream, &data)?;
        stream.write_all(b"\n")?;
        count += 1;
        if let Some(writer) = &mut export {
            let img = overlay::render(&frame, &labels, &decision.path, decision.aim, None)?;
            if writer.write(paths, elapsed, &img)? {
                break;
            }
        }
        if complete && !trace {
            break;
        }
    }
    ensure!(count > 0, "No readable frames in the input");
    if let Some(export) = export {
        export.finish()?;
    }
    Ok(count)
}
