use super::{CLOCK, DURATION, LOSS, WIN, cells, optional_int, optional_text, string};
use crate::settings::{CATALOG, GAME_MODES, brawler_key, catalog_name, fold_case};
use anyhow::{Context, Result, ensure};
use chrono::NaiveDate;
use rusqlite::{Connection, params_from_iter, types::Value as Sql};
use serde_json::{Value, json};

fn catalog_names(data: &Value, key: &str) -> Result<Vec<String>> {
    let Some(list) = data.get(key) else {
        return Ok(Vec::new());
    };
    let items = list.as_array().context("Expected brawler names")?;
    ensure!(items.len() <= CATALOG.len(), "Too many brawler names");
    items
        .iter()
        .map(|item| {
            let name = item.as_str().context("Invalid brawler name")?;
            ensure!(
                name.len() <= 160 && CATALOG.contains_key(&brawler_key(name)),
                "Unknown brawler"
            );
            Ok(fold_case(catalog_name(name)))
        })
        .collect()
}

fn filters(db: &Connection, data: &Value, snapshot: i64) -> Result<(String, Vec<Sql>)> {
    let mode = string(data, "mode", "all")?;
    let game = string(data, "game_mode", "all")?;
    let name = string(data, "name", "")?.trim();
    let account = optional_text(data, "account", 20, "history account")?;
    ensure!(
        matches!(mode, "all" | "play" | "observe" | "legacy"),
        "Unknown history mode"
    );
    ensure!(
        matches!(game, "all" | "unrecorded") || GAME_MODES.contains(&game),
        "Unknown game mode filter"
    );
    ensure!(name.chars().count() <= 80, "Invalid brawler filter");
    let mut clauses = vec!["id<=?".to_owned()];
    let mut values = vec![Sql::from(snapshot)];
    match account {
        Some("") => clauses.push(
            "NOT EXISTS(SELECT 1 FROM run_accounts WHERE run=matches.run AND tag<>'')".into(),
        ),
        Some(tag) => {
            clauses.push("run IN (SELECT run FROM run_accounts WHERE tag=?)".into());
            values.push(tag.to_owned().into());
        }
        None => {}
    }
    if mode != "all" {
        clauses.push("mode=?".into());
        values.push(mode.to_owned().into());
    }
    match game {
        "all" => {}
        "unrecorded" => clauses.push("game_mode IS NULL".into()),
        game => {
            clauses.push("game_mode=?".into());
            values.push(game.to_owned().into());
        }
    }
    if !name.is_empty() {
        let needle = fold_case(catalog_name(name));
        let aliases = catalog_names(data, "name_matches")?;
        let mut matching = Vec::new();
        for stored in brawlers(db)? {
            let canonical = fold_case(catalog_name(&stored));
            if canonical.contains(&needle) || aliases.contains(&canonical) {
                matching.push(stored);
            }
        }
        clauses.push("brawler IN (SELECT value FROM json_each(?))".into());
        values.push(serde_json::to_string(&matching)?.into());
    }
    let start = string(data, "start", "")?;
    let end = string(data, "end", "")?;
    for (date, filter) in [(start, ">= julianday(?)"), (end, "< julianday(?) + 1")] {
        if date.is_empty() {
            continue;
        }
        ensure!(
            date.len() == 10
                && NaiveDate::parse_from_str(date, "%Y-%m-%d").is_ok()
                && !date.starts_with("0000"),
            "History dates must use YYYY-MM-DD"
        );
        clauses.push(format!("{CLOCK} {filter}"));
        values.push(date.to_owned().into());
    }
    ensure!(
        end.is_empty() || start <= end,
        "The start date must precede the end date"
    );
    Ok((clauses.join(" AND "), values))
}

pub(super) fn brawlers(db: &Connection) -> Result<Vec<String>> {
    let mut stmt = db.prepare_cached(
        "WITH RECURSIVE names(name) AS (
                 SELECT min(brawler) FROM matches
                 UNION ALL
                 SELECT (SELECT min(brawler) FROM matches WHERE brawler > names.name)
                 FROM names WHERE name IS NOT NULL
             )
             SELECT name FROM names WHERE name IS NOT NULL",
    )?;
    Ok(stmt
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?)
}

pub(super) fn accounts(db: &Connection, snapshot: i64) -> Result<Vec<String>> {
    let mut stmt = db.prepare_cached(
        "WITH RECURSIVE runs(run) AS (
             SELECT min(run) FROM matches
             UNION ALL
             SELECT (SELECT min(run) FROM matches WHERE run > runs.run)
             FROM runs WHERE run IS NOT NULL
         )
         SELECT coalesce(tag, '') AS account
         FROM runs LEFT JOIN run_accounts USING(run)
         WHERE runs.run IS NOT NULL AND EXISTS (
             SELECT 1 FROM matches WHERE run = runs.run AND id <= ?1
         )
         UNION SELECT '' WHERE EXISTS (SELECT 1 FROM matches WHERE run IS NULL AND id <= ?1)
         ORDER BY account",
    )?;
    let mut tags = stmt
        .query_map([snapshot], |row| row.get(0))?
        .collect::<Result<Vec<String>, _>>()?;
    if tags.first().is_some_and(String::is_empty) {
        tags.rotate_left(1);
    }
    Ok(tags)
}

pub(super) struct Summary {
    revision: (i64, u64),
    filter: String,
    values: Vec<Sql>,
    tags: Vec<String>,
    game_modes: Vec<&'static str>,
    totals: Vec<Value>,
    brawlers: Option<i64>,
    sessions: Option<i64>,
}

impl Summary {
    fn load(
        db: &Connection,
        snapshot: i64,
        revision: (i64, u64),
        filter: &str,
        values: &[Sql],
    ) -> Result<Self> {
        let tags = accounts(db, snapshot)?;
        let mut game_modes = Vec::new();
        let mut modes =
            db.prepare_cached("SELECT 1 FROM matches WHERE game_mode=? AND id<=? LIMIT 1")?;
        for mode in GAME_MODES {
            if modes.exists(rusqlite::params![mode, snapshot])? {
                game_modes.push(mode);
            }
        }

        let stats = format!(
            "SELECT count(*),coalesce(sum({WIN}),0),coalesce(sum({LOSS}),0),
            coalesce(sum({DURATION}),0) FROM matches WHERE {filter}"
        );
        let totals = db
            .prepare_cached(&stats)?
            .query_row(params_from_iter(values), |r| cells(r, 4))?;
        Ok(Self {
            revision,
            filter: filter.to_owned(),
            values: values.to_vec(),
            tags,
            game_modes,
            totals,
            brawlers: None,
            sessions: None,
        })
    }

    fn count(&mut self, db: &Connection, view: &str) -> Result<i64> {
        let (cache, column, group) = match view {
            "brawlers" => (&mut self.brawlers, "brawler", "brawler_group(brawler)"),
            "sessions" => (&mut self.sessions, "run", "coalesce(run,'')"),
            _ => return Ok(self.totals[0].as_i64().unwrap_or_default()),
        };
        if let Some(count) = *cache {
            return Ok(count);
        }
        let sql = format!(
            "SELECT count(DISTINCT {group}) FROM
                (SELECT DISTINCT {column} FROM matches WHERE {})",
            self.filter
        );
        let count = db
            .prepare_cached(&sql)?
            .query_row(params_from_iter(&self.values), |r| r.get(0))?;
        *cache = Some(count);
        Ok(count)
    }
}

pub(super) fn page(db: &Connection, data: &Value, cache: &mut Option<Summary>) -> Result<Value> {
    let view = string(data, "view", "matches")?;
    let sort = string(data, "sort", "matches")?;
    let requested = data
        .get("page")
        .map_or(Some(0), Value::as_i64)
        .filter(|n| *n >= 0)
        .context("Invalid history page")?;
    let limit = data
        .get("limit")
        .map_or(Some(50), Value::as_i64)
        .filter(|n| (1..=200).contains(n))
        .context("Invalid history page")?;
    let snapshot = match optional_int(data, "snapshot", 0, "history snapshot")? {
        Some(n) => n,
        None => db.query_row("SELECT coalesce(max(id),0) FROM matches", [], |row| {
            row.get(0)
        })?,
    };
    ensure!(
        matches!(view, "matches" | "brawlers" | "sessions")
            && matches!(sort, "matches" | "recent" | "winrate" | "name"),
        "Unknown history view or sort"
    );
    let (filter, mut values) = filters(db, data, snapshot)?;
    let revision = (
        db.prepare_cached("PRAGMA data_version")?
            .query_row([], |r| r.get(0))?,
        db.total_changes(),
    );
    if cache
        .as_ref()
        .is_none_or(|s| s.revision != revision || s.filter != filter || s.values != values)
    {
        *cache = Some(Summary::load(db, snapshot, revision, &filter, &values)?);
    }
    let summary = cache.as_mut().unwrap();
    let row_total = summary.count(db, view)?;
    let totals = &summary.totals;
    let page = requested.min((row_total - 1).max(0) / limit);
    let mut rows = Vec::new();
    let mut groups = Vec::new();
    let mut details = json!({});
    let mut trophies = json!({});
    let sql = match view {
        "brawlers" => {
            let order = match sort {
                "recent" => "recent DESC",
                "winrate" => {
                    "CASE WHEN wins + losses > 0 THEN 1.0 * wins / (wins + losses) END DESC, matches DESC"
                }
                "name" if data.get("name_order").is_some() => {
                    let names = catalog_names(data, "name_order")?;
                    values.push(serde_json::to_string(&names)?.into());
                    "name = '' ASC, coalesce((SELECT key FROM json_each(?) WHERE value = brawler_group(name)), 2147483647)"
                }
                "name" => "name = '' ASC",
                _ => "matches DESC",
            };
            format!(
                "WITH raw AS (
                    SELECT brawler, count(*) AS games, sum({WIN}) AS victories,
                        sum({LOSS}) AS defeats, sum(outcome IN ('draw', 'trio-rank-3')) AS draws,
                        sum({DURATION}) AS played, max({CLOCK}) AS ended
                    FROM matches WHERE {filter} GROUP BY brawler
                 )
                 SELECT min(coalesce(brawler, '')) AS name, sum(games) AS matches,
                        coalesce(sum(victories),0) AS wins, coalesce(sum(defeats),0) AS losses,
                        coalesce(sum(draws),0), sum(played),
                        strftime('%Y-%m-%dT%H:%M:%fZ', max(ended)), max(ended) AS recent
                 FROM raw GROUP BY brawler_group(brawler)
                 ORDER BY {order}, brawler_group(name), name LIMIT ? OFFSET ?"
            )
        }
        "sessions" => format!(
            "SELECT nullif(run, ''), strftime('%Y-%m-%dT%H:%M:%fZ', min({CLOCK})),
                    strftime('%Y-%m-%dT%H:%M:%fZ', max({CLOCK})), count(*),
                    coalesce(sum({WIN}), 0), sum({DURATION}), min(mode)
             FROM matches WHERE {filter}
             GROUP BY nullif(run, '')
             ORDER BY max({CLOCK}) DESC, max(id) DESC LIMIT ? OFFSET ?"
        ),
        _ => format!(
            "SELECT ended, brawler, outcome, {DURATION}, mode, game_mode, details,
                    trophies_before, trophies_after
             FROM matches
             LEFT JOIN pyla_match_details ON pyla_match_details.match_id = matches.id
             LEFT JOIN match_trophies ON match_trophies.match_id = matches.id
             WHERE {filter}
             ORDER BY {CLOCK} DESC, id DESC LIMIT ? OFFSET ?"
        ),
    };
    values.push(limit.into());
    values.push((page * limit).into());
    let mut stmt = db.prepare_cached(&sql)?;
    let mut cursor = stmt.query(params_from_iter(values))?;
    while let Some(row) = cursor.next()? {
        match view {
            "brawlers" => {
                let v = cells(row, 7)?;
                groups.push(json!({
                    "name": catalog_name(v[0].as_str().unwrap_or_default()),
                    "matches": v[1],
                    "wins": v[2],
                    "losses": v[3],
                    "draws": v[4],
                    "seconds": v[5],
                    "ended": v[6],
                }));
            }
            "sessions" => {
                let v = cells(row, 7)?;
                groups.push(json!({
                    "run": v[0],
                    "first": v[1],
                    "last": v[2],
                    "matches": v[3],
                    "wins": v[4],
                    "seconds": v[5],
                    "mode": v[6],
                }));
            }
            _ => {
                let idx = rows.len().to_string();
                if let Some(raw) = row.get::<_, Option<String>>(6)?
                    && let Ok(parsed) = serde_json::from_str(&raw)
                {
                    details[&idx] = parsed;
                }
                if let Some(before) = row.get::<_, Option<i64>>(7)? {
                    trophies[&idx] = json!({"before":before,"after":row.get::<_,Option<i64>>(8)?});
                }
                rows.push(Value::Array(cells(row, 6)?));
            }
        }
    }
    let mut result = json!({
        "row_total": row_total,
        "view": view,
        "total": totals[0],
        "wins": totals[1],
        "losses": totals[2],
        "seconds": totals[3],
        "page": page,
        "limit": limit,
        "snapshot": snapshot,
        "accounts": summary.tags,
        "game_modes": summary.game_modes,
    });
    result["pyla_details"] = details;
    result["match_trophies"] = trophies;
    result["rows"] = Value::Array(rows);
    result["groups"] = Value::Array(groups);
    Ok(result)
}
