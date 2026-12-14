use crate::{host::Options, window};
use alyp_engine::{
    Service,
    android::{Adb, Device},
    cancel::Cancel,
    diagnostics, history,
    paths::Paths,
    replay, runtime,
    settings::Settings,
};
use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "alyp", version)]
struct Args {
    #[arg(long, global = true, hide = true)]
    user_data_dir: Option<PathBuf>,
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    Desktop,
    #[command(hide = true)]
    DesktopService,
    #[command(hide = true)]
    SessionWorker,
    #[cfg(windows)]
    #[command(hide = true)]
    InferenceWorker,
    #[command(about = "Run an Android session")]
    Run {
        #[arg(long)]
        device: Option<String>,
    },
    #[command(about = "Confirm a brawler selected in the lobby")]
    Confirm {
        brawler: String,
        #[arg(long)]
        device: Option<String>,
    },
    #[command(about = "Run the Discord bot")]
    Discord {
        #[arg(long)]
        device: Option<String>,
    },
    #[command(about = "Run the Telegram bot")]
    Telegram {
        #[arg(long)]
        device: Option<String>,
    },
    #[command(about = "List connected Android devices")]
    Devices,
    #[command(about = "Connect an Android device by ADB address")]
    Connect {
        address: String,
    },
    #[command(about = "Calibrate controls using a screenshot")]
    Calibrate {
        #[arg(long, conflicts_with = "device")]
        image: Option<PathBuf>,
        #[arg(long)]
        device: Option<String>,
        #[arg(long)]
        output: PathBuf,
    },
    #[command(about = "Show recent matches")]
    History,
    #[command(about = "Measure local inference on an image, video or recording")]
    Benchmark(crate::benchmark::Options),
    #[command(
        about = "Measure Android capture and full-frame inference without sending touch input"
    )]
    DeviceBenchmark {
        #[arg(long, required_unless_present = "pipe")]
        device: Option<String>,
        #[arg(long, hide = true, conflicts_with = "device")]
        pipe: bool,
    },
    #[command(about = "Check the vision models and Android capture")]
    Doctor {
        #[arg(long)]
        device: Option<String>,
    },
    #[command(about = "Analyze an image, video or recording")]
    Replay {
        source: PathBuf,
        #[arg(long)]
        output: Option<PathBuf>,
    },
    #[command(hide = true)]
    Probe {
        provider: String,
        #[arg(long)]
        quick: bool,
        #[arg(long)]
        half: bool,
        #[arg(long, default_value_t = 4, value_parser = clap::value_parser!(u32).range(1..=32))]
        threads: u32,
    },
}

fn history_list(paths: &Paths) -> Result<()> {
    let mut db = history::open(&paths.history)?;
    history::import_legacy(&mut db, &paths.history)?;
    let mut statement = db.prepare(&format!(
        "SELECT coalesce(ended,'None'), coalesce(brawler,'None'), coalesce(outcome,'None'),
                coalesce(cast(round(seconds) AS TEXT),'None'), coalesce(mode,'None')
         FROM matches
         ORDER BY {} DESC, id DESC LIMIT 100",
        history::CLOCK
    ))?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        println!(
            "{}\t{}\t{}\t{}\t{}",
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?
        );
    }
    Ok(())
}

#[cfg(windows)]
fn configure_inference_process() {
    use windows_sys::Win32::System::{
        Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
        Threading::{
            GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
            ProcessPowerThrottling, SetProcessInformation,
        },
    };

    let mut power = SYSTEM_POWER_STATUS::default();
    let no_battery = 128;
    if unsafe { GetSystemPowerStatus(&mut power) } == 0
        || power.ACLineStatus != 1
        || power.BatteryFlag != no_battery
        || power.SystemStatusFlag != 0
    {
        return;
    }
    let policy = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            std::ptr::from_ref(&policy).cast(),
            std::mem::size_of_val(&policy) as u32,
        );
    }
}

pub fn run() -> Result<()> {
    let args = Args::parse();
    let paths = Paths::discover(args.user_data_dir)?;
    let config = args.config;
    let command = args.command.unwrap_or(Command::Desktop);
    #[cfg(windows)]
    if matches!(
        command,
        Command::SessionWorker
            | Command::InferenceWorker
            | Command::Probe { .. }
            | Command::Benchmark(_)
            | Command::DeviceBenchmark { .. }
    ) {
        configure_inference_process();
    }
    match command {
        Command::Desktop => {
            #[cfg(any(windows, target_os = "macos"))]
            if !cfg!(debug_assertions)
                && (!paths.assets().is_dir()
                    || !paths.runtime().is_dir()
                    || !paths.libraries().is_dir())
            {
                #[cfg(windows)]
                anyhow::bail!(
                    "Alyp could not find its files. Extract the entire ZIP into a folder, then open Alyp.exe from that folder."
                );
                #[cfg(target_os = "macos")]
                anyhow::bail!(
                    "Alyp.app is incomplete. Extract the entire ZIP and move Alyp.app to Applications."
                );
            }
            window::run(
                paths,
                Options {
                    config,
                    ..Default::default()
                },
            )?;
        }
        Command::DesktopService => {
            Service::new(paths).serve(std::io::stdin().lock(), std::io::stdout().lock())?
        }
        Command::SessionWorker => alyp_engine::session::run_worker(&paths)?,
        #[cfg(windows)]
        Command::InferenceWorker => alyp_engine::vision::run_worker(&paths)?,
        Command::Run { device } => {
            let language = crate::language::saved(&paths.workspace);
            let mut session = alyp_engine::session::Controller::new(
                paths,
                device.as_deref(),
                Settings::load(config.as_deref())?,
            )?;
            session.start(None)?;
            let mut previous = String::new();
            loop {
                let status = session.status()?;
                let state = status["state"].as_str().unwrap_or_default();
                if status["failed"] == true {
                    anyhow::bail!("{}", language.event(state));
                }
                if previous != state {
                    println!("{}", language.event(state));
                    previous = state.into();
                }
                if status["active"] != true {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
        Command::Confirm { brawler, device } => {
            let language = crate::language::saved(&paths.workspace);
            let mut session = alyp_engine::session::Controller::new(
                paths,
                device.as_deref(),
                Settings::default(),
            )?;
            session
                .confirm_named(language.canonical(&brawler))
                .map_err(|error| {
                    anyhow::anyhow!(language.event(&error.to_string()).into_owned())
                })?;
            println!("{}", language.text("Brawler confirmed."));
        }
        Command::Discord { device } => alyp_engine::bots::serve(
            "discord",
            &paths,
            crate::language::saved(&paths.workspace),
            device.as_deref(),
            Settings::load(config.as_deref())?,
        )?,
        Command::Telegram { device } => alyp_engine::bots::serve(
            "telegram",
            &paths,
            crate::language::saved(&paths.workspace),
            device.as_deref(),
            Settings::load(config.as_deref())?,
        )?,
        Command::Devices => {
            for (serial, state) in Adb::new(&paths)?.discover("", true, &Cancel::default())? {
                println!("{serial}\t{state}");
            }
        }
        Command::Connect { address } => println!(
            "{}",
            Adb::new(&paths)?.connect(&address, &Cancel::default())?.0
        ),
        Command::History => history_list(&paths)?,
        Command::Benchmark(options) => {
            let report = crate::benchmark::run(&paths, config.as_deref(), options)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        Command::DeviceBenchmark { device, .. } => {
            if let Some(serial) = device {
                let settings = Settings::load(config.as_deref())?;
                let report = diagnostics::measure(&paths, &serial, settings)?;
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                diagnostics::measure_from_input(&paths)?;
            }
        }
        Command::Doctor { device } => {
            let report = diagnostics::doctor(
                &paths,
                &Settings::load(config.as_deref())?,
                device.as_deref(),
            )?;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        Command::Replay { source, output } => {
            replay::run(
                &paths,
                &source,
                output.as_deref(),
                config.as_deref(),
                std::io::stdout().lock(),
            )?;
        }
        Command::Calibrate {
            image,
            device,
            output,
        } => {
            let folder;
            let source = if let Some(path) = image {
                path
            } else {
                folder = tempfile::tempdir()?;
                let path = folder.path().join("capture.png");
                Device::select(Adb::new(&paths)?, device.as_deref(), Cancel::default())?
                    .screenshot(30)?
                    .save(&path)?;
                path
            };
            window::run(
                paths,
                Options {
                    config,
                    image: Some(source),
                    output: Some(output),
                    ..Default::default()
                },
            )?;
        }
        Command::Probe {
            provider,
            half,
            threads,
            quick,
        } => {
            println!(
                "{}",
                runtime::benchmark(&paths, &provider, half, threads as usize, quick)?
            );
        }
    }
    Ok(())
}
