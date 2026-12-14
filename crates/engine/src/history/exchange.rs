use super::{CLOCK, cells, events, hash::digest};
use crate::{files, settings::brawler_key};
use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, FixedOffset, Local, NaiveDate, NaiveDateTime, TimeZone, Timelike, Utc};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{io::Write, path::Path};

const FIELDS: [&str; 9] = [
    "current_trophies",
    "trophy_delta",
    "new_winstreak",
    "playstyle_hash",
    "playstyle_name",
    "playstyle_gamemodes",
    "playstyle_brawlers",
    "pyla_version",
    "power_level",
];

fn date_text(date: NaiveDateTime) -> String {
    let mut result = date.format("%Y-%m-%dT%H:%M:%S").to_string();
    let micros = date.nanosecond() / 1000;
    if micros > 0 {
        result.push_str(&format!(".{micros:06}"));
    }
    result
}

fn timestamps(text: &str) -> Option<(String, String, bool)> {
    if let Ok(date) = DateTime::<FixedOffset>::parse_from_rfc3339(text) {
        let original = date_text(date.naive_local()) + &date.format("%:z").to_string();
        let utc = date_text(date.naive_utc()) + "+00:00";
        return Some((original, utc, true));
    }
    let raw = text.replacen(' ', "T", 1);
    let date = NaiveDateTime::parse_from_str(&raw, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(&raw, "%Y-%m-%dT%H:%M"))
        .ok()
        .or_else(|| {
            NaiveDate::parse_from_str(&raw, "%Y-%m-%d")
                .ok()?
                .and_hms_opt(0, 0, 0)
        })?;
    let utc = Local
        .from_local_datetime(&date)
        .earliest()?
        .with_timezone(&Utc);
    Some((
        date_text(date),
        date_text(utc.naive_utc()) + "+00:00",
        false,
    ))
}

fn fingerprint(
    db: &Connection,
    time: &(String, String, bool),
    name: &str,
    outcome: &str,
) -> Result<String> {
    let key = brawler_key(name);
    let id = |stamp: &str| digest(json!([stamp, key, outcome]));
    let original = id(&time.0);
    if db
        .prepare_cached("SELECT 1 FROM pyla_imports WHERE fingerprint=?")?
        .exists([&original])?
    {
        return Ok(original);
    }
    let mut stmt = db.prepare_cached(&format!(
        "SELECT fingerprint,brawler FROM matches JOIN pyla_match_details ON match_id=matches.id
        WHERE {CLOCK}=julianday(?1) AND ended=?1 AND outcome=?2"
    ))?;
    let mut cursor = stmt.query([time.1.as_str(), outcome])?;
    while let Some(row) = cursor.next()? {
        if brawler_key(row.get_ref(1)?.as_str()?) == key {
            return Ok(row.get(0)?);
        }
    }
    Ok(if time.2 { id(&time.1) } else { original })
}

fn find_existing(
    db: &Connection,
    key: &str,
    ended: &str,
    name: &str,
    outcome: &str,
) -> Result<Option<(i64, Option<String>)>> {
    if let Some(record) = db
        .prepare_cached("SELECT match_id,details FROM pyla_match_details WHERE fingerprint=?")?
        .query_row([key], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?
    {
        return Ok(Some(record));
    }
    let mut stmt = db.prepare_cached(
        "SELECT id FROM matches WHERE ended=? AND brawler=? AND outcome=?
        AND mode='legacy' AND run IS NULL AND NOT EXISTS
        (SELECT 1 FROM pyla_match_details WHERE match_id=matches.id) LIMIT 2",
    )?;
    let matches = stmt
        .query_map([ended, name, outcome], |r| r.get(0))?
        .collect::<Result<Vec<i64>, _>>()?;
    Ok(if matches.len() == 1 {
        Some((matches[0], None))
    } else {
        None
    })
}

pub(super) fn import(db: &mut Connection, path: &Path) -> Result<Value> {
    let mut reader = csv::ReaderBuilder::new().flexible(true).from_path(path)?;
    let fields = reader.headers()?.clone();
    let index = |field: &str| fields.iter().position(|v| v == field);
    ensure!(
        ["date_time", "brawler_name", "result"]
            .into_iter()
            .all(|field| index(field).is_some()),
        "Choose a Pyla match_history.csv file."
    );
    let mut imported = 0;
    let mut updated = 0;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for item in reader.records() {
        let row = item.context("This file is not a valid Pyla match history.")?;
        if row.iter().all(str::is_empty) {
            continue;
        }
        let get = |key: &str| {
            index(key)
                .and_then(|i| row.get(i))
                .unwrap_or_default()
                .trim()
        };
        let line = row.position().map_or(0, |p| p.line());
        let invalid = || anyhow::anyhow!("Invalid Pyla match on line {line}.");
        let time = timestamps(get("date_time")).ok_or_else(invalid)?;
        let name = get("brawler_name");
        if name.is_empty() || name.chars().count() > 80 {
            return Err(invalid());
        }
        let outcome = match get("result").to_lowercase().as_str() {
            "victory" => "win",
            "defeat" => "loss",
            "draw" => "draw",
            _ => return Err(invalid()),
        };
        let key = fingerprint(&tx, &time, name, outcome)?;
        let mut details = json!({});
        for field in FIELDS {
            let value = get(field);
            if value.is_empty() {
                continue;
            }
            details[field] = if matches!(
                field,
                "current_trophies" | "trophy_delta" | "new_winstreak" | "power_level"
            ) && value.len() <= 12
                && let Ok(n) = value.parse::<i64>()
            {
                n.into()
            } else {
                value.into()
            };
        }
        let has_details = details.as_object().is_some_and(|d| !d.is_empty());
        if tx
            .prepare_cached("INSERT OR IGNORE INTO pyla_imports VALUES(?)")?
            .execute([&key])?
            != 0
        {
            tx.prepare_cached("INSERT INTO matches(ended,brawler,outcome) VALUES(?,?,?)")?
                .execute([time.1.as_str(), name, outcome])?;
            let id = tx.last_insert_rowid();
            tx.prepare_cached(
                "INSERT INTO pyla_match_details(fingerprint,match_id,details) VALUES(?,?,?)",
            )?
            .execute(params![key, id, has_details.then(|| details.to_string())])?;
            imported += 1;
        } else if has_details
            && let Some((id, saved)) = find_existing(&tx, &key, &time.1, name, outcome)?
        {
            let mut merged = serde_json::from_str::<Value>(saved.as_deref().unwrap_or("{}"))?;
            let before = merged.clone();
            for (field, value) in details.as_object().unwrap() {
                merged[field] = value.clone();
            }
            if merged != before {
                tx.prepare_cached(
                    "INSERT INTO pyla_match_details(fingerprint,match_id,details) VALUES(?,?,?)
                    ON CONFLICT(fingerprint) DO UPDATE SET details=excluded.details",
                )?
                .execute(params![key, id, merged.to_string()])?;
                updated += 1;
            }
        }
    }
    tx.commit()?;
    Ok(json!({"imported":imported,"updated":updated}))
}

fn csv_cell(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s)
            if s.starts_with(['\t', '\r', '\n'])
                || s.trim_start()
                    .starts_with(['=', '+', '-', '@', '＝', '＋', '－', '＠']) =>
        {
            format!("'{s}")
        }
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn write_history(db: &Connection, out: &mut dyn Write) -> Result<()> {
    let last: i64 = db.query_row("SELECT coalesce(max(id),0) FROM matches", [], |row| {
        row.get(0)
    })?;
    let pyla = db
        .prepare(
            "SELECT 1 FROM pyla_match_details WHERE details IS NOT NULL AND match_id<=? LIMIT 1",
        )?
        .exists([last])?;
    let trophies = db
        .prepare("SELECT 1 FROM match_trophies WHERE match_id<=? LIMIT 1")?
        .exists([last])?;
    let mut header = [
        "ended",
        "brawler",
        "outcome",
        "seconds",
        "mode",
        "game_mode",
    ]
    .map(String::from)
    .to_vec();
    let mut fields = "id,ended,brawler,outcome,seconds,mode,game_mode".to_owned();
    let mut source = "matches".to_owned();
    if trophies {
        header.extend(["trophies_before", "trophies_after", "trophy_change"].map(String::from));
        fields.push_str(",trophies_before,trophies_after,trophies_after-trophies_before");
        source.push_str(" LEFT JOIN match_trophies ON match_trophies.match_id=matches.id");
    }
    if pyla {
        header.extend(FIELDS.map(|key| {
            if key.starts_with("pyla_") {
                key.to_owned()
            } else {
                format!("pyla_{key}")
            }
        }));
        fields.push_str(",details");
        source.push_str(" LEFT JOIN pyla_match_details ON pyla_match_details.match_id=matches.id");
    }
    let mut writer = csv::WriterBuilder::new()
        .terminator(csv::Terminator::CRLF)
        .from_writer(out);
    writer.write_record(header)?;
    let mut query = db.prepare(&format!(
        "SELECT {fields} FROM {source} WHERE id>? AND id<=? ORDER BY id LIMIT 512"
    ))?;
    let mut index = i64::MIN;
    while index < last {
        let col = query.column_count();
        let batch = query
            .query_map([index, last], |row| cells(row, col))?
            .collect::<Result<Vec<_>, _>>()?;
        if batch.is_empty() {
            break;
        }
        for mut row in batch {
            index = row[0].as_i64().context("Invalid match id")?;
            if pyla {
                let raw = row.pop().unwrap();
                let details: Value = serde_json::from_str(raw.as_str().unwrap_or("{}"))?;
                row.extend(FIELDS.map(|k| details[k].clone()));
            }
            writer.write_record(row[1..].iter().map(csv_cell))?;
        }
    }
    writer.flush()?;
    Ok(())
}

fn write_logs(db: &Connection, out: &mut dyn Write, language: crate::i18n::Language) -> Result<()> {
    db.execute_batch(
        "CREATE TEMP TABLE log_export AS
         SELECT recorded, serial, mode, level, message, run
         FROM session_events ORDER BY id DESC LIMIT 10000",
    )?;
    let result = write_log_rows(db, out, language);
    db.execute_batch("DROP TABLE temp.log_export")?;
    result
}

fn write_log_rows(
    db: &Connection,
    out: &mut dyn Write,
    language: crate::i18n::Language,
) -> Result<()> {
    let mut statement = db.prepare("SELECT * FROM temp.log_export ORDER BY rowid")?;
    out.write_all(b"[\n")?;
    for (i, values) in statement.query_map([], |row| cells(row, 6))?.enumerate() {
        let values = values?;
        if i > 0 {
            out.write_all(b",\n")?;
        }
        let mut value = json!({
            "time": values[0],
            "device": values[1],
            "mode": values[2],
            "level": values[3],
            "message": values[4],
            "run": values[5],
        });
        if let Some(raw) = values[4].as_str() {
            let text = language.event(raw);
            if text != raw {
                value["original"] = value["message"].take();
                value["message"] = text.into_owned().into();
            }
        }
        serde_json::to_writer(&mut *out, &value)?;
    }
    out.write_all(b"\n]\n")?;
    Ok(())
}

pub(super) fn export(
    db: &Connection,
    cmd: &str,
    path: Option<&Path>,
    language: crate::i18n::Language,
) -> Result<Value> {
    if let Some(path) = path {
        files::atomic_write(path, |out| match cmd {
            "exportHistory" => write_history(db, out),
            "exportLogs" => write_logs(db, out, language),
            _ => bail!("Unknown export"),
        })?;
        return Ok(true.into());
    }
    if cmd == "exportLogs" {
        return Ok(json!(events::rows(db, &json!({}), 10000, false, language)?));
    }
    let mut data = Vec::new();
    write_history(db, &mut data)?;
    Ok(String::from_utf8(data)?.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::open;

    #[test]
    fn imports_once_updates_offsets_and_rolls_back_invalid_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = open(dir.path())?;
        let file = dir.path().join("matches.csv");
        let primary = "date_time,brawler_name,result\n2026-04-02T13:30:00+02:00,Bull,victory\n";
        files::save(&file, primary.as_bytes())?;
        assert_eq!(import(&mut db, &file)?, json!({"imported":1,"updated":0}));
        files::save(
            &file,
            b"date_time,brawler_name,result,trophy_delta,playstyle_name\n\
              2026-04-02T11:30:00Z,BULL,victory,8,=Support\n",
        )?;
        assert_eq!(import(&mut db, &file)?, json!({"imported":0,"updated":1}));
        assert_eq!(import(&mut db, &file)?, json!({"imported":0,"updated":0}));
        files::save(
            &file,
            format!("{primary}2026-04-02T11:35:00Z,Nita,defeat\nbad,Shelly,draw\n").as_bytes(),
        )?;
        assert!(
            import(&mut db, &file)
                .unwrap_err()
                .to_string()
                .contains("line 4")
        );
        let csv = export(&db, "exportHistory", None, crate::i18n::Language::default())?;
        assert_eq!(csv.as_str().unwrap().lines().count(), 2);
        assert!(csv.as_str().unwrap().contains("'=Support"));
        Ok(())
    }
}
