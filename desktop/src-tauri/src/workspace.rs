use anyhow::{Result, ensure};
use rusqlite::{Connection, Error, ErrorCode, OptionalExtension, TransactionBehavior, params};
use serde_json::Value;
use std::{collections::HashMap, fs, io, path::Path, time::Duration};

type Entries = HashMap<String, String>;

pub struct Workspace {
    db: Connection,
    seen: Entries,
    pending: Entries,
}

fn accepted(key: &str, value: &str) -> bool {
    let limit = match key {
        "profile" => 1 << 20,
        "name" => 256,
        "displayName" => 48,
        "fileDirectory" => 32768,
        "theme" => 32,
        "language" => return crate::language::supported(value),
        "sidebarDancer"
        | "discordGoalAlerts"
        | "discordFailureAlerts"
        | "telegramGoalAlerts"
        | "telegramFailureAlerts" => 1,
        "pushTag" => 21,
        "pushGoal" => 16,
        "pushOrder" => 7,
        "pushKey" => 16384,
        "pushKeyV2" if value.is_empty() || crate::vault::supported(value) => 16384,
        "pushRoster" => 65536,
        "device" | "deviceAddress" => 512,
        "discordOwner" | "discordGuild" | "telegramOwner" => 20,
        "discordToken" | "telegramToken" if value.is_empty() || value.starts_with("encrypted:") => {
            4096
        }
        "discordTokenV2" | "telegramTokenV2"
            if value.is_empty() || crate::vault::supported(value) =>
        {
            4096
        }
        "discordReportMinutes" | "telegramReportMinutes" => 2,
        _ => return false,
    };
    value.len() <= limit || value.encode_utf16().count() <= limit
}

pub fn message(error: &anyhow::Error) -> String {
    let code = error
        .downcast_ref::<Error>()
        .and_then(Error::sqlite_error_code);
    match code {
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => {
            "Another window is saving this workspace. Try again.".to_string()
        }
        Some(ErrorCode::ReadOnly | ErrorCode::PermissionDenied) => {
            "Alyp cannot write to the workspace folder.".to_string()
        }
        Some(ErrorCode::DiskFull) => {
            "There is not enough disk space to save the workspace.".to_string()
        }
        _ => error.to_string(),
    }
}

impl Workspace {
    pub fn open(folder: &Path) -> Result<Self> {
        fs::create_dir_all(folder)?;
        let mut db = Connection::open(folder.join("workspace.sqlite3"))?;
        db.busy_timeout(Duration::from_secs(2))?;
        db.execute_batch("PRAGMA synchronous=FULL;
            CREATE TABLE IF NOT EXISTS workspace(key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS player_rosters(tag TEXT PRIMARY KEY, snapshot TEXT NOT NULL);")?;
        if !db
            .prepare("SELECT 1 FROM workspace WHERE key='_imported'")?
            .exists([])?
        {
            let previous = match fs::read(folder.join("workspace.json")) {
                Ok(data) => serde_json::from_slice::<Value>(&data).unwrap_or_default(),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Value::Null,
                Err(e) => return Err(e.into()),
            };
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if tx.execute(
                "INSERT OR IGNORE INTO workspace VALUES('_imported','1')",
                [],
            )? == 1
                && let Some(map) = previous.as_object()
            {
                let mut stmt = tx.prepare("INSERT OR IGNORE INTO workspace VALUES(?,?)")?;
                for (key, value) in map {
                    if let Some(raw) = value.as_str().filter(|v| accepted(key, v)) {
                        stmt.execute(params![key, raw])?;
                    }
                }
            }
            tx.commit()?;
        }
        let seen = db
            .prepare("SELECT key,value FROM workspace")?
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|(k, v)| accepted(k, v))
            .collect();
        Ok(Self {
            db,
            seen,
            pending: Entries::new(),
        })
    }

    pub fn get(&self, key: &str) -> Result<Option<String>> {
        if let Some(v) = self.pending.get(key) {
            return Ok(Some(v.clone()));
        }
        let value: Option<String> = self
            .db
            .prepare_cached("SELECT value FROM workspace WHERE key=?")?
            .query_row([key], |r| r.get(0))
            .optional()?;
        Ok(value.filter(|v| accepted(key, v)))
    }

    pub fn text(&self, key: &str) -> Result<String> {
        Ok(self.get(key)?.unwrap_or_default())
    }

    pub fn roster(&self, tag: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row(
                "SELECT snapshot FROM player_rosters WHERE tag=?",
                [tag],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn stage(&mut self, values: &[(&str, &str)], force: bool) -> Result<()> {
        for &(key, value) in values {
            ensure!(accepted(key, value), "Invalid workspace value for {key}");
        }
        for &(key, value) in values {
            if force || self.seen.get(key).map(String::as_str) != Some(value) {
                self.seen.insert(key.into(), value.into());
                self.pending.insert(key.into(), value.into());
            }
        }
        Ok(())
    }

    pub fn save(&mut self, values: &[(&str, &str)]) -> Result<()> {
        self.stage(values, true)?;
        self.flush()
    }

    pub fn dirty(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn flush(&mut self) -> Result<()> {
        if !self.dirty() {
            return Ok(());
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(current) = self.pending.get("pushRoster") {
            let previous: Option<String> = tx
                .query_row(
                    "SELECT value FROM workspace WHERE key='pushRoster'",
                    [],
                    |r| r.get(0),
                )
                .optional()?;
            for raw in previous.iter().chain([current]) {
                if let Ok(data) = serde_json::from_str::<Value>(raw)
                    && let Some(tag) = data["tag"].as_str().filter(|s| crate::roster::valid_tag(s))
                    && data["roster"].is_array()
                {
                    tx.execute(
                        "INSERT OR REPLACE INTO player_rosters VALUES(?,?)",
                        [tag, raw],
                    )?;
                }
            }
        }
        {
            let mut upsert = tx.prepare_cached(
                "INSERT INTO workspace(key,value) VALUES(?,?)
                ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            )?;
            for (key, value) in &self.pending {
                upsert.execute([key, value])?;
            }
        }
        tx.commit()?;
        self.pending.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn imports_once_and_preserves_a_bad_backup() -> Result<()> {
        let dir = tempdir()?;
        let file = dir.path().join("workspace.json");
        fs::write(
            &file,
            r#"{"name":"old","discordToken":"plain","theme":"amber","other":1}"#,
        )?;
        let mut a = Workspace::open(dir.path())?;
        assert_eq!(a.text("name")?, "old");
        assert_eq!(a.text("discordToken")?, "");
        assert!(
            a.stage(&[("theme", "light"), ("name", &"🙂".repeat(129))], false)
                .is_err()
        );
        assert_eq!(a.text("theme")?, "amber");
        a.save(&[("name", "new")])?;
        assert_eq!(Workspace::open(dir.path())?.text("name")?, "new");
        let bad = tempdir()?;
        fs::write(bad.path().join("workspace.json"), "{bad")?;
        assert_eq!(Workspace::open(bad.path())?.get("name")?, None);
        assert_eq!(
            fs::read_to_string(bad.path().join("workspace.json"))?,
            "{bad"
        );
        Ok(())
    }

    #[test]
    fn keeps_newer_edits_and_retries_atomic_writes() -> Result<()> {
        let dir = tempdir()?;
        let mut a = Workspace::open(dir.path())?;
        a.save(&[("profile", "old"), ("telegramToken", "")])?;
        let mut b = Workspace::open(dir.path())?;
        a.save(&[("profile", "new"), ("telegramToken", "encrypted:test")])?;
        b.stage(&[("profile", "old"), ("theme", "forest")], false)?;
        assert_eq!(b.text("profile")?, "new");
        assert_eq!(b.text("theme")?, "forest");
        b.save(&[("telegramToken", "")])?;
        assert_eq!(a.text("telegramToken")?, "");
        assert_eq!(a.text("profile")?, "new");
        b.db.execute_batch("CREATE TRIGGER broken BEFORE INSERT ON workspace WHEN NEW.key='name' BEGIN SELECT RAISE(FAIL,'busy'); END")?;
        assert!(b.save(&[("name", "file"), ("profile", "draft")]).is_err());
        assert_eq!(a.text("profile")?, "new");
        assert_eq!(b.text("profile")?, "draft");
        b.db.execute_batch("DROP TRIGGER broken")?;
        b.stage(&[("profile", "latest")], false)?;
        b.flush()?;
        assert_eq!(a.text("profile")?, "latest");
        Ok(())
    }

    #[test]
    fn stores_both_rosters_transactionally() -> Result<()> {
        let dir = tempdir()?;
        let mut w = Workspace::open(dir.path())?;
        let first = r#"{"tag":"PPP","roster":[]}"#;
        let second = r#"{"tag":"222","roster":[]}"#;
        w.save(&[("pushRoster", first)])?;
        w.save(&[("pushRoster", second)])?;
        assert_eq!(w.roster("PPP")?.as_deref(), Some(first));
        assert_eq!(w.roster("222")?.as_deref(), Some(second));
        Ok(())
    }
}
