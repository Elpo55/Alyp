use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn isolated(folder: &Path) -> Command {
    let exe =
        std::env::var_os("ALYP_TEST_APP").unwrap_or_else(|| env!("CARGO_BIN_EXE_Alyp").into());
    let mut command = Command::new(exe);
    command
        .current_dir(folder)
        .env_remove("ALYP_DATA")
        .env("ALYP_DESKTOP_STORAGE", "local")
        .env("ALYP_OFFLINE", "1")
        .env("APPDATA", folder.join("roaming"))
        .env("LOCALAPPDATA", folder.join("local"))
        .env("XDG_DATA_HOME", folder.join("local"))
        .env("XDG_CONFIG_HOME", folder.join("roaming"))
        .env("HOME", folder)
        .env("USERPROFILE", folder);
    command
}

#[test]
fn redirected_history_preserves_partial_legacy_rows() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let root = folder.path();
    let mut client = isolated(root)
        .arg("desktop-service")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    writeln!(
        client.stdin.take().unwrap(),
        "{}",
        json!({"cmd":"dataDirectory"})
    )?;
    let output = client.wait_with_output()?;
    ensure!(output.status.success(), "Desktop service failed");
    let returned = serde_json::from_slice::<Value>(&output.stdout)?;
    let data = root.join("local/Alyp");
    assert_eq!(Path::new(returned["ok"].as_str().unwrap()), data);
    let source = root.join(".alyp");
    std::fs::create_dir(&source)?;
    rusqlite::Connection::open(source.join("matches.sqlite3"))?.execute_batch(
        "CREATE TABLE matches(id INTEGER PRIMARY KEY, ended TEXT, brawler TEXT, outcome TEXT, seconds REAL);
         INSERT INTO matches VALUES(1, '2026-03-01', 'BULL', 'win', NULL);
         INSERT INTO matches VALUES(2, '2026-03-02', NULL, 'loss', 71.9);"
    )?;
    for _ in 0..2 {
        let output = isolated(root).arg("history").output()?;
        ensure!(output.status.success(), "History command failed");
        let rows = String::from_utf8(output.stdout)?;
        assert_eq!(
            rows.lines().collect::<Vec<_>>(),
            [
                "2026-03-02\tNone\tloss\t72.0\tlegacy",
                "2026-03-01\tBULL\twin\tNone\tlegacy"
            ],
        );
    }
    Ok(())
}
