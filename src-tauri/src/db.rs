//! Local SQLite database.
//!
//! All BookmarkMap data lives in one SQLite file in the app's data folder.
//! The schema is versioned with `PRAGMA user_version`: each entry in
//! [`MIGRATIONS`] upgrades the schema by one version. Never edit a migration
//! that has shipped; add a new one instead.

use std::path::Path;
use std::sync::Mutex;

use rusqlite::Connection;

/// Schema migrations, applied in order. Index 0 upgrades version 0 → 1, etc.
const MIGRATIONS: &[&str] = &[
    // v1: where bookmarks come from, and the bookmarks themselves.
    r#"
    -- A browser profile or imported file that bookmarks are read from.
    CREATE TABLE sources (
        id              INTEGER PRIMARY KEY,
        browser         TEXT    NOT NULL,          -- 'edge', 'chrome', 'firefox', 'html', ...
        profile         TEXT    NOT NULL,          -- profile name shown to the user
        path            TEXT    NOT NULL UNIQUE,   -- file the bookmarks are read from
        enabled         INTEGER NOT NULL DEFAULT 1,
        last_scanned_at INTEGER                    -- unix ms
    );

    -- One row per unique link, however many browsers/folders it appears in.
    CREATE TABLE bookmarks (
        id             INTEGER PRIMARY KEY,
        url            TEXT    NOT NULL,           -- URL as first seen
        url_normalized TEXT    NOT NULL UNIQUE,    -- key used to merge duplicates
        title          TEXT,
        added_at       INTEGER,                    -- earliest "date added" in any source, unix ms
        first_seen_at  INTEGER NOT NULL,           -- when BookmarkMap first found it, unix ms
        removed_at     INTEGER                     -- set when no source contains it any more
    );

    -- Every place a bookmark lives: which source, which folder.
    CREATE TABLE bookmark_locations (
        id          INTEGER PRIMARY KEY,
        bookmark_id INTEGER NOT NULL REFERENCES bookmarks(id) ON DELETE CASCADE,
        source_id   INTEGER NOT NULL REFERENCES sources(id)   ON DELETE CASCADE,
        folder_path TEXT    NOT NULL,              -- e.g. 'Bookmarks bar/Recipes/Italian'
        title       TEXT,                          -- title as stored in this source
        added_at    INTEGER,                       -- unix ms, as stored in this source
        UNIQUE (bookmark_id, source_id, folder_path)
    );
    CREATE INDEX idx_locations_source ON bookmark_locations(source_id);

    -- Simple key/value user settings.
    CREATE TABLE settings (
        key   TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    "#,
    // v2: remember why a source could not be read, to show it to the user.
    r#"
    ALTER TABLE sources ADD COLUMN last_error TEXT;
    "#,
    // v3: the latest link check of each bookmark.
    r#"
    CREATE TABLE link_checks (
        bookmark_id INTEGER PRIMARY KEY REFERENCES bookmarks(id) ON DELETE CASCADE,
        status      TEXT    NOT NULL,  -- ok, redirected, soft_dead, parked, dead, unknown
        http_status INTEGER,
        final_url   TEXT,              -- where the link leads now, if it moved
        reason      TEXT,              -- plain-language explanation
        rescued_url TEXT,              -- a shorter link that still works
        archive_url TEXT,              -- a Wayback Machine copy
        checked_at  INTEGER NOT NULL   -- unix ms
    );
    CREATE INDEX idx_link_checks_status ON link_checks(status);
    "#,
    // v4: what each page says about itself, and the AI model's "meaning
    // fingerprint" (embedding) of each bookmark.
    r#"
    CREATE TABLE pages (
        bookmark_id INTEGER PRIMARY KEY REFERENCES bookmarks(id) ON DELETE CASCADE,
        lang        TEXT,              -- main language code, e.g. "de"
        title       TEXT,
        description TEXT,
        text        TEXT    NOT NULL DEFAULT '',  -- start of the visible text
        read_at     INTEGER NOT NULL   -- unix ms
    );
    CREATE TABLE embeddings (
        bookmark_id INTEGER PRIMARY KEY REFERENCES bookmarks(id) ON DELETE CASCADE,
        model       TEXT    NOT NULL,  -- which AI model made it
        input_hash  TEXT    NOT NULL,  -- hash of the text it was made from
        vector      BLOB    NOT NULL,  -- little-endian f32 values
        made_at     INTEGER NOT NULL   -- unix ms
    );
    "#,
    // v5: topics found among the bookmarks, grouped into broader themes.
    r#"
    CREATE TABLE themes (
        id       INTEGER PRIMARY KEY,
        name     TEXT NOT NULL,
        keywords TEXT NOT NULL         -- JSON list, best first
    );
    CREATE TABLE topics (
        id       INTEGER PRIMARY KEY,
        theme_id INTEGER NOT NULL REFERENCES themes(id) ON DELETE CASCADE,
        name     TEXT NOT NULL,
        keywords TEXT NOT NULL,        -- JSON list, best first
        centre   BLOB NOT NULL         -- average fingerprint, little-endian f32
    );
    CREATE TABLE topic_members (
        bookmark_id INTEGER PRIMARY KEY REFERENCES bookmarks(id) ON DELETE CASCADE,
        topic_id    INTEGER REFERENCES topics(id) ON DELETE SET NULL,  -- NULL: unsorted
        grouped     INTEGER NOT NULL,  -- 1: part of the last full grouping, 0: added since
        placed_at   INTEGER NOT NULL   -- unix ms
    );
    CREATE INDEX idx_topic_members_topic ON topic_members(topic_id);
    "#,
    // v6: where each bookmark sits on the map. Topics found so far were
    // influenced by folder names, which are no longer used: start afresh.
    r#"
    DELETE FROM topic_members;
    DELETE FROM topics;
    DELETE FROM themes;
    DELETE FROM settings WHERE key = 'topics_grouped_at';
    ALTER TABLE topic_members ADD COLUMN x REAL NOT NULL DEFAULT 0;
    ALTER TABLE topic_members ADD COLUMN y REAL NOT NULL DEFAULT 0;
    "#,
    // v7: each topic's bubble on the map. Topics saved without one are
    // grouped afresh, so every topic gets its bubble.
    r#"
    DELETE FROM topic_members;
    DELETE FROM topics;
    DELETE FROM themes;
    DELETE FROM settings WHERE key = 'topics_grouped_at';
    ALTER TABLE topics ADD COLUMN x REAL NOT NULL DEFAULT 0;  -- bubble middle
    ALTER TABLE topics ADD COLUMN y REAL NOT NULL DEFAULT 0;
    ALTER TABLE topics ADD COLUMN r REAL NOT NULL DEFAULT 0;  -- bubble radius
    "#,
    // v8: translations of Chinese titles, descriptions and topic words, kept
    // by their original text.
    r#"
    CREATE TABLE translations (
        source     TEXT PRIMARY KEY,   -- the original text
        translated TEXT NOT NULL,      -- in English
        model      TEXT NOT NULL,      -- which model made it
        made_at    INTEGER NOT NULL    -- unix ms
    );
    "#,
    // v9: translation was taken out again; its table goes.
    r#"
    DROP TABLE IF EXISTS translations;
    "#,
    // v10: page text read from the open tab by the browser extension. It is
    // kept when a later link check reads the page again (which may only see
    // a sign-in page).
    r#"
    ALTER TABLE pages ADD COLUMN from_tab INTEGER NOT NULL DEFAULT 0;
    "#,
    // v11: names and summaries written by the optional writing AI. Names are
    // also kept by what they were made from, so a regrouping that finds the
    // same topic again reuses its name instead of writing it anew.
    r#"
    ALTER TABLE topics ADD COLUMN ai_name TEXT;
    ALTER TABLE themes ADD COLUMN ai_name TEXT;
    CREATE TABLE ai_names (
        input_hash TEXT PRIMARY KEY,   -- model, prompt and input
        name       TEXT    NOT NULL,
        made_at    INTEGER NOT NULL    -- unix ms
    );
    CREATE TABLE ai_summaries (
        bookmark_id INTEGER PRIMARY KEY REFERENCES bookmarks(id) ON DELETE CASCADE,
        input_hash  TEXT    NOT NULL,  -- model, prompt and page text
        text        TEXT    NOT NULL,
        made_at     INTEGER NOT NULL   -- unix ms
    );
    "#,
    // v12: when a link that used to work stopped working (unix ms); cleared
    // when it works again. Background rechecks use it to say which links
    // broke since the user last looked.
    r#"
    ALTER TABLE link_checks ADD COLUMN broke_at INTEGER;
    "#,
    // v13: the user's own new folder structure (see plan.rs). A bookmark
    // without a row was never sorted; one with no folder was taken out of it.
    r#"
    CREATE TABLE plan_folders (
        id        INTEGER PRIMARY KEY,
        parent_id INTEGER REFERENCES plan_folders(id) ON DELETE CASCADE,  -- null: top level
        name      TEXT    NOT NULL
    );
    CREATE TABLE plan_items (
        bookmark_id INTEGER PRIMARY KEY REFERENCES bookmarks(id) ON DELETE CASCADE,
        folder_id   INTEGER REFERENCES plan_folders(id) ON DELETE SET NULL,
        confirmed   INTEGER NOT NULL,  -- 1: put there by the user, 0: proposed by the AI
        placed_at   INTEGER NOT NULL   -- unix ms
    );
    CREATE INDEX idx_plan_items_folder ON plan_items(folder_id);
    "#,
    // v14: set when the user says a link works although checks call it broken:
    // what the latest check found. `status` is then 'ok', so everything that
    // reads it follows the user. Null: no correction.
    r#"
    ALTER TABLE link_checks ADD COLUMN found_status TEXT;
    "#,
];

/// The schema version this build of the app expects.
pub const SCHEMA_VERSION: i64 = MIGRATIONS.len() as i64;

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(
        "the database was created by a newer version of BookmarkMap (schema {found}, this app knows {known})"
    )]
    TooNew { found: i64, known: i64 },
}

/// Shared database handle, stored in Tauri's managed state.
pub struct Db(pub Mutex<Connection>);

/// Opens (or creates) the database file and brings its schema up to date.
pub fn open(path: &Path) -> Result<Connection, DbError> {
    let mut conn = Connection::open(path)?;
    configure(&conn)?;
    migrate(&mut conn)?;
    Ok(conn)
}

fn configure(conn: &Connection) -> rusqlite::Result<()> {
    // WAL lets the UI read while a background scan writes.
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    // If another program has the database open, wait for it instead of failing.
    conn.busy_timeout(std::time::Duration::from_secs(10))?;
    Ok(())
}

/// Applies every migration newer than the database's current version,
/// each in its own transaction.
pub fn migrate(conn: &mut Connection) -> Result<(), DbError> {
    let current = schema_version(conn)?;
    if current > SCHEMA_VERSION {
        return Err(DbError::TooNew {
            found: current,
            known: SCHEMA_VERSION,
        });
    }
    for (index, sql) in MIGRATIONS.iter().enumerate().skip(current as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", index as i64 + 1)?;
        tx.commit()?;
    }
    Ok(())
}

pub fn schema_version(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("PRAGMA user_version", [], |row| row.get(0))
}

pub fn bookmark_count(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM bookmarks WHERE removed_at IS NULL",
        [],
        |row| row.get(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_database_reaches_latest_schema() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open(&dir.path().join("test.db")).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION);
        assert_eq!(bookmark_count(&conn).unwrap(), 0);
    }

    #[test]
    fn reopening_is_a_no_op() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        drop(open(&path).unwrap());
        let conn = open(&path).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn newer_database_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        {
            let conn = open(&path).unwrap();
            conn.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
                .unwrap();
        }
        assert!(matches!(open(&path), Err(DbError::TooNew { .. })));
    }

    #[test]
    fn older_database_gets_topic_bubbles() {
        // A database at v6, with topics saved before bubbles existed.
        let mut conn = Connection::open_in_memory().unwrap();
        for (index, sql) in MIGRATIONS.iter().take(6).enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.pragma_update(None, "user_version", index as i64 + 1).unwrap();
        }
        conn.execute_batch(
            "INSERT INTO themes (id, name, keywords) VALUES (1, 'Food', '[]');
             INSERT INTO topics (id, theme_id, name, keywords, centre) VALUES (1, 1, 'pasta', '[]', x'00');
             INSERT INTO settings (key, value) VALUES ('topics_grouped_at', '1');",
        )
        .unwrap();

        migrate(&mut conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION);
        conn.prepare("SELECT id, x, y, r FROM topics").unwrap();
        let left: i64 = conn.query_row("SELECT COUNT(*) FROM topics", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0, "old topics are cleared, to be grouped afresh");
        let grouped: i64 = conn
            .query_row("SELECT COUNT(*) FROM settings WHERE key = 'topics_grouped_at'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(grouped, 0);
    }

    #[test]
    fn deleting_a_bookmark_removes_its_locations() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open(&dir.path().join("test.db")).unwrap();
        conn.execute_batch(
            "INSERT INTO sources (id, browser, profile, path) VALUES (1, 'edge', 'Default', 'x');
             INSERT INTO bookmarks (id, url, url_normalized, first_seen_at)
                 VALUES (1, 'https://a.example/', 'https://a.example/', 0);
             INSERT INTO bookmark_locations (bookmark_id, source_id, folder_path)
                 VALUES (1, 1, 'Bookmarks bar');
             DELETE FROM bookmarks WHERE id = 1;",
        )
        .unwrap();
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM bookmark_locations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }
}
