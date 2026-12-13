mod stats;

use alyp_engine::{
    cancel::Cancel,
    combat::{Combat, SimulatedTouch},
    frame::Frame,
    menu::Templates,
    ocr::Reader,
    paths::Paths,
    replay::Source,
    runtime::{self, Runtime},
    settings::{BRAWL_BALL, DUO, GAME_MODES, SOLO, Settings, TRIO},
    strategy::{Strategy, Tick},
    vision::{Terrain, Vision},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use stats::{cpu_time, memory, percentile, round};
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, clap::ValueEnum)]
enum Stage {
    Match,
    Ocr,
    Menus,
}

#[derive(clap::Args)]
pub struct Options {
    source: PathBuf,
    #[arg(long, default_value = "match")]
    stage: Stage,
    #[arg(long)]
    provider: Option<String>,
    #[arg(long)]
    models: Option<PathBuf>,
    #[arg(long, default_value_t = 4, value_parser = clap::value_parser!(u32).range(1..=32))]
    threads: u32,
    #[arg(long)]
    low_memory_cpu: bool,
    #[arg(long)]
    gpu_fp16: bool,
    #[arg(long, default_value_t = 120, value_parser = clap::value_parser!(u32).range(1..=1000000))]
    frames: u32,
    #[arg(long, help = "Simulate a frame rate for video without timestamps")]
    input_fps: Option<f64>,
    #[arg(long, default_value_t = 3)]
    warmup: u32,
    #[arg(
        long,
        conflicts_with = "pan",
        help = "Alternate identical images stored in separate buffers"
    )]
    cached_image: bool,
    #[arg(long, help = "Simulate a camera pan at 20 FPS")]
    pan: bool,
    #[arg(long, help = "Recompute terrain for every changed frame")]
    full_terrain: bool,
    #[arg(long, conflicts_with_all = ["full_terrain", "memory"], help = "Compare terrain and controls against full recomputation")]
    verify_terrain: bool,
    #[arg(long)]
    memory: bool,
}

struct Simulation {
    strategy: Strategy,
    combat: Combat,
    touch: SimulatedTouch,
}

impl Simulation {
    fn new(settings: &Settings) -> Self {
        Self {
            strategy: Strategy::default(),
            combat: Combat::new(&settings.controls),
            touch: SimulatedTouch::default(),
        }
    }

    fn step(&mut self, tick: &Tick, commands: bool) -> Result<()> {
        let decision = self.strategy.decide(tick)?;
        let direction = if commands {
            self.touch.actions.clear();
            if tick.terrain.is_some() {
                self.combat
                    .apply(&mut self.touch, &decision, tick, || true)?;
            } else if self.combat.active() {
                self.combat.reset(&mut self.touch)?;
            }
            self.combat.direction
        } else {
            decision.direction
        };
        self.strategy.movement(direction, tick.now);
        Ok(())
    }
}

#[derive(Default)]
struct Accuracy {
    changes: usize,
    max_fraction: f64,
    actions: usize,
}

impl Accuracy {
    fn compare(&mut self, expected: &Terrain, actual: &Terrain) -> Result<()> {
        ensure!(
            actual.w == expected.w && actual.h == expected.h,
            "Terrain dimensions differ"
        );
        let delta = actual
            .data
            .iter()
            .zip(expected.data.iter())
            .filter(|(a, b)| a != b)
            .count();
        self.changes += usize::from(delta > 0);
        self.max_fraction = self
            .max_fraction
            .max(delta as f64 / actual.data.len() as f64);
        Ok(())
    }
}

fn pan(image: &Frame, offset: usize) -> Result<Frame> {
    let mut bytes = image.copy_pixels();
    for row in bytes.as_chunks_mut::<3>().0.chunks_exact_mut(image.w) {
        row.rotate_right(offset % image.w);
    }
    Frame::bgr(image.w, image.h, bytes)
}

#[derive(Default)]
struct Measurements {
    vision: Vec<f64>,
    decisions: Vec<f64>,
    wall: Vec<f64>,
    cpu: f64,
    peak: u64,
}

impl Measurements {
    fn finish(mut self) -> Result<Value> {
        ensure!(!self.wall.is_empty(), "No frames after warmup");
        for samples in [&mut self.vision, &mut self.decisions, &mut self.wall] {
            samples.sort_unstable_by(f64::total_cmp);
        }
        let count = self.wall.len();
        Ok(json!({
            "frames": count,
            "mean_ms": round(self.wall.iter().sum::<f64>() / count as f64),
            "median_ms": percentile(&self.wall, 0.5),
            "p95_ms": percentile(&self.wall, 0.95),
            "vision_p95_ms": percentile(&self.vision, 0.95),
            "decision_p95_ms": percentile(&self.decisions, 0.95),
            "process_cpu_ms_per_frame": round(self.cpu / count as f64)
        }))
    }
}

pub fn run(paths: &Paths, profile: Option<&Path>, args: Options) -> Result<Value> {
    let (mut frames, mut settings, _) = Source::open(paths, &args.source, profile)?;
    let single = matches!(frames, Source::Still(_));
    let video = matches!(frames, Source::Video(_));
    ensure!(
        !args.pan && !args.cached_image || single,
        "--pan and --cached-image require an image"
    );
    ensure!(
        args.input_fps
            .is_none_or(|fps| video && fps.is_finite() && fps > 0.),
        "--input-fps requires a video and a positive frame rate"
    );
    ensure!(
        !(args.verify_terrain || args.full_terrain)
            || args.stage == Stage::Match && (!single || args.pan),
        "Terrain options require a video, recording or --pan in the match stage"
    );
    ensure!(
        !args.verify_terrain
            || matches!(
                args.provider.as_deref(),
                Some("cpu" | "dml" | "cuda" | "coreml")
            ),
        "Choose cpu, dml, cuda or coreml to compare terrain"
    );
    ensure!(args.warmup <= 100000, "Invalid warmup");
    if let Some(provider) = args.provider {
        settings.provider = provider;
    }
    settings.threads = args.threads as usize;
    settings.low_memory_cpu = args.low_memory_cpu;
    settings.gpu_fp16 = args.gpu_fp16;
    let mut detector = None;
    let mut reader = None;
    let mut templates = None;
    let mut comparison = None;
    let startup = Instant::now();
    if args.stage == Stage::Menus {
        templates = Some(Templates::new(&paths.assets())?);
    } else {
        let cuda = runtime::select_runtime(paths, &settings, &Cancel::default())?;
        let rt = Runtime::load(paths, cuda)?;
        if args.stage == Stage::Ocr {
            let mut ocr = Reader::new(rt.clone(), settings.threads);
            ocr.prepare(rt.candidates(&settings.provider)?[0])?;
            reader = Some(ocr);
        } else {
            let model =
                || Vision::with_models(paths, args.models.as_deref(), &rt, &settings, false);
            detector = Some(model()?);
            if args.verify_terrain {
                comparison = Some((model()?, Simulation::new(&settings)));
            }
        }
    }
    let startup_ms = startup.elapsed().as_secs_f64() * 1000.;
    let first = if args.memory { memory().rss } else { 0 };
    let mut verification = Accuracy::default();
    let mut stats = Measurements::default();
    let mut simulation = Simulation::new(&settings);
    let mut mode = settings.game_mode.as_str();
    let mut battles = 0;
    let mut reused = 0;
    let mut timestamped = 0;
    let mut duplicate = None;
    let simulated_fps = if args.pan { Some(20.) } else { args.input_fps };
    let epoch = Instant::now();
    let mut initial_ms = 0.;
    for i in 0..args.warmup + args.frames {
        let (stamp, raw, event) = if let Source::Still(Some(image)) = &frames {
            (
                i as f64 / 20.,
                if args.pan {
                    pan(image, i as usize % 8)?
                } else if args.cached_image && i % 2 == 1 {
                    if duplicate.is_none() {
                        duplicate = Some(Frame::bgr(image.w, image.h, image.copy_pixels())?);
                    }
                    duplicate.as_ref().unwrap().clone()
                } else {
                    image.clone()
                },
                None,
            )
        } else if let Some(sample) = frames.read()? {
            sample
        } else {
            break;
        };
        let recorded = match &frames {
            Source::Still(_) => false,
            Source::Trace(_) => true,
            Source::Video(reader) => reader.timestamped(),
        };
        ensure!(
            args.input_fps.is_none() || !recorded,
            "--input-fps is only for video without timestamps"
        );
        let timed = recorded || simulated_fps.is_some();
        ensure!(
            !args.verify_terrain || timed,
            "Use --input-fps to compare terrain in un-timestamped video"
        );
        let now = match simulated_fps {
            Some(fps) => i as f64 / fps,
            None if recorded => stamp,
            None => epoch.elapsed().as_secs_f64(),
        };
        let record = event.unwrap_or(Value::Null);
        let captured = record["captured"].as_f64().unwrap_or(now);
        let frame = raw.crop(settings.viewport);
        let index = record
            .get("entry")
            .map_or(Some(0), |e| e.as_u64()?.checked_sub(1))
            .context("Invalid queue entry")?;
        let entry = settings
            .queue
            .get(index as usize)
            .context("Queue entry missing in the profile")?;
        if let Some(value) = record["game_mode"].as_str() {
            if let Some(valid) = GAME_MODES
                .iter()
                .copied()
                .chain(["auto"])
                .find(|&v| v == value)
            {
                mode = valid;
            }
        } else if let Some(trio) = record["trio_showdown"].as_bool() {
            mode = if trio { TRIO } else { "auto" };
        }
        let measured = i >= args.warmup;
        let cpu = cpu_time();
        let start = Instant::now();
        let mut decision_ms = 0.;
        if let Some(vision) = &mut detector {
            if single && !args.cached_image && !args.pan {
                vision.invalidate();
            }
            let stamp = (!args.full_terrain && timed).then_some(captured);
            let (objects, terrain) = vision.analyze(&frame, settings.confidence, true, stamp)?;
            let tick = Tick {
                frame: &frame,
                objects: &objects,
                terrain: terrain.as_ref(),
                entry,
                settings: &settings,
                now,
                captured_at: captured,
                showdown: matches!(mode, SOLO | DUO | TRIO)
                    || mode == "auto" && record["showdown_hud"] == true,
                ball: mode == BRAWL_BALL,
            };
            let before = Instant::now();
            simulation.step(&tick, args.verify_terrain)?;
            decision_ms = before.elapsed().as_secs_f64() * 1000.;
            if measured {
                battles += usize::from(terrain.is_some());
                reused += usize::from(vision.terrain_reused);
            }
            if let Some((full, reference)) = &mut comparison {
                let (labels, mask) = full.analyze(&frame, settings.confidence, true, None)?;
                ensure!(
                    labels == objects && terrain.is_some() == mask.is_some(),
                    "Detections changed at frame {i}"
                );
                reference.step(
                    &Tick {
                        terrain: mask.as_ref(),
                        ..tick
                    },
                    true,
                )?;
                if measured {
                    if let (Some(a), Some(b)) = (&mask, &terrain) {
                        verification.compare(a, b)?;
                    }
                    verification.actions +=
                        usize::from(reference.touch.actions != simulation.touch.actions);
                }
            }
        } else if let Some(ocr) = &mut reader {
            if single && !args.cached_image && !args.pan {
                ocr.invalidate();
            }
            ocr.read(&frame)?;
        } else if let Some(menu) = &mut templates {
            if single && !args.cached_image && !args.pan {
                menu.invalidate();
            }
            menu.find(&frame, None)?;
        }
        let wall = start.elapsed().as_secs_f64() * 1000.;
        if i == 0 {
            initial_ms = wall;
        }
        if measured {
            timestamped += usize::from(recorded);
            stats.cpu += cpu_time() - cpu;
            stats.wall.push(wall);
            stats.vision.push(wall - decision_ms);
            stats.decisions.push(decision_ms);
        }
        if args.memory {
            stats.peak = stats.peak.max(memory().rss);
        }
    }
    if args.verify_terrain {
        ensure!(battles > 0, "No measured frames contained a player");
        return Ok(json!({
            "provider": detector.as_ref().map(|m| m.provider().name()),
            "terrain_model": detector.as_ref().and_then(Vision::terrain_model),
            "frames": stats.wall.len(),
            "battle_frames": battles,
            "reused_terrain_frames": reused,
            "frames_with_different_terrain": verification.changes,
            "frames_with_different_controls": verification.actions,
            "largest_terrain_pixel_change_percent": (verification.max_fraction * 1e6).round() / 1e4
        }));
    }
    let peak = stats.peak;
    let mut result = stats.finish()?;
    let fields = result.as_object_mut().unwrap();
    fields.insert("os".into(), stats::system().into());
    fields.insert("timestamped_frames".into(), timestamped.into());
    fields.insert("simulated_fps".into(), json!(simulated_fps));
    fields.insert(
        "stage".into(),
        match args.stage {
            Stage::Match => "match",
            Stage::Ocr => "ocr",
            Stage::Menus => "menus",
        }
        .into(),
    );
    fields.insert(
        "workload".into(),
        (if args.pan {
            "camera_pan"
        } else if args.cached_image {
            "cached_image"
        } else if single {
            "image_inference"
        } else if video {
            "video"
        } else {
            "trace"
        })
        .into(),
    );
    fields.insert("setup_ms".into(), round(startup_ms).into());
    fields.insert("first_frame_ms".into(), round(initial_ms).into());
    if let Some(model) = &detector {
        let full_terrain = args.full_terrain
            || !model.supports_terrain_reuse()
            || (timestamped == 0 && simulated_fps.is_none());
        let low_memory = args.low_memory_cpu && model.provider() == runtime::Provider::Cpu;
        fields.insert("requested_cpu_threads".into(), args.threads.into());
        fields.insert("cpu_thread_budget".into(), model.cpu_thread_budget().into());
        fields.insert("low_memory_cpu".into(), low_memory.into());
        fields.insert("full_terrain".into(), full_terrain.into());
        fields.insert("provider".into(), model.provider().name().into());
        fields.insert(
            "pose_models".into(),
            json!({
                "entities": model.entity_model(),
                "objectives": model.objective_model(),
            }),
        );
        if model.provider() == runtime::Provider::Cuda {
            fields.insert("cuda_graphs".into(), json!(model.cuda_graphs()));
        }
        fields.insert("terrain_model".into(), json!(model.terrain_model()));
        fields.insert("frames_with_terrain".into(), battles.into());
        fields.insert("reused_terrain_frames".into(), reused.into());
    }
    if let Some(ocr) = &reader {
        fields.insert("provider".into(), ocr.provider().name().into());
    }
    if args.memory {
        if let Some(count) = stats::process_threads() {
            fields.insert("process_threads".into(), count.into());
        }
        memory().add_to(&mut result, first, peak);
    }
    Ok(result)
}
