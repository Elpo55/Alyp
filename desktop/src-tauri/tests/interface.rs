#![cfg(feature = "interface-test")]

mod common;

use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::process::Command;
use std::time::Duration;
use std::{fs, path::Path};
use wait_timeout::ChildExt;

fn legacy_workspace(root: &Path) -> Result<()> {
    let workspace = root.join("workspace");
    fs::create_dir_all(&workspace)?;
    let files = root.join("Test files");
    fs::create_dir(&files)?;
    fs::copy(root.join("screen.png"), files.join("Écran.png"))?;
    fs::write(
        files.join("Sample.pyla"),
        "{\"name\":\"Sample\"}\nmovement=(0,0)\n",
    )?;
    let mut roster = vec![
        json!({"name":"Bull","trophies":700}),
        json!({"name":"Jessie","trophies":100}),
    ];
    for name in [
        "Shelly", "Colt", "Nita", "Penny", "Piper", "Mortis", "Max", "Bibi", "Brock", "Bo", "R-T",
    ] {
        roster.push(json!({"name":name,"trophies":1250}));
    }
    let snapshot = json!({
        "tag": "QQQ", "name": "Alex", "roster": roster,
        "fetchedAt": "2026-03-16T08:30:12Z"
    });
    let preferences = json!({
        "device": "127.0.0.1:5555",
        "fileDirectory": files,
        "profile": "player_tag = \"QQQ\"\nprovider = \"cpu\"\ncapture = \"snapshot\"\n[[queue]]\nbrawler = \"Jessie\"\nwins = 3",
        "pushTag": "QQQ",
        "pushGoal": "1000",
        "pushRoster": snapshot.to_string(),
    });
    fs::write(workspace.join("workspace.json"), preferences.to_string())?;
    Ok(())
}

fn populate_history(root: &Path) -> Result<()> {
    let db = alyp_engine::history::open(&root.join("history"))?;
    db.execute_batch("
        BEGIN;
        INSERT INTO run_accounts VALUES ('test', 'QQQ');
        WITH RECURSIVE items(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM items WHERE n < 156)
        INSERT INTO matches (id, ended, brawler, outcome, seconds, mode, run, game_mode)
        SELECT n, strftime('%Y-%m-%dT%H:%M:%SZ','2026-03-16','+' || n || ' minutes'),
               CASE WHEN n > 30 THEN 'Bull' ELSE 'Jessie' END, 'win', 55, 'autoplay', 'test', 'brawl_ball'
        FROM items;
        INSERT INTO match_trophies SELECT id, 100 + id * 8, 108 + id * 8 FROM matches;
        WITH RECURSIVE items(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM items WHERE n < 206)
        INSERT INTO session_events (run, recorded, serial, mode, level, message)
        SELECT 'test', strftime('%Y-%m-%dT%H:%M:%SZ','2026-03-16','+' || n || ' seconds'),
               'emulator-5554', 'autoplay', 'info', 'Event ' || n FROM items;
        COMMIT;
    ")?;
    Ok(())
}

#[test]
fn desktop_layout_and_preferences() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let adb = common::adb(root)?;
    alyp_engine::frame::Frame::bgr(640, 360, vec![96; 640 * 360 * 3])?
        .save(&root.join("screen.png"))?;
    legacy_workspace(root)?;
    for (i, size) in ["normal", "compact", "wide"].iter().enumerate() {
        if i == 1 {
            populate_history(root)?;
        }
        let report = root.join("interface.json");
        let mut process = Command::new(env!("CARGO_BIN_EXE_Alyp"))
            .current_dir(root)
            .env("ALYP_ADB", &adb)
            .env("ALYP_DATA", root)
            .env("ALYP_OFFLINE", "1")
            .env("ALYP_TEST_RENDERER", "1")
            .env("ALYP_TEST_SIZE", size)
            .stdout(fs::File::create(&report)?)
            .spawn()?;
        let Some(status) = process.wait_timeout(Duration::from_secs(90))? else {
            let _ = process.kill();
            let _ = process.wait();
            bail!("Timed out while testing the {size} layout");
        };
        ensure!(status.success(), "Alyp exited with {status}");
        let result: Value = serde_json::from_slice(&fs::read(report)?)?;
        println!("{result}");
        ensure!(
            result["ok"] == true && result["restored"] == (i != 0),
            "{size} layout: {result}"
        );
        let exported = fs::read_to_string(root.join("Test files").join(format!("{size}.toml")))?;
        let profile = alyp_engine::settings::Settings::parse(&exported)?;
        assert_eq!(profile.queue.len(), 2);
        assert_eq!(profile.viewport, [0.05, 0.1, 0.95, 0.9]);
        assert!((profile.controls["move"][0] - 0.2).abs() < 0.0001);
        assert!(profile.pyla_styles.contains_key("Sample"));
        if *size == "wide" {
            ensure!(
                result["session"] == true,
                "Session controls were not exercised"
            );
        }
    }
    #[cfg(windows)]
    for _ in 0..50 {
        let webview = root.join("history/WebView");
        if !webview.exists() || std::fs::remove_dir_all(&webview).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    temp.close()?;
    Ok(())
}
