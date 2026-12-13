use super::{CLOCK, cell, optional_int, optional_text, queries};
use crate::settings::{catalog_name, fold_case};
use anyhow::Result;
use rusqlite::{Connection, Row, params};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

fn whole(value: &Value) -> Option<i64> {
    let n = value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse::<f64>().ok())?;
    if n.is_finite() && n.abs() < i64::MAX as f64 {
        Some(n as i64)
    } else {
        None
    }
}

fn scores(row: &Row<'_>) -> Option<(i64, i64)> {
    let (before, after) = if let Ok(after) = row.get::<_, i64>(1) {
        (row.get::<_, i64>(0).ok()?, after)
    } else {
        let text = row.get_ref(2).ok()?.as_str().ok()?;
        let details = serde_json::from_str::<Value>(text).ok()?;
        let before = whole(&details["current_trophies"])?;
        (
            before,
            before.checked_add(whole(&details["trophy_delta"]).unwrap_or(0))?,
        )
    };
    (before >= 0 && after >= 0).then_some((before, after))
}

const SCORES: &str = "trophies_before, trophies_after, details, coalesce(run_accounts.tag, '')";
const ENDED: &str = "strftime('%Y-%m-%dT%H:%M:%fZ', matches.ended)";
const MATCHES: &str = "FROM matches
    LEFT JOIN run_accounts USING(run)
    LEFT JOIN match_trophies ON match_trophies.match_id = matches.id
    LEFT JOIN pyla_match_details ON pyla_match_details.match_id = matches.id
    WHERE matches.id <= ?1 AND matches.brawler <> ''
    AND (trophies_after IS NOT NULL OR json_valid(details))
    AND date(substr(matches.ended, 1, 10), '+0 days') = substr(matches.ended, 1, 10)";

fn latest_accounts(db: &Connection, snapshot: i64) -> Result<Vec<(String, i64)>> {
    let count = queries::accounts(db, snapshot)?.len();
    let sql = format!(
        "SELECT {SCORES}, matches.id {MATCHES}
         AND {ENDED} GLOB '[0-9][0-9][0-9][0-9]-*' ORDER BY matches.id DESC"
    );
    let mut statement = db.prepare_cached(&sql)?;
    let mut rows = statement.query([snapshot])?;
    let mut seen = HashSet::new();
    let mut latest = Vec::new();
    while let Some(row) = rows.next()? {
        let tag = row.get_ref(3)?.as_str()?;
        if !seen.contains(tag) && scores(row).is_some() {
            seen.insert(tag.to_owned());
            latest.push((tag.to_owned(), row.get(4)?));
            if seen.len() == count {
                break;
            }
        }
    }
    Ok(latest)
}

struct Brawler {
    first: i64,
    name: String,
    aliases: Vec<String>,
}

fn roster(db: &Connection, snapshot: i64, account: &str) -> Result<BTreeMap<String, Brawler>> {
    let sql = format!(
        "SELECT {SCORES}, matches.id {MATCHES}
         AND matches.brawler = ?2 AND coalesce(run_accounts.tag, '') = ?3
         AND {ENDED} GLOB '[0-9][0-9][0-9][0-9]-*' ORDER BY matches.id"
    );
    let mut statement = db.prepare_cached(&sql)?;
    let mut roster = BTreeMap::new();
    for raw in queries::brawlers(db)? {
        let mut rows = statement.query(params![snapshot, raw, account])?;
        while let Some(row) = rows.next()? {
            if scores(row).is_none() {
                continue;
            }
            let id = row.get(4)?;
            let name = catalog_name(&raw);
            let brawler = roster.entry(fold_case(name)).or_insert_with(|| Brawler {
                first: id,
                name: name.to_owned(),
                aliases: Vec::new(),
            });
            if id < brawler.first {
                brawler.first = id;
                brawler.name = name.to_owned();
            }
            brawler.aliases.push(raw);
            break;
        }
    }
    Ok(roster)
}

const PAGE: usize = 120;

#[derive(Default)]
struct Totals {
    last: Vec<Option<i64>>,
    count: usize,
    value: i64,
}

impl Totals {
    fn record(&mut self, brawler: usize, score: i64) -> (i64, Value) {
        let previous = self.last[brawler].replace(score);
        if previous.is_none() {
            self.count += 1;
        }
        self.value = self
            .value
            .saturating_add(score - previous.unwrap_or_default());
        (self.value, Value::from(self.count))
    }
}

pub fn query(db: &Connection, data: &Value) -> Result<Value> {
    let name = optional_text(data, "brawler", 80, "brawler name")?;
    let account = optional_text(data, "account", 20, "trophy account")?;
    let through = optional_int(data, "through", 1, "trophy history cursor")?;
    let snapshot =
        optional_int(data, "snapshot", 1, "trophy history snapshot")?.unwrap_or(i64::MAX);
    let latest = latest_accounts(db, snapshot)?;
    let accounts = latest
        .iter()
        .map(|(tag, _)| tag.as_str())
        .collect::<Vec<_>>();
    let account = account
        .or_else(|| accounts.first().copied())
        .unwrap_or_default();
    let roster = if accounts.contains(&account) {
        roster(db, snapshot, account)?
    } else {
        BTreeMap::new()
    };
    let all = name == Some("");
    let selected = if all {
        None
    } else {
        name.and_then(|n| roster.get(&fold_case(catalog_name(n))))
            .or_else(|| roster.values().next())
    };
    let mut points = VecDeque::new();
    if !roster.is_empty() {
        let filter = if all {
            ""
        } else {
            "AND matches.brawler IN (SELECT value FROM json_each(?4))"
        };
        let sql = format!(
            "SELECT {SCORES}, matches.id, {ENDED}, matches.run, matches.brawler, matches.outcome
             {MATCHES}
             AND coalesce(run_accounts.tag, '') = ?2
             AND (?3 IS NULL OR ({CLOCK}, matches.id) <= ((SELECT {CLOCK} FROM matches WHERE id = ?3), ?3))
             {filter}
             ORDER BY {CLOCK}, matches.id"
        );
        let mut stmt = db.prepare_cached(&sql)?;
        let mut rows = match selected {
            Some(brawler) => stmt.query(params![
                snapshot,
                account,
                through,
                serde_json::to_string(&brawler.aliases)?
            ])?,
            None => stmt.query(params![snapshot, account, through])?,
        };
        let mut aliases = HashMap::new();
        if all {
            for (index, brawler) in roster.values().enumerate() {
                for alias in &brawler.aliases {
                    aliases.insert(alias.as_str(), index);
                }
            }
        }
        let mut total = Totals {
            last: vec![None; if all { roster.len() } else { 0 }],
            ..Default::default()
        };
        while let Some(row) = rows.next()? {
            let Ok(ended) = row.get_ref(5)?.as_str() else {
                continue;
            };
            if ended.starts_with('-') {
                continue;
            }
            let Some((before, after)) = scores(row) else {
                continue;
            };
            let (score, count) = if all {
                let name = row.get_ref(7)?.as_str()?;
                let Some(&index) = aliases.get(name) else {
                    continue;
                };
                total.record(index, after)
            } else {
                (after, Value::Null)
            };
            let point = Value::Array(vec![
                ended.into(),
                cell(row, 6)?,
                score.into(),
                count,
                (after - before).into(),
                cell(row, 8)?,
            ]);
            if through.is_some() && points.len() > PAGE {
                points.pop_front();
            }
            points.push_back((row.get::<_, i64>(4)?, point));
        }
    }
    let mut result = json!({
        "accounts": accounts,
        "account": account,
        "brawlers": roster.values().map(|b| &b.name).collect::<Vec<_>>(),
        "selected": if all { Some("") } else { selected.map(|b| b.name.as_str()) },
        "older": points.iter().rev().nth(PAGE).map(|p| p.0),
        "newest": points.back().map(|p| p.0),
        "snapshot": latest.first().map(|p| p.1),
        "chart": null,
    });
    let start = points.len().saturating_sub(PAGE);
    result["points"] = Value::Array(points.iter().skip(start).map(|p| p.1.clone()).collect());
    if through.is_none() {
        result["chart"] = Value::Array(points.into_iter().map(|p| p.1).collect());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::open;

    #[test]
    fn newest_valid_account_filters_its_own_timeline_across_imports() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let db = open(tmp.path())?;
        db.execute_batch(
            "INSERT INTO run_accounts VALUES ('a','AAA'), ('b','BBB');
             INSERT INTO matches(id, ended, brawler, outcome, run) VALUES
               (1,'2026-01-03T22:30:00Z','R T','win','a'),
               (2,'2026-01-05T05:30:00Z','Colt','win','b'),
               (3,'2026-01-04T01:00:00+03:00','R-T','loss','a'),
               (4,'2026-01-04T02:00:00+03:00','BULL','win','a'),
               (5,'2026-02-31T23:59:00Z','Colt','loss','b'),
               (6,'2026-02-10T25:30:00Z','Colt','loss','b'),
               (7,'2026-02-10T23:04:00Z','Colt','loss','b'),
               (8,'2026-02-10T21:24:00Z','Colt','loss','b');
             INSERT INTO match_trophies VALUES
               (1,49,60), (2,25,30), (3,55,49), (4,0,9), (5,30,27), (6,30,26), (7,0,-1);
             INSERT INTO pyla_match_details VALUES ('id',8,'{}');",
        )?;
        let all = query(&db, &json!({"brawler":""}))?;
        assert_eq!(all["snapshot"], 4);
        assert_eq!(all["accounts"], json!(["AAA", "BBB"]));
        assert_eq!(all["account"], "AAA");
        assert_eq!(all["brawlers"], json!(["Bull", "R-T"]));
        assert_eq!(all["chart"][0][2], 49);
        assert_eq!(all["chart"][1][2], 60);
        assert_eq!(all["chart"][2][2], 69);
        let alternate = query(&db, &json!({"snapshot": 2}))?;
        assert_eq!(alternate["selected"], "Colt");
        assert_eq!(alternate["account"], "BBB");
        let filtered = query(&db, &json!({"brawler":"R T","through":3}))?;
        assert_eq!(filtered["selected"], "R-T");
        assert_eq!(filtered["points"].as_array().unwrap().len(), 1);
        assert_eq!(filtered["points"][0][4], -6);
        assert!(filtered["chart"].is_null());
        Ok(())
    }

    #[test]
    fn chronological_totals_preserve_filters_and_paging() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let db = open(tmp.path())?;
        db.execute_batch("INSERT INTO run_accounts VALUES ('a','PPP'),('b','QQQ');")?;
        for i in 1..=125 {
            db.execute(
                "INSERT INTO matches(id,ended,brawler,outcome,run)
                 VALUES(?1,datetime('2026-01-01','+'||?1||' minutes'),?2,'win','a')",
                params![i, if i % 2 == 0 { "Bull" } else { "COLT" }],
            )?;
            db.execute("INSERT INTO match_trophies VALUES(?1,?1,?1+2)", [i])?;
        }
        db.execute_batch("INSERT INTO matches(id,ended,brawler,outcome,run) VALUES(126,'2026-02-01','BULL','win','b');
        INSERT INTO pyla_match_details VALUES ('id',126,'{\"current_trophies\":500,\"trophy_delta\":\"10\"}')")?;
        let all = query(&db, &json!({"brawler":"","account":"PPP"}))?;
        assert_eq!(all["points"].as_array().unwrap().len(), 120);
        assert_eq!(all["chart"].as_array().unwrap().len(), 125);
        assert_eq!(all["chart"][124][2], 253);
        assert_eq!(all["older"], 5);
        let rest = query(
            &db,
            &json!({"brawler":"","account":"PPP","through":5,"snapshot":125}),
        )?;
        assert_eq!(rest["points"].as_array().unwrap().len(), 5);
        assert!(rest["chart"].is_null());
        let latest = query(&db, &json!({}))?;
        assert_eq!(latest["account"], "QQQ");
        assert_eq!(latest["selected"], "Bull");
        assert_eq!(latest["points"][0][2], 510);
        Ok(())
    }
}
