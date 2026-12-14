pub mod events;
mod exchange;
mod hash;
pub mod matches;
mod queries;
mod trophies;

use crate::{
    files,
    i18n::{Language, Locale},
    settings::{catalog_name, fold_case},
};
use anyhow::{Context, Result, bail, ensure};
use parking_lot::Mutex;
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, TransactionBehavior, functions::FunctionFlags,
    params, types::ValueRef,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const CLOCK: &str =
    "CASE WHEN ended GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]*' THEN julianday(ended) END";
pub const WIN: &str = "outcome IN ('win','rank-1','trio-rank-1','trio-rank-2')";
pub const LOSS: &str =
    "(outcome IN ('loss','trio-rank-4') OR (outcome LIKE 'rank-%' AND outcome!='rank-1'))";
pub const DURATION: &str =
    "CASE WHEN typeof(seconds) IN ('integer','real') AND seconds > 0 THEN seconds END";

const PROGRESS: &str = "CREATE TABLE IF NOT EXISTS queue_progress (
    serial TEXT,
    tag TEXT,
    package TEXT,
    queue_hash TEXT NOT NULL,
    position INTEGER NOT NULL,
    matches INTEGER NOT NULL,
    wins INTEGER NOT NULL,
    PRIMARY KEY(serial, tag, package, queue_hash)
)";

pub fn is_win(outcome: &str) -> bool {
    matches!(outcome, "win" | "rank-1" | "trio-rank-1" | "trio-rank-2")
}

fn migrate(db: &mut Connection) -> Result<()> {
    let version =
        |db: &Connection| db.query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0));
    if version(db)? >= 10 {
        return Ok(());
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let v = version(&tx)?;
    if v >= 10 {
        return Ok(());
    }
    tx.execute_batch(include_str!("schema.sql"))?;
    for (column, definition) in [
        ("mode", "TEXT NOT NULL DEFAULT 'legacy'"),
        ("run", "TEXT"),
        ("game_mode", "TEXT"),
    ] {
        if !tx
            .prepare("SELECT 1 FROM pragma_table_info('matches') WHERE name=?")?
            .exists([column])?
        {
            tx.execute(
                &format!("ALTER TABLE matches ADD COLUMN {column} {definition}"),
                [],
            )?;
        }
    }
    tx.execute_batch(&format!(
        "CREATE INDEX IF NOT EXISTS matches_brawler ON matches(brawler);
         CREATE INDEX IF NOT EXISTS matches_run ON matches(run);
         CREATE INDEX IF NOT EXISTS matches_time ON matches({CLOCK} DESC, id DESC);
         CREATE INDEX IF NOT EXISTS matches_game_mode ON matches(game_mode, id)
             WHERE game_mode IS NOT NULL;
         {PROGRESS};"
    ))?;
    if v < 7 && !tx.prepare(
        "SELECT 1 FROM pragma_table_info('queue_progress') WHERE name = 'queue_hash' AND pk > 0",
    )?.exists([])? {
        tx.execute_batch(&format!(
            "ALTER TABLE queue_progress RENAME TO previous_queue_progress;
             {PROGRESS};
             INSERT INTO queue_progress SELECT * FROM previous_queue_progress;
             DROP TABLE previous_queue_progress;"
        ))?;
    }
    if v < 8 {
        tx.execute(
            "UPDATE matches SET game_mode='trio_showdown' WHERE game_mode IS NULL
            AND outcome IN ('trio-rank-1','trio-rank-2','trio-rank-3','trio-rank-4')",
            [],
        )?;
    }
    tx.pragma_update(None, "user_version", 10)?;
    tx.commit()?;
    Ok(())
}

pub fn open(folder: &Path) -> Result<Connection> {
    files::folder(folder)?;
    let mut db = Connection::open(folder.join("matches.sqlite3"))?;
    db.busy_timeout(Duration::from_secs(5))?;
    migrate(&mut db)?;
    let flags = FunctionFlags::SQLITE_UTF8
        | FunctionFlags::SQLITE_DETERMINISTIC
        | FunctionFlags::SQLITE_INNOCUOUS;
    db.create_scalar_function("brawler_group", 1, flags, |ctx| {
        let name = ctx.get_raw(0).as_str().unwrap_or_default();
        Ok(fold_case(catalog_name(name)))
    })?;
    db.create_scalar_function("event_contains", 3, flags, |ctx| {
        let message = ctx.get_raw(0).as_str().unwrap_or_default();
        let needle = ctx.get_raw(1).as_str().unwrap_or_default();
        if events::contains(message, needle) {
            return Ok(true);
        }
        let code = ctx.get_raw(2).as_str().unwrap_or_default();
        let translated = Language::from_code(code).unwrap_or_default().event(message);
        Ok(translated != message && events::contains(&translated, needle))
    })?;
    Ok(db)
}

fn legacy(db: &mut Connection, folder: &Path, source: &Path) -> Result<()> {
    if !source.is_file() {
        return Ok(());
    }
    let source = dunce::canonicalize(source)?;
    if source == dunce::canonicalize(folder.join("matches.sqlite3"))? {
        return Ok(());
    }
    let old = Connection::open_with_flags(&source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let path = source.to_string_lossy();
    if db
        .prepare_cached("SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'imports'")?
        .exists([])?
        && let Some(last) = db
            .prepare_cached("SELECT last_id FROM imports WHERE source=?")?
            .query_row([path.as_ref()], |row| row.get::<_, i64>(0))
            .optional()?
        && !old
            .prepare("SELECT 1 FROM matches WHERE id > ? LIMIT 1")?
            .exists([last])?
    {
        return Ok(());
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS imports(source TEXT PRIMARY KEY,last_id INTEGER)",
    )?;
    let mut last: i64 = tx
        .query_row(
            "SELECT last_id FROM imports WHERE source=?",
            [path.as_ref()],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_default();
    {
        let mut select = old.prepare(
            "SELECT id,ended,brawler,outcome,seconds FROM matches WHERE id>? ORDER BY id",
        )?;
        let mut rows = select.query([last])?;
        let mut insert = tx
            .prepare_cached("INSERT INTO matches(ended,brawler,outcome,seconds) VALUES(?,?,?,?)")?;
        while let Some(row) = rows.next()? {
            last = row.get(0)?;
            insert.execute(params![
                row.get_ref(1)?,
                row.get_ref(2)?,
                row.get_ref(3)?,
                row.get_ref(4)?
            ])?;
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO imports VALUES(?,?)",
        params![path.as_ref(), last],
    )?;
    tx.commit()?;
    Ok(())
}

pub fn import_legacy(db: &mut Connection, folder: &Path) -> Result<()> {
    if std::env::var_os("ALYP_DATA").is_none() {
        legacy(db, folder, Path::new(".alyp/matches.sqlite3"))?;
    }
    Ok(())
}

struct Reader {
    db: Connection,
    summary: Option<queries::Summary>,
}

pub struct History {
    folder: PathBuf,
    language: Locale,
    reader: Mutex<Option<Reader>>,
}

impl History {
    pub fn new(folder: PathBuf, language: Locale) -> Self {
        Self {
            folder,
            language,
            reader: Mutex::new(None),
        }
    }

    pub fn request(&self, cmd: &str, data: &Value) -> Result<Value> {
        let mut reader = self.reader.lock();
        if reader.is_none() {
            *reader = Some(Reader {
                db: open(&self.folder)?,
                summary: None,
            });
        }
        let Reader { db, summary } = reader.as_mut().unwrap();
        import_legacy(db, &self.folder)?;
        if cmd == "importPylaHistory" {
            return exchange::import(
                db,
                Path::new(data["path"].as_str().context("Missing file path")?),
            );
        }
        if matches!(cmd, "exportHistory" | "exportLogs") {
            return exchange::export(
                db,
                cmd,
                data["path"].as_str().map(Path::new),
                self.language.get(),
            );
        }
        let tx = db.transaction()?;
        let reply = match cmd {
            "historyPage" => queries::page(&tx, data, summary),
            "events" => events::query(&tx, data, self.language.get()),
            "trophyHistory" => trophies::query(&tx, data),
            _ => bail!("Unknown command"),
        }?;
        tx.commit()?;
        Ok(reply)
    }
}

fn string<'a>(data: &'a Value, key: &str, default: &'a str) -> Result<&'a str> {
    data.get(key)
        .map(|v| v.as_str().with_context(|| format!("Invalid {key}")))
        .unwrap_or(Ok(default))
}

fn optional_text<'a>(
    data: &'a Value,
    key: &str,
    limit: usize,
    label: &str,
) -> Result<Option<&'a str>> {
    if data[key].is_null() {
        return Ok(None);
    }
    let s = data[key]
        .as_str()
        .with_context(|| format!("Invalid {label}"))?;
    ensure!(s.chars().count() <= limit, "Invalid {label}");
    Ok(Some(s))
}

fn optional_int(data: &Value, key: &str, min: i64, label: &str) -> Result<Option<i64>> {
    if data[key].is_null() {
        return Ok(None);
    }
    Ok(Some(
        data[key]
            .as_i64()
            .filter(|v| *v >= min)
            .with_context(|| format!("Invalid {label}"))?,
    ))
}

fn cell(row: &rusqlite::Row<'_>, column: usize) -> rusqlite::Result<Value> {
    Ok(match row.get_ref(column)? {
        ValueRef::Null | ValueRef::Blob(_) => Value::Null,
        ValueRef::Integer(value) => value.into(),
        ValueRef::Real(value) => json!(value),
        ValueRef::Text(value) => String::from_utf8_lossy(value).into_owned().into(),
    })
}

fn cells(row: &rusqlite::Row<'_>, length: usize) -> rusqlite::Result<Vec<Value>> {
    (0..length).map(|i| cell(row, i)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upgrades_older_schemas_and_imports_only_new_matches() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("matches.sqlite3");
        let sql = "CREATE TABLE matches(
            id INTEGER PRIMARY KEY, ended TEXT, brawler TEXT, outcome TEXT, seconds REAL
        );
        INSERT INTO matches VALUES(1,'2026-01-03','Bull','trio-rank-1',42)";
        Connection::open(&file)?.execute_batch(sql)?;
        let mut db = open(dir.path())?;
        let mode: String = db.query_row("SELECT game_mode FROM matches", [], |r| r.get(0))?;
        assert_eq!(mode, "trio_showdown");
        let legacy_path = dir.path().join("legacy.db");
        Connection::open(&legacy_path)?.execute_batch(sql)?;
        for _ in 0..2 {
            legacy(&mut db, dir.path(), &legacy_path)?;
        }
        assert_eq!(
            db.query_row("SELECT count(*) FROM matches", [], |r| r.get::<_, i64>(0))?,
            2
        );
        let writer = open(dir.path())?;
        writer.execute_batch("BEGIN IMMEDIATE")?;
        db.busy_timeout(Duration::ZERO)?;
        legacy(&mut db, dir.path(), &legacy_path)?;
        writer.execute_batch("ROLLBACK")?;
        Connection::open(&legacy_path)?.execute(
            "INSERT INTO matches VALUES(2,'2026-01-04','Colt','win',NULL)",
            [],
        )?;
        legacy(&mut db, dir.path(), &legacy_path)?;
        assert_eq!(
            db.query_row("SELECT count(*) FROM matches", [], |r| r.get::<_, i64>(0))?,
            3
        );
        Ok(())
    }

    #[test]
    fn history_totals_follow_external_updates_and_filtered_pages() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let folder = tmp.path().to_path_buf();
        let db = open(&folder)?;
        db.execute_batch(
            "INSERT INTO matches(id, brawler, outcome, run, ended, seconds) VALUES
                (1, 'R-T', 'win', 'a', '2026-03-01', 12.25),
                (2, 'R T', 'loss', 'a', '2026-03-02', 3.75),
                (3, 'Bull', 'draw', 'b', '2026-03-03', null),
                (4, null, null, '', '2026-03-04', 1),
                (5, '', 'win', null, '2026-03-05', 2);
            INSERT INTO run_accounts VALUES ('a','QQQ'),('b','PPP');",
        )?;
        let history = History::new(folder, Locale::default());
        let page = |data: Value| history.request("historyPage", &data);
        assert_eq!(page(json!({}))?["total"], 5);
        let groups = page(json!({"view":"brawlers", "limit":1}))?;
        assert_eq!(groups["row_total"], 3);
        assert_eq!(
            groups["groups"][0],
            json!({
                "name":"", "matches":2, "wins":1, "losses":0, "draws":0,
                "seconds":3.0, "ended":"2026-03-05T00:00:00.000Z",
            })
        );
        let names = page(json!({"view":"brawlers","sort":"name","page":1,"limit":1}))?;
        assert_eq!(names["groups"][0]["name"], "R-T");
        assert_eq!(names["groups"][0]["matches"], 2);
        assert_eq!(names["groups"][0]["seconds"], 16.0);
        let localized = page(json!({
            "view":"brawlers", "sort":"name", "limit":1, "name_order":["R-T","Bull"]
        }))?;
        assert_eq!(localized["groups"][0]["name"], "R-T");
        let aliases = page(json!({"name":"Булл", "name_matches":["Bull"]}))?;
        assert_eq!(aliases["total"], 1);
        let aliases = page(json!({"name":"Р-Т", "name_matches":["R-T"]}))?;
        assert_eq!(aliases["total"], 2);
        assert!(page(json!({"name":"a", "name_matches":["unknown-name"]})).is_err());
        assert_eq!(page(json!({"view":"sessions"}))?["row_total"], 3);
        let filter = json!({"view":"brawlers","account":"QQQ","snapshot":5});
        assert_eq!(page(filter.clone())?["total"], 2);
        db.execute_batch(
            "UPDATE run_accounts SET tag='QQQ' WHERE run='b';
             UPDATE matches SET outcome='win',game_mode='trio_showdown' WHERE id=2;
             INSERT INTO matches(id,brawler,outcome,run) VALUES(6,'Rey','win','a');",
        )?;
        let updated = page(filter)?;
        assert_eq!(updated["total"], 3);
        assert_eq!(updated["wins"], 2);
        assert_eq!(updated["row_total"], 2);
        assert_eq!(updated["game_modes"], json!(["trio_showdown"]));
        assert_eq!(updated["accounts"], json!(["QQQ", ""]));
        assert_eq!(page(json!({"account":"QQQ"}))?["total"], 4);
        assert_eq!(page(json!({"account":"PPP"}))?["total"], 0);
        assert_eq!(page(json!({"name":"r t"}))?["total"], 2);
        Ok(())
    }
}
