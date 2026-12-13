CREATE TABLE IF NOT EXISTS matches (
    id INTEGER PRIMARY KEY,
    ended TEXT,
    brawler TEXT,
    outcome TEXT,
    seconds REAL,
    mode TEXT NOT NULL DEFAULT 'legacy',
    run TEXT,
    game_mode TEXT
);

CREATE TABLE IF NOT EXISTS match_trophies (
    match_id INTEGER PRIMARY KEY,
    trophies_before INTEGER NOT NULL,
    trophies_after INTEGER
);

CREATE TABLE IF NOT EXISTS run_accounts (
    run TEXT PRIMARY KEY,
    tag TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS session_events (
    id INTEGER PRIMARY KEY,
    run TEXT,
    recorded TEXT,
    serial TEXT,
    mode TEXT,
    level TEXT,
    message TEXT
);

CREATE INDEX IF NOT EXISTS session_errors_device ON session_events(serial, id) WHERE level = 'error';
CREATE INDEX IF NOT EXISTS session_errors_latest ON session_events(id DESC) WHERE level = 'error';

CREATE TABLE IF NOT EXISTS completed_goals (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    serial TEXT NOT NULL,
    brawler TEXT NOT NULL,
    metric TEXT NOT NULL,
    target INTEGER NOT NULL,
    queue_complete INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS completed_goals_device ON completed_goals(serial, id);

CREATE TABLE IF NOT EXISTS pyla_imports (
    fingerprint TEXT PRIMARY KEY
);

CREATE TABLE IF NOT EXISTS pyla_match_details (
    fingerprint TEXT PRIMARY KEY,
    match_id INTEGER NOT NULL UNIQUE,
    details TEXT
);
