use super::{cells, open, optional_int, string};
use crate::{i18n::Language, settings::fold_case};
use anyhow::{Result, ensure};
use chrono::{SecondsFormat, Utc};
use parking_lot::Mutex;
use rusqlite::{Connection, params, params_from_iter, types::Value as Sql};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, SyncSender},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub(super) fn contains(message: &str, folded: &str) -> bool {
    if !message.is_ascii() {
        return fold_case(message).contains(folded);
    }
    let needle = folded.as_bytes();
    needle.is_empty()
        || message.as_bytes().windows(needle.len()).any(|part| {
            part[0].to_ascii_lowercase() == needle[0] && part.eq_ignore_ascii_case(needle)
        })
}

pub(super) fn rows(
    db: &Connection,
    data: &Value,
    limit: usize,
    include_id: bool,
    language: Language,
) -> Result<Vec<Vec<Value>>> {
    let search = string(data, "search", "")?;
    let level = string(data, "level", "all")?;
    ensure!(
        search.chars().count() <= 200 && matches!(level, "all" | "info" | "error"),
        "Invalid event filter"
    );
    let mut clauses = Vec::new();
    let mut values = Vec::<Sql>::new();
    if let Some(id) = optional_int(data, "before", 1, "event cursor")? {
        clauses.push("id<?");
        values.push(id.into());
    }
    if !search.trim().is_empty() {
        clauses.push("event_contains(message,?,?)");
        values.push(fold_case(search.trim()).into());
        values.push(language.code().to_owned().into());
    }
    if level != "all" {
        clauses.push("level=?");
        values.push(level.to_owned().into());
    }
    let id = if include_id { ",id" } else { "" };
    let where_clause = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };
    values.push((limit as i64).into());
    let sql = format!(
        "SELECT recorded,serial,mode,level,message,run{id} FROM session_events {where_clause} ORDER BY id DESC LIMIT ?"
    );
    Ok(db
        .prepare_cached(&sql)?
        .query_map(params_from_iter(values), |r| {
            let mut row = cells(r, 6 + usize::from(include_id))?;
            if let Some(raw) = row[4].as_str() {
                let text = language.event(raw);
                if text != raw {
                    row[4] = Value::String(text.into_owned());
                }
            }
            Ok(row)
        })?
        .collect::<Result<_, _>>()?)
}

pub fn query(db: &Connection, data: &Value, language: Language) -> Result<Value> {
    if data.get("revision").is_none() {
        return Ok(json!(rows(db, data, 200, false, language)?));
    }
    let latest: i64 = db
        .prepare_cached("SELECT coalesce(max(id),0) FROM session_events")?
        .query_row([], |r| r.get(0))?;
    if data["revision"] == latest {
        return Ok(json!({"revision":latest}));
    }
    if data.get("before").is_none() {
        return Ok(json!({"revision":latest,"rows":rows(db,data,200,false,language)?}));
    }
    let mut items = rows(db, data, 201, true, language)?;
    let older = if items.len() > 200 {
        items.truncate(200);
        items[199][6].clone()
    } else {
        Value::Null
    };
    if data["include_id"] != true {
        for row in &mut items {
            row.pop();
        }
    }
    Ok(json!({"revision":latest,"older":older,"rows":items}))
}

struct Event {
    recorded: String,
    level: &'static str,
    message: String,
}

#[derive(Default, Clone)]
pub struct Diagnostics {
    pub error: Option<String>,
    pub dropped: usize,
}

pub struct EventWriter {
    pub run: String,
    tx: Option<SyncSender<Event>>,
    diagnostics: Arc<Mutex<Diagnostics>>,
    stopping: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl EventWriter {
    pub fn new(folder: PathBuf, serial: String) -> Result<Self> {
        let run = Uuid::new_v4().simple().to_string();
        let diagnostics = Arc::new(Mutex::new(Diagnostics::default()));
        let (tx, rx) = mpsc::sync_channel(256);
        let id = run.clone();
        let stats = diagnostics.clone();
        let stopping = Arc::new(AtomicBool::new(false));
        let stop = stopping.clone();
        let thread = thread::Builder::new()
            .name("log-writer".into())
            .spawn(move || write_loop(rx, folder, &serial, &id, stats, stop))?;
        Ok(Self {
            run,
            tx: Some(tx),
            thread: Some(thread),
            diagnostics,
            stopping,
        })
    }

    pub fn emit(&self, message: &str, level: &'static str) {
        let Some(tx) = &self.tx else { return };
        let event = Event {
            recorded: Utc::now().to_rfc3339_opts(SecondsFormat::Micros, false),
            level,
            message: message.chars().take(4000).collect(),
        };
        if tx.try_send(event).is_err() {
            self.diagnostics.lock().dropped += 1;
        }
    }
    pub fn diagnostics(&self) -> Diagnostics {
        self.diagnostics.lock().clone()
    }
    pub fn close(&mut self) {
        self.stopping.store(true, Ordering::Release);
        self.tx.take();
        if let Some(handle) = self.thread.take() {
            handle.thread().unpark();
            let _ = handle.join();
        }
    }
}

impl Drop for EventWriter {
    fn drop(&mut self) {
        self.close();
    }
}

fn write_loop(
    rx: Receiver<Event>,
    folder: PathBuf,
    serial: &str,
    run: &str,
    stats: Arc<Mutex<Diagnostics>>,
    stopping: Arc<AtomicBool>,
) {
    let mut db = None;
    let mut batch = Vec::with_capacity(128);
    while let Ok(first) = rx.recv() {
        batch.push(first);
        let deadline = Instant::now() + Duration::from_millis(450);
        while batch.len() < 128 {
            let Ok(item) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            else {
                break;
            };
            batch.push(item);
        }
        loop {
            let result = (|| -> Result<()> {
                if db.is_none() {
                    db = Some(open(&folder)?);
                }
                let connection = db.as_mut().unwrap();
                connection.busy_timeout(Duration::from_secs(2))?;
                let tx = connection.transaction()?;
                {
                    let mut stmt = tx.prepare_cached(
                        "INSERT INTO session_events(run, recorded, serial, mode, level, message)
                         VALUES (?, ?, ?, 'play', ?, ?)",
                    )?;
                    for event in &batch {
                        stmt.execute(params![
                            run,
                            event.recorded,
                            serial,
                            event.level,
                            event.message
                        ])?;
                    }
                }
                tx.execute(
                    "DELETE FROM session_events
                     WHERE id <= (SELECT coalesce(max(id), 0) - 10000 FROM session_events)",
                    [],
                )?;
                tx.commit()?;
                Ok(())
            })();
            match result {
                Ok(()) => {
                    stats.lock().error = None;
                    batch.clear();
                    break;
                }
                Err(error) => {
                    db = None;
                    stats.lock().error = Some(error.to_string());
                    if stopping.load(Ordering::Acquire) {
                        stats.lock().dropped += batch.len() + rx.try_iter().count();
                        return;
                    }
                    thread::park_timeout(Duration::from_millis(500));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{history::History, i18n::Locale};

    #[test]
    fn language_changes_preserve_raw_events_search_and_export() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = open(dir.path())?;
        db.execute_batch(
            "INSERT INTO session_events(message,level) VALUES
            ('Reading menu','info'),('Verifying CROW','info'),('Unrecognized {detail}','error')",
        )?;
        let language = Locale::default();
        let history = History::new(dir.path().into(), language.clone());
        let all = json!({"revision":null, "before":null, "include_id":true});
        let initial = history.request("events", &all)?;
        assert_eq!(initial["rows"][2][4], "Reading menu");
        language.set(Language::from_code("fr").unwrap());
        let translated = history.request("events", &all)?;
        assert_eq!(translated["rows"][2][4], "Lecture du menu");
        assert_eq!(translated["rows"][0][4], "Unrecognized {detail}");
        for search in ["CORBAC", "crow"] {
            let result = history.request(
                "events",
                &json!({"search":search,"level":"info","before":3}),
            )?;
            assert_eq!(result.as_array().unwrap().len(), 1);
            assert!(result[0][4].as_str().unwrap().contains("Corbac"));
        }
        let file = dir.path().join("log.json");
        history.request("exportLogs", &json!({"path":file}))?;
        let exported: Value = serde_json::from_slice(&std::fs::read(file)?)?;
        assert!(exported[0].get("original").is_none());
        assert_eq!(exported[2]["original"], "Reading menu");
        assert_eq!(exported[2]["message"], "Lecture du menu");
        language.set(Language::default());
        assert_eq!(history.request("events", &all)?, initial);
        Ok(())
    }

    #[test]
    fn search_keeps_unicode_folding_and_literal_wildcards() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let db = open(folder.path())?;
        db.execute_batch(
            "INSERT INTO session_events(message) VALUES
          ('Collect 25%_reward'),('Collect 25 rewards'),('Straße'),('Début'),(NULL)",
        )?;
        for (search, message) in [
            ("%_REW", "Collect 25%_reward"),
            ("STRASSE", "Straße"),
            ("DÉB", "Début"),
        ] {
            let result = query(
                &db,
                &json!({"search":search,"revision":null}),
                Language::default(),
            )?;
            let items = result["rows"].as_array().unwrap();
            assert_eq!(items.len(), 1);
            assert_eq!(items[0][4], message);
        }
        Ok(())
    }

    #[test]
    fn closing_drains_batches_and_returns_consistent_pages() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut writer = EventWriter::new(dir.path().into(), "local".into())?;
        for i in 0..205 {
            writer.emit(&format!("Entry {i}"), if i == 0 { "error" } else { "info" });
        }
        writer.close();
        assert_eq!(writer.diagnostics().dropped, 0);
        let db = open(dir.path())?;
        let batch = query(
            &db,
            &json!({"revision":null,"before":null,"include_id":true}),
            Language::default(),
        )?;
        assert_eq!(batch["revision"], 205);
        assert_eq!(batch["older"], 6);
        assert_eq!(batch["rows"][0][4], "Entry 204");
        assert_eq!(
            query(&db, &json!({"revision":205}), Language::default())?,
            json!({"revision":205})
        );
        let older = query(
            &db,
            &json!({"revision":null,"before":6,"level":"error","search":"ENTRY"}),
            Language::default(),
        )?;
        assert_eq!(older["rows"][0][4], "Entry 0");
        assert_eq!(older["rows"][0].as_array().unwrap().len(), 6);
        Ok(())
    }
}
