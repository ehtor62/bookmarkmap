//! The bookmark library: keeps the database in step with the sources.
//!
//! A scan reads every source and replaces that source's locations in the
//! database. Bookmarks are merged by their normalized URL, so a link saved in
//! three folders or two browsers is one bookmark with three locations.
//! A bookmark that no enabled source contains any more is marked removed
//! (never deleted, so later milestones can keep its history).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::Serialize;

use crate::linkcheck::{page, CheckResult};
use crate::normalize;
use crate::sources::{self, RawBookmark, HTML_FILE, SAVED};

/// Links are checked again after this long.
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// Links are checked again after this many days, unless the user chose otherwise.
const RECHECK_DAYS: i64 = 30;
#[cfg(test)]
const RECHECK_AFTER_MS: i64 = RECHECK_DAYS * DAY_MS;

const SETTING_ARCHIVE_LOOKUP: &str = "archive_lookup";
const SETTING_WATCH_BROWSERS: &str = "watch_browsers";
const SETTING_RECHECK_DAYS: &str = "recheck_days";
const SETTING_BACKGROUND_CHECKS: &str = "background_checks";
const SETTING_KEEP_IN_TRAY: &str = "keep_in_tray";
const SETTING_CHECK_UPDATES: &str = "check_updates";
/// An update is being installed: the new version shows its window.
const SETTING_SHOW_AFTER_UPDATE: &str = "show_after_update";
/// Links that broke before this time (unix ms) were already shown to the user.
const SETTING_BROKEN_SEEN_AT: &str = "broken_seen_at";
/// Link statuses that mean the link works.
const WORKING: &str = "'ok', 'redirected'";
/// Length of the page summary shown under each bookmark.
const SUMMARY_CHARS: usize = 240;

#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("{0}")]
    Read(String),
}

type Result<T> = std::result::Result<T, LibraryError>;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceInfo {
    pub id: i64,
    pub browser: String,
    pub browser_label: String,
    pub profile: String,
    pub path: String,
    pub is_file_import: bool,
    pub enabled: bool,
    pub bookmark_count: i64,
    pub last_scanned_at: Option<i64>,
    pub last_error: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceReport {
    pub source_id: i64,
    /// Bookmarks stored from this source.
    pub stored: usize,
    /// Entries ignored because they are not web pages (bookmarklets, ...).
    pub skipped: usize,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanReport {
    pub sources: Vec<SourceReport>,
    /// Bookmarks seen for the first time in this scan.
    pub new_bookmarks: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BookmarkItem {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub host: String,
    pub added_at: Option<i64>,
    pub first_seen_at: i64,
    pub locations: Vec<LocationItem>,
    /// The latest link check, if the link was checked.
    pub health: Option<Health>,
    /// What the page says it is about (its description, or the start of its text).
    pub summary: Option<String>,
    /// The topic it was grouped into; `None` if unsorted or not grouped yet.
    pub topic_id: Option<i64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Health {
    pub status: String,
    pub http_status: Option<i64>,
    pub final_url: Option<String>,
    pub reason: Option<String>,
    pub rescued_url: Option<String>,
    /// The rescue is only the website's home page, not a nearby page.
    pub rescue_is_home: bool,
    pub archive_url: Option<String>,
    pub checked_at: i64,
    /// When it stopped working, if it worked at an earlier check.
    pub broke_at: Option<i64>,
    /// What the latest check found, where the user's "this link works"
    /// overrules it. `status` is then "ok".
    pub found_status: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub archive_lookup: bool,
    /// Notice changes to the browsers' bookmark files while the app runs.
    pub watch_browsers: bool,
    /// Links are checked again after this many days.
    pub recheck_days: i64,
    /// Recheck due links a few at a time while the app runs.
    pub background_checks: bool,
    /// Closing the window keeps the app running in the notification area.
    pub keep_in_tray: bool,
    /// Look for new versions of BookmarkMap on GitHub once a day.
    pub check_updates: bool,
}

/// A link that is due to be checked.
#[derive(Debug, Clone)]
pub struct DueLink {
    pub id: i64,
    pub url: String,
    /// The last check found it working.
    pub was_working: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocationItem {
    pub source_id: i64,
    pub folder_path: String,
}

/// Adds newly found browser profiles and forgets profiles that no longer exist.
pub fn discover_sources(conn: &mut Connection, now: i64) -> Result<()> {
    let found = sources::discover();
    let tx = conn.transaction()?;
    for s in &found {
        tx.execute(
            "INSERT INTO sources (browser, profile, path) VALUES (?1, ?2, ?3)
             ON CONFLICT(path) DO UPDATE SET browser = excluded.browser, profile = excluded.profile",
            params![s.browser, s.profile, s.path.to_string_lossy()],
        )?;
    }
    // A browser profile whose file is gone was deleted or uninstalled.
    // Imported files are kept even if the file was moved: their bookmarks
    // are already stored.
    let gone: Vec<i64> = {
        let mut stmt = tx.prepare("SELECT id, path FROM sources WHERE browser NOT IN (?1, ?2)")?;
        let rows = stmt.query_map([HTML_FILE, SAVED], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        rows.filter_map(|r| r.ok())
            .filter(|(_, path)| !Path::new(path).exists())
            .map(|(id, _)| id)
            .collect()
    };
    for id in gone {
        tx.execute("DELETE FROM sources WHERE id = ?1", [id])?;
    }
    refresh_bookmarks(&tx, now)?;
    tx.commit()?;
    Ok(())
}

/// Reads every source and brings the database up to date.
pub fn scan(conn: &mut Connection, now: i64) -> Result<ScanReport> {
    discover_sources(conn, now)?;
    scan_sources(conn, now, None)
}

/// Reads the given sources again (all of them for `None`), without looking
/// for new browser profiles.
pub fn scan_sources(conn: &mut Connection, now: i64, only: Option<&[i64]>) -> Result<ScanReport> {
    let all: Vec<(i64, String, String)> = {
        // Saved pages are not in a file: reading one would wipe them.
        let mut stmt = conn.prepare("SELECT id, browser, path FROM sources WHERE browser <> ?1 ORDER BY id")?;
        let rows = stmt.query_map([SAVED], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<rusqlite::Result<Vec<(i64, String, String)>>>()?
            .into_iter()
            .filter(|(id, _, _)| only.is_none_or(|o| o.contains(id)))
            .collect()
    };

    let mut report = ScanReport { sources: Vec::new(), new_bookmarks: 0 };
    for (id, browser, path) in all {
        let path = Path::new(&path);
        let read = if browser == HTML_FILE && !path.exists() {
            Err("The file no longer exists. The bookmarks imported from it earlier are kept.".to_string())
        } else {
            sources::read(&browser, path)
        };
        match read {
            Ok(entries) => {
                let tx = conn.transaction()?;
                let stats = store_entries(&tx, id, &entries, now)?;
                tx.execute(
                    "UPDATE sources SET last_scanned_at = ?1, last_error = NULL WHERE id = ?2",
                    params![now, id],
                )?;
                tx.commit()?;
                report.new_bookmarks += stats.added;
                report.sources.push(SourceReport {
                    source_id: id,
                    stored: stats.stored,
                    skipped: stats.skipped,
                    error: None,
                });
            }
            Err(message) => {
                // Keep what we stored last time; just remember the problem.
                conn.execute(
                    "UPDATE sources SET last_error = ?1 WHERE id = ?2",
                    params![message, id],
                )?;
                report.sources.push(SourceReport {
                    source_id: id,
                    stored: 0,
                    skipped: 0,
                    error: Some(message),
                });
            }
        }
    }

    let tx = conn.transaction()?;
    refresh_bookmarks(&tx, now)?;
    tx.commit()?;
    Ok(report)
}

/// Imports an exported bookmark file. Importing the same file again updates it.
pub fn import_file(conn: &mut Connection, path: &Path, now: i64) -> Result<SourceReport> {
    let entries = sources::read(HTML_FILE, path).map_err(LibraryError::Read)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "Bookmark file".into());

    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO sources (browser, profile, path, last_scanned_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(path) DO UPDATE SET enabled = 1, last_scanned_at = excluded.last_scanned_at,
             last_error = NULL",
        params![HTML_FILE, name, path.to_string_lossy(), now],
    )?;
    let id: i64 = tx.query_row(
        "SELECT id FROM sources WHERE path = ?1",
        [path.to_string_lossy()],
        |r| r.get(0),
    )?;
    let stats = store_entries(&tx, id, &entries, now)?;
    refresh_bookmarks(&tx, now)?;
    tx.commit()?;
    Ok(SourceReport {
        source_id: id,
        stored: stats.stored,
        skipped: stats.skipped,
        error: None,
    })
}

/// Includes or excludes a source's bookmarks. Nothing is deleted.
pub fn set_source_enabled(conn: &mut Connection, id: i64, enabled: bool, now: i64) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute("UPDATE sources SET enabled = ?1 WHERE id = ?2", params![enabled, id])?;
    refresh_bookmarks(&tx, now)?;
    tx.commit()?;
    Ok(())
}

/// Removes an imported file and its bookmarks. Browser profiles can only be
/// switched off, because the next scan would find them again.
pub fn remove_file_source(conn: &mut Connection, id: i64, now: i64) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute(
        "DELETE FROM sources WHERE id = ?1 AND browser = ?2",
        params![id, HTML_FILE],
    )?;
    refresh_bookmarks(&tx, now)?;
    tx.commit()?;
    Ok(())
}

pub fn list_sources(conn: &Connection) -> Result<Vec<SourceInfo>> {
    let mut stmt = conn.prepare(
        "SELECT s.id, s.browser, s.profile, s.path, s.enabled, s.last_scanned_at, s.last_error,
                (SELECT COUNT(*) FROM bookmark_locations l WHERE l.source_id = s.id)
         FROM sources s
         ORDER BY s.browser = ?1, s.browser, s.profile",
    )?;
    let rows = stmt.query_map([HTML_FILE], |r| {
        let browser: String = r.get(1)?;
        Ok(SourceInfo {
            id: r.get(0)?,
            browser_label: sources::browser_label(&browser).to_string(),
            is_file_import: browser == HTML_FILE,
            browser,
            profile: r.get(2)?,
            path: r.get(3)?,
            enabled: r.get(4)?,
            last_scanned_at: r.get(5)?,
            last_error: r.get(6)?,
            bookmark_count: r.get(7)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// All current bookmarks with the places they are stored in.
pub fn list_bookmarks(conn: &Connection) -> Result<Vec<BookmarkItem>> {
    let mut locations: HashMap<i64, Vec<LocationItem>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT l.bookmark_id, l.source_id, l.folder_path
             FROM bookmark_locations l JOIN sources s ON s.id = l.source_id
             WHERE s.enabled = 1
             ORDER BY l.source_id, l.folder_path",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            locations.entry(r.get(0)?).or_default().push(LocationItem {
                source_id: r.get(1)?,
                folder_path: r.get(2)?,
            });
        }
    }

    let mut stmt = conn.prepare(
        "SELECT b.id, b.url, COALESCE(b.title, ''), b.added_at, b.first_seen_at,
                c.status, c.http_status, c.final_url, c.reason, c.rescued_url, c.archive_url, c.checked_at,
                COALESCE(NULLIF(p.description, ''), NULLIF(substr(p.text, 1, 400), '')),
                t.topic_id, c.broke_at, c.found_status
         FROM bookmarks b
         LEFT JOIN link_checks c ON c.bookmark_id = b.id
         LEFT JOIN pages p ON p.bookmark_id = b.id
         LEFT JOIN topic_members t ON t.bookmark_id = b.id
         WHERE b.removed_at IS NULL",
    )?;
    let rows = stmt.query_map([], |r| {
        let id: i64 = r.get(0)?;
        let url: String = r.get(1)?;
        let health = match r.get::<_, Option<String>>(5)? {
            Some(status) => {
                // A correction only shows while the checks disagree with it.
                let found_status = r
                    .get::<_, Option<String>>(15)?
                    .filter(|found| !matches!(found.as_str(), "ok" | "redirected"));
                // A link that works needs no replacement.
                let corrected = found_status.is_some();
                let rescued_url = r.get::<_, Option<String>>(9)?.filter(|_| !corrected);
                Some(Health {
                    status,
                    http_status: r.get(6)?,
                    final_url: r.get(7)?,
                    reason: r.get(8)?,
                    rescue_is_home: rescued_url.as_deref().is_some_and(crate::linkcheck::classify::is_home_page),
                    rescued_url,
                    archive_url: r.get::<_, Option<String>>(10)?.filter(|_| !corrected),
                    checked_at: r.get(11)?,
                    broke_at: r.get::<_, Option<i64>>(14)?.filter(|_| !corrected),
                    found_status,
                })
            }
            None => None,
        };
        Ok(BookmarkItem {
            id,
            host: normalize::display_host(&url),
            url,
            title: r.get(2)?,
            added_at: r.get(3)?,
            first_seen_at: r.get(4)?,
            locations: Vec::new(),
            health,
            summary: r
                .get::<_, Option<String>>(12)?
                .map(|s| page::shorten(&page::strip_clutter(&s), SUMMARY_CHARS))
                .filter(|s| !s.is_empty()),
            topic_id: r.get(13)?,
        })
    })?;
    let mut items = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    for item in &mut items {
        item.locations = locations.remove(&item.id).unwrap_or_default();
    }
    Ok(items)
}

/// Web links to check: those never checked or checked longer ago than the
/// recheck setting (30 days unless changed),
/// working links whose page text hasn't been read yet (checked by an older
/// version of the app), or every link when `all` is set.
pub fn links_to_check(conn: &Connection, all: bool, now: i64) -> Result<Vec<(i64, String)>> {
    let mut stmt = conn.prepare(&format!("SELECT b.id, b.url {DUE_FROM} ORDER BY b.id"))?;
    let rows = stmt.query_map(params![all, due_before(conn, now)?], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Bookmarks, their latest check, and whether they are due (?1: check all,
/// ?2: links checked before this time are due).
const DUE_FROM: &str = "FROM bookmarks b LEFT JOIN link_checks c ON c.bookmark_id = b.id
     WHERE b.removed_at IS NULL
       AND (b.url LIKE 'http://%' OR b.url LIKE 'https://%')
       AND (?1 OR c.checked_at IS NULL OR c.checked_at < ?2
            OR (COALESCE(c.found_status, c.status) IN ('ok', 'redirected')
                AND NOT EXISTS (SELECT 1 FROM pages p WHERE p.bookmark_id = b.id)))";

fn due_before(conn: &Connection, now: i64) -> Result<i64> {
    Ok(now - settings(conn)?.recheck_days * DAY_MS)
}

/// Up to `limit` due links for a background round: new links first (so the
/// AI can read them soon), then those checked longest ago.
pub fn links_due(conn: &Connection, now: i64, limit: usize) -> Result<Vec<DueLink>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT b.id, b.url, COALESCE(COALESCE(c.found_status, c.status) IN ({WORKING}), 0) {DUE_FROM}
         ORDER BY c.checked_at IS NOT NULL, c.checked_at, b.id LIMIT ?3"
    ))?;
    let rows = stmt.query_map(params![false, due_before(conn, now)?, limit as i64], |r| {
        Ok(DueLink {
            id: r.get(0)?,
            url: r.get(1)?,
            was_working: r.get(2)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The web link of a bookmark that is still there.
pub fn web_link(conn: &Connection, id: i64) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT url FROM bookmarks WHERE id = ?1 AND removed_at IS NULL
                 AND (url LIKE 'http://%' OR url LIKE 'https://%')",
            [id],
            |r| r.get(0),
        )
        .optional()?)
}

/// How many links are due to be checked.
pub fn due_count(conn: &Connection, now: i64) -> Result<usize> {
    let n: i64 = conn.query_row(
        &format!("SELECT COUNT(*) {DUE_FROM}"),
        params![false, due_before(conn, now)?],
        |r| r.get(0),
    )?;
    Ok(n as usize)
}

/// Links that worked before and are still broken, broken since the user last
/// looked (see [`mark_broken_seen`]).
pub fn newly_broken(conn: &Connection) -> Result<usize> {
    let seen: i64 = setting(conn, SETTING_BROKEN_SEEN_AT)?
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM link_checks c JOIN bookmarks b ON b.id = c.bookmark_id
         WHERE b.removed_at IS NULL AND c.broke_at > ?1 AND c.found_status IS NULL",
        [seen],
        |r| r.get(0),
    )?;
    Ok(n as usize)
}

pub fn mark_broken_seen(conn: &Connection, now: i64) -> Result<()> {
    set_setting(conn, SETTING_BROKEN_SEEN_AT, &now.to_string())
}

/// Records that the user says a link works although checks call it broken, or
/// takes that back. Later checks keep the correction (see [`store_check`]).
pub fn set_link_works(conn: &Connection, bookmark_id: i64, works: bool) -> Result<()> {
    let sql = if works {
        "UPDATE link_checks SET found_status = status, status = 'ok'
         WHERE bookmark_id = ?1 AND found_status IS NULL AND status IN ('dead', 'soft_dead', 'parked')"
    } else {
        "UPDATE link_checks SET status = found_status, found_status = NULL
         WHERE bookmark_id = ?1 AND found_status IS NOT NULL"
    };
    conn.execute(sql, [bookmark_id])?;
    Ok(())
}

/// Saves a check. Returns whether the link counts as working only because the
/// user said so.
pub fn store_check(conn: &Connection, bookmark_id: i64, result: &CheckResult, now: i64) -> Result<bool> {
    conn.execute(
        "INSERT INTO link_checks
             (bookmark_id, status, http_status, final_url, reason, rescued_url, archive_url, checked_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(bookmark_id) DO UPDATE SET
             -- the user's correction stands, whatever the check found
             status = CASE WHEN link_checks.found_status IS NOT NULL
                                AND excluded.status NOT IN ('ok', 'redirected') THEN 'ok'
                           ELSE excluded.status END,
             found_status = CASE WHEN link_checks.found_status IS NOT NULL THEN excluded.status END,
             http_status = excluded.http_status,
             final_url = excluded.final_url, reason = excluded.reason,
             rescued_url = excluded.rescued_url,
             -- keep an archive copy found earlier if this check didn't look one up
             archive_url = CASE WHEN excluded.status IN ('ok', 'redirected') THEN NULL
                                ELSE COALESCE(excluded.archive_url, link_checks.archive_url) END,
             -- when a working link broke; an unclear result changes nothing
             broke_at = CASE
                 WHEN excluded.status IN ('ok', 'redirected') THEN NULL
                 WHEN excluded.status IN ('dead', 'soft_dead', 'parked')
                      AND link_checks.found_status IS NULL
                      AND link_checks.status IN ('ok', 'redirected') THEN excluded.checked_at
                 ELSE link_checks.broke_at END,
             checked_at = excluded.checked_at",
        params![
            bookmark_id,
            result.status.as_str(),
            result.http_status,
            result.final_url,
            result.reason,
            result.rescued_url,
            result.archive_url,
            now
        ],
    )?;
    if let Some(page) = &result.page {
        // An empty reading (e.g. now a sign-in page) keeps what was read before.
        conn.execute(
            "INSERT INTO pages (bookmark_id, lang, title, description, text, read_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(bookmark_id) DO UPDATE SET
                 lang = COALESCE(excluded.lang, pages.lang),
                 title = COALESCE(excluded.title, pages.title),
                 description = COALESCE(excluded.description, pages.description),
                 text = CASE WHEN excluded.text = '' THEN pages.text ELSE excluded.text END,
                 read_at = excluded.read_at
             WHERE pages.from_tab = 0",
            params![bookmark_id, page.lang, page.title, page.description, page.text, now],
        )?;
    }
    Ok(conn.query_row(
        "SELECT COALESCE(found_status NOT IN ('ok', 'redirected'), 0) FROM link_checks WHERE bookmark_id = ?1",
        [bookmark_id],
        |r| r.get(0),
    )?)
}

fn setting(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional()?)
}

fn set_setting(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

pub fn settings(conn: &Connection) -> Result<Settings> {
    Ok(Settings {
        archive_lookup: setting(conn, SETTING_ARCHIVE_LOOKUP)?.as_deref() == Some("1"),
        watch_browsers: setting(conn, SETTING_WATCH_BROWSERS)?.as_deref() != Some("0"),
        recheck_days: setting(conn, SETTING_RECHECK_DAYS)?
            .and_then(|v| v.parse().ok())
            .filter(|d| *d >= 1)
            .unwrap_or(RECHECK_DAYS),
        background_checks: setting(conn, SETTING_BACKGROUND_CHECKS)?.as_deref() != Some("0"),
        keep_in_tray: setting(conn, SETTING_KEEP_IN_TRAY)?.as_deref() == Some("1"),
        check_updates: setting(conn, SETTING_CHECK_UPDATES)?.as_deref() != Some("0"),
    })
}

pub fn set_check_updates(conn: &Connection, enabled: bool) -> Result<()> {
    set_setting(conn, SETTING_CHECK_UPDATES, if enabled { "1" } else { "0" })
}

/// Before an update: the new version should show its window, even if this one
/// was started without.
pub fn set_show_after_update(conn: &Connection, show: bool) -> Result<()> {
    set_setting(conn, SETTING_SHOW_AFTER_UPDATE, if show { "1" } else { "0" })
}

/// Whether this is the first start after an update (asked once per start).
pub fn take_show_after_update(conn: &Connection) -> Result<bool> {
    let show = setting(conn, SETTING_SHOW_AFTER_UPDATE)?.as_deref() == Some("1");
    if show {
        set_show_after_update(conn, false)?;
    }
    Ok(show)
}

pub fn set_background_checks(conn: &Connection, enabled: bool) -> Result<()> {
    set_setting(conn, SETTING_BACKGROUND_CHECKS, if enabled { "1" } else { "0" })
}

pub fn set_keep_in_tray(conn: &Connection, enabled: bool) -> Result<()> {
    set_setting(conn, SETTING_KEEP_IN_TRAY, if enabled { "1" } else { "0" })
}

pub fn set_archive_lookup(conn: &Connection, enabled: bool) -> Result<()> {
    set_setting(conn, SETTING_ARCHIVE_LOOKUP, if enabled { "1" } else { "0" })
}

pub fn set_watch_browsers(conn: &Connection, enabled: bool) -> Result<()> {
    set_setting(conn, SETTING_WATCH_BROWSERS, if enabled { "1" } else { "0" })
}

pub fn set_recheck_days(conn: &Connection, days: i64) -> Result<()> {
    set_setting(conn, SETTING_RECHECK_DAYS, &days.clamp(1, 3650).to_string())
}

/// The bookmark file of each switched-on browser profile (not imported files,
/// which don't change), to notice changes while the app runs.
pub fn watched_files(conn: &Connection) -> Result<Vec<(i64, PathBuf)>> {
    let mut stmt = conn.prepare("SELECT id, path FROM sources WHERE enabled = 1 AND browser NOT IN (?1, ?2)")?;
    let rows = stmt.query_map([HTML_FILE, SAVED], |r| Ok((r.get(0)?, PathBuf::from(r.get::<_, String>(1)?))))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The browser profiles to read again after a start, for bookmarks saved while
/// the app was closed. None if the user switched watching off, or never
/// scanned: the first scan is theirs to start.
pub fn sources_to_catch_up(conn: &Connection) -> Result<Vec<i64>> {
    let scanned: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sources WHERE last_scanned_at IS NOT NULL AND browser NOT IN (?1, ?2))",
        [HTML_FILE, SAVED],
        |r| r.get(0),
    )?;
    if !scanned || !settings(conn)?.watch_browsers {
        return Ok(Vec::new());
    }
    Ok(watched_files(conn)?.into_iter().map(|(id, _)| id).collect())
}

/// Changes whenever bookmarks are added, removed or moved: to tell whether a
/// scan found anything.
pub fn fingerprint(conn: &Connection) -> Result<(i64, f64, f64)> {
    Ok(conn.query_row(
        "SELECT COUNT(*), TOTAL(bookmark_id), TOTAL(length(folder_path) * source_id) FROM bookmark_locations",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?)
}

struct StoreStats {
    stored: usize,
    skipped: usize,
    added: usize,
}

/// Replaces everything stored for one source with `entries`.
fn store_entries(
    tx: &Transaction,
    source_id: i64,
    entries: &[RawBookmark],
    now: i64,
) -> rusqlite::Result<StoreStats> {
    tx.execute("DELETE FROM bookmark_locations WHERE source_id = ?1", [source_id])?;

    let mut insert_bookmark = tx.prepare_cached(
        "INSERT INTO bookmarks (url, url_normalized, title, added_at, first_seen_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(url_normalized) DO NOTHING",
    )?;
    let mut find_bookmark = tx.prepare_cached("SELECT id FROM bookmarks WHERE url_normalized = ?1")?;
    let mut insert_location = tx.prepare_cached(
        "INSERT OR IGNORE INTO bookmark_locations (bookmark_id, source_id, folder_path, title, added_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;

    let mut stats = StoreStats { stored: 0, skipped: 0, added: 0 };
    for entry in entries {
        let Some(key) = normalize::key(&entry.url) else {
            stats.skipped += 1;
            continue;
        };
        stats.added += insert_bookmark.execute(params![
            entry.url.trim(),
            key,
            entry.title,
            entry.added_at,
            now
        ])?;
        let id: i64 = find_bookmark.query_row([&key], |r| r.get(0))?;
        insert_location.execute(params![id, source_id, entry.folder_path, entry.title, entry.added_at])?;
        stats.stored += 1;
    }
    Ok(stats)
}

/// Recomputes which bookmarks are current and their date and title, based on
/// the enabled sources.
fn refresh_bookmarks(tx: &Transaction, now: i64) -> rusqlite::Result<()> {
    tx.execute(
        "UPDATE bookmarks SET removed_at = CASE
             WHEN EXISTS (SELECT 1 FROM bookmark_locations l JOIN sources s ON s.id = l.source_id
                          WHERE l.bookmark_id = bookmarks.id AND s.enabled = 1)
             THEN NULL
             ELSE COALESCE(removed_at, ?1)
         END",
        [now],
    )?;
    tx.execute_batch(
        "UPDATE bookmarks SET
             added_at = (SELECT MIN(l.added_at) FROM bookmark_locations l JOIN sources s ON s.id = l.source_id
                         WHERE l.bookmark_id = bookmarks.id AND s.enabled = 1),
             title = COALESCE(
                 (SELECT l.title FROM bookmark_locations l JOIN sources s ON s.id = l.source_id
                  WHERE l.bookmark_id = bookmarks.id AND s.enabled = 1 AND l.title <> ''
                  ORDER BY l.added_at IS NULL, l.added_at, l.id LIMIT 1),
                 title)
         WHERE removed_at IS NULL;",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::linkcheck::classify::LinkStatus;
    use crate::linkcheck::page::PageInfo;

    fn bm(url: &str, title: &str, folder: &str, added: Option<i64>) -> RawBookmark {
        RawBookmark {
            url: url.into(),
            title: title.into(),
            folder_path: folder.into(),
            added_at: added,
        }
    }

    fn setup() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let conn = db::open(&dir.path().join("t.db")).unwrap();
        conn.execute_batch(
            "INSERT INTO sources (id, browser, profile, path) VALUES (1, 'edge', 'Default', 'a'), (2, 'chrome', 'Default', 'b');",
        )
        .unwrap();
        (dir, conn)
    }

    fn store(conn: &mut Connection, source: i64, entries: &[RawBookmark], now: i64) -> StoreStats {
        let tx = conn.transaction().unwrap();
        let stats = store_entries(&tx, source, entries, now).unwrap();
        refresh_bookmarks(&tx, now).unwrap();
        tx.commit().unwrap();
        stats
    }

    #[test]
    fn merges_duplicates_across_sources() {
        let (_d, mut conn) = setup();
        let s1 = store(
            &mut conn,
            1,
            &[
                bm("https://www.example.com/", "Example", "Bar", Some(2000)),
                bm("https://example.com", "Example again", "Bar/Old", Some(1000)),
                bm("javascript:void(0)", "Bookmarklet", "Bar", None),
            ],
            10,
        );
        assert_eq!((s1.stored, s1.skipped, s1.added), (2, 1, 1));

        let s2 = store(&mut conn, 2, &[bm("http://example.com/", "", "Other", Some(500))], 10);
        assert_eq!(s2.added, 0);

        let items = list_bookmarks(&conn).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].locations.len(), 3);
        assert_eq!(items[0].added_at, Some(500), "earliest date wins");
        assert_eq!(items[0].title, "Example again", "title from the oldest titled copy");
    }

    #[test]
    fn deleted_bookmarks_are_marked_removed_and_come_back() {
        let (_d, mut conn) = setup();
        store(&mut conn, 1, &[bm("https://a.example/", "A", "", None)], 10);
        store(&mut conn, 1, &[], 20);
        assert!(list_bookmarks(&conn).unwrap().is_empty());
        let removed: Option<i64> = conn
            .query_row("SELECT removed_at FROM bookmarks", [], |r| r.get(0))
            .unwrap();
        assert_eq!(removed, Some(20));

        store(&mut conn, 1, &[bm("https://a.example/", "A", "", None)], 30);
        assert_eq!(list_bookmarks(&conn).unwrap().len(), 1);
    }

    #[test]
    fn disabled_sources_are_hidden_not_deleted() {
        let (_d, mut conn) = setup();
        store(&mut conn, 1, &[bm("https://a.example/", "A", "", None)], 10);
        store(&mut conn, 2, &[bm("https://b.example/", "B", "", None)], 10);

        set_source_enabled(&mut conn, 2, false, 20).unwrap();
        let items = list_bookmarks(&conn).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].host, "a.example");

        set_source_enabled(&mut conn, 2, true, 30).unwrap();
        assert_eq!(list_bookmarks(&conn).unwrap().len(), 2);
    }

    #[test]
    fn imports_and_removes_html_files() {
        let (dir, mut conn) = setup();
        let file = dir.path().join("export.html");
        std::fs::write(
            &file,
            r#"<DL><p><DT><H3>Folder</H3><DL><p><DT><A HREF="https://c.example/">C</A></DL><p></DL>"#,
        )
        .unwrap();

        let report = import_file(&mut conn, &file, 10).unwrap();
        assert_eq!(report.stored, 1);
        let sources = list_sources(&conn).unwrap();
        let imported = sources.iter().find(|s| s.is_file_import).unwrap();
        assert_eq!(imported.profile, "export.html");
        assert_eq!(imported.bookmark_count, 1);

        remove_file_source(&mut conn, imported.id, 20).unwrap();
        assert!(list_bookmarks(&conn).unwrap().is_empty());
    }

    fn result(status: LinkStatus, archive: Option<&str>) -> CheckResult {
        CheckResult {
            status,
            http_status: None,
            final_url: None,
            reason: None,
            rescued_url: None,
            archive_url: archive.map(str::to_string),
            page: None,
        }
    }

    #[test]
    fn page_text_is_stored_kept_and_shown_as_summary() {
        let (_d, mut conn) = setup();
        store(&mut conn, 1, &[bm("https://a.example/", "A", "", None)], 10);
        let id = links_to_check(&conn, false, 100).unwrap()[0].0;

        // Checked by an older version: works, but its text was never read.
        store_check(&conn, id, &result(LinkStatus::Ok, None), 100).unwrap();
        assert_eq!(links_to_check(&conn, false, 101).unwrap().len(), 1, "due to read its text");

        let mut ok = result(LinkStatus::Ok, None);
        ok.page = Some(PageInfo {
            lang: Some("en".into()),
            title: Some("Pasta".into()),
            description: None,
            text: "How to make fresh pasta at home.".into(),
        });
        store_check(&conn, id, &ok, 102).unwrap();
        assert!(links_to_check(&conn, false, 103).unwrap().is_empty());
        let item = list_bookmarks(&conn).unwrap().remove(0);
        assert_eq!(item.summary.as_deref(), Some("How to make fresh pasta at home."));

        // Now behind a sign-in: what was read before is kept.
        ok.page = Some(PageInfo::default());
        store_check(&conn, id, &ok, 104).unwrap();
        let item = list_bookmarks(&conn).unwrap().remove(0);
        assert_eq!(item.summary.as_deref(), Some("How to make fresh pasta at home."));

        // A description wins over the page text.
        ok.page = Some(PageInfo {
            description: Some("Fresh pasta recipes".into()),
            ..PageInfo::default()
        });
        store_check(&conn, id, &ok, 105).unwrap();
        let item = list_bookmarks(&conn).unwrap().remove(0);
        assert_eq!(item.summary.as_deref(), Some("Fresh pasta recipes"));
    }

    /// Version 0.1.0 had a browser extension that saved pages. They stay.
    #[test]
    fn keeps_pages_saved_with_the_former_extension() {
        let (_d, mut conn) = setup();
        conn.execute_batch(
            "INSERT INTO sources (id, browser, profile, path) VALUES (9, 'saved', 'BookmarkMap', 'bookmarkmap:saved');
             INSERT INTO bookmarks (id, url, url_normalized, title, added_at, first_seen_at)
                 VALUES (1, 'https://food.example/', 'food.example', 'Pasta', 5, 5);
             INSERT INTO bookmark_locations (bookmark_id, source_id, folder_path, title, added_at)
                 VALUES (1, 9, '', 'Pasta', 5);
             INSERT INTO pages (bookmark_id, text, read_at, from_tab) VALUES (1, 'Boil water.', 5, 1);",
        )
        .unwrap();

        // They are in no file, so a scan must not take them for gone.
        scan(&mut conn, 200).unwrap();
        assert!(list_bookmarks(&conn).unwrap().iter().any(|b| b.id == 1));
        assert!(watched_files(&conn).unwrap().iter().all(|(id, _)| *id != 9));

        // A link check may only see a sign-in page: the saved text is kept.
        let mut check = result(LinkStatus::Ok, None);
        check.page = Some(PageInfo { text: "Please sign in.".into(), ..PageInfo::default() });
        store_check(&conn, 1, &check, 300).unwrap();
        let text: String = conn.query_row("SELECT text FROM pages WHERE bookmark_id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(text, "Boil water.");
    }

    #[test]
    fn catches_up_only_with_browsers_the_user_wants_read() {
        let (_d, conn) = setup();
        assert!(sources_to_catch_up(&conn).unwrap().is_empty(), "never scanned");
        conn.execute(
            "INSERT INTO sources (id, browser, profile, path, last_scanned_at) VALUES (3, ?1, 'file', 'c', 5)",
            [HTML_FILE],
        )
        .unwrap();
        assert!(sources_to_catch_up(&conn).unwrap().is_empty(), "only a file was imported");

        conn.execute("UPDATE sources SET last_scanned_at = 5 WHERE id = 1", []).unwrap();
        assert_eq!(sources_to_catch_up(&conn).unwrap(), [1, 2], "a browser found since then too");
        conn.execute("UPDATE sources SET enabled = 0 WHERE id = 2", []).unwrap();
        assert_eq!(sources_to_catch_up(&conn).unwrap(), [1]);
        set_watch_browsers(&conn, false).unwrap();
        assert!(sources_to_catch_up(&conn).unwrap().is_empty());
    }

    #[test]
    fn settings_have_defaults_and_can_be_changed() {
        let (_d, conn) = setup();
        let s = settings(&conn).unwrap();
        assert!(!s.archive_lookup && s.watch_browsers && s.recheck_days == 30);
        assert!(s.background_checks && !s.keep_in_tray && s.check_updates);
        set_background_checks(&conn, false).unwrap();
        set_keep_in_tray(&conn, true).unwrap();
        set_check_updates(&conn, false).unwrap();
        let s = settings(&conn).unwrap();
        assert!(!s.background_checks && s.keep_in_tray && !s.check_updates);
        set_watch_browsers(&conn, false).unwrap();
        set_recheck_days(&conn, 0).unwrap();
        let s = settings(&conn).unwrap();
        assert!(!s.watch_browsers);
        assert_eq!(s.recheck_days, 1, "at least one day");

        assert!(!take_show_after_update(&conn).unwrap());
        set_show_after_update(&conn, true).unwrap();
        assert!(take_show_after_update(&conn).unwrap());
        assert!(!take_show_after_update(&conn).unwrap(), "only once");
    }

    #[test]
    fn notices_when_a_working_link_breaks() {
        let (_d, mut conn) = setup();
        store(
            &mut conn,
            1,
            &[
                bm("https://a.example/", "A", "", None),
                bm("https://b.example/", "B", "", None),
                bm("https://c.example/", "C", "", None),
            ],
            10,
        );
        let ids: Vec<i64> = links_to_check(&conn, false, 100).unwrap().into_iter().map(|(id, _)| id).collect();
        let broke_at = |conn: &Connection, id: i64| {
            let b = list_bookmarks(conn).unwrap().into_iter().find(|b| b.id == id).unwrap();
            b.health.unwrap().broke_at
        };

        // Never checked comes first, then the longest ago.
        store_check(&conn, ids[0], &result(LinkStatus::Ok, None), 200).unwrap();
        store_check(&conn, ids[1], &result(LinkStatus::Dead, None), 100).unwrap();
        let later = 200 + RECHECK_AFTER_MS + 1;
        let due = links_due(&conn, later, 10).unwrap();
        assert_eq!(due.iter().map(|l| l.id).collect::<Vec<_>>(), [ids[2], ids[1], ids[0]]);
        assert_eq!(due.iter().map(|l| l.was_working).collect::<Vec<_>>(), [false, false, true]);
        assert_eq!(links_due(&conn, later, 2).unwrap().len(), 2);
        assert_eq!(due_count(&conn, later).unwrap(), 3);
        assert_eq!(due_count(&conn, 300).unwrap(), 2, "the new one, and the working one whose text was never read");

        // Broken from the start: not "stopped working".
        assert_eq!(broke_at(&conn, ids[1]), None);
        assert_eq!(newly_broken(&conn).unwrap(), 0);

        // Worked, now dead: remembered when.
        store_check(&conn, ids[0], &result(LinkStatus::Dead, None), 500).unwrap();
        assert_eq!(broke_at(&conn, ids[0]), Some(500));
        assert_eq!(newly_broken(&conn).unwrap(), 1);
        // Still dead, or unclear: the date stays.
        store_check(&conn, ids[0], &result(LinkStatus::Unknown, None), 600).unwrap();
        store_check(&conn, ids[0], &result(LinkStatus::Parked, None), 700).unwrap();
        assert_eq!(broke_at(&conn, ids[0]), Some(500));

        // Seen by the user: not counted again.
        mark_broken_seen(&conn, 800).unwrap();
        assert_eq!(newly_broken(&conn).unwrap(), 0);

        // Works again: forgotten.
        store_check(&conn, ids[0], &result(LinkStatus::Redirected, None), 900).unwrap();
        assert_eq!(broke_at(&conn, ids[0]), None);
        assert_eq!(web_link(&conn, ids[0]).unwrap().as_deref(), Some("https://a.example/"));
    }

    #[test]
    fn the_user_can_say_that_a_link_works() {
        let (_d, mut conn) = setup();
        store(&mut conn, 1, &[bm("https://shop.example/password", "Shop", "", None)], 10);
        let id = links_to_check(&conn, false, 100).unwrap()[0].0;
        let health = |conn: &Connection| list_bookmarks(conn).unwrap().remove(0).health.unwrap();
        let gone = || result(LinkStatus::SoftDead, Some("https://web.archive.org/x"));

        // Worked, then broke: the user corrects it.
        store_check(&conn, id, &result(LinkStatus::Ok, None), 100).unwrap();
        assert!(!store_check(&conn, id, &gone(), 200).unwrap());
        assert_eq!(newly_broken(&conn).unwrap(), 1);
        set_link_works(&conn, id, true).unwrap();
        set_link_works(&conn, id, true).unwrap(); // twice changes nothing
        let h = health(&conn);
        assert_eq!((h.status.as_str(), h.found_status.as_deref()), ("ok", Some("soft_dead")));
        assert_eq!((h.broke_at, h.archive_url), (None, None));
        assert_eq!(newly_broken(&conn).unwrap(), 0);
        assert!(links_to_check(&conn, false, 201).unwrap().is_empty(), "not due just because no page was read");
        assert!(!links_due(&conn, 200 + RECHECK_AFTER_MS + 1, 10).unwrap()[0].was_working, "no second look needed");

        // Later checks don't overrule it, whatever they find.
        for status in [LinkStatus::SoftDead, LinkStatus::Dead, LinkStatus::Unknown] {
            assert!(store_check(&conn, id, &result(status, None), 300).unwrap());
            let h = health(&conn);
            assert_eq!((h.status.as_str(), h.found_status.as_deref()), ("ok", Some(status.as_str())));
        }
        assert_eq!(newly_broken(&conn).unwrap(), 0);

        // Taken back: the latest check counts again.
        store_check(&conn, id, &gone(), 400).unwrap();
        set_link_works(&conn, id, false).unwrap();
        let h = health(&conn);
        assert_eq!((h.status.as_str(), h.found_status, h.broke_at), ("soft_dead", None, Some(200)));

        // Once a check agrees, its own result shows; the correction stays for later.
        set_link_works(&conn, id, true).unwrap();
        assert!(!store_check(&conn, id, &result(LinkStatus::Redirected, None), 500).unwrap());
        let h = health(&conn);
        assert_eq!((h.status.as_str(), h.found_status), ("redirected", None));
        assert!(store_check(&conn, id, &gone(), 600).unwrap());
        assert_eq!((health(&conn).status.as_str(), newly_broken(&conn).unwrap()), ("ok", 0));
    }

    #[test]
    fn only_broken_links_can_be_corrected() {
        let (_d, mut conn) = setup();
        store(&mut conn, 1, &[bm("https://a.example/", "A", "", None)], 10);
        let id = links_to_check(&conn, false, 100).unwrap()[0].0;
        set_link_works(&conn, id, true).unwrap(); // never checked
        assert!(list_bookmarks(&conn).unwrap()[0].health.is_none());
        store_check(&conn, id, &result(LinkStatus::Unknown, None), 100).unwrap();
        set_link_works(&conn, id, true).unwrap();
        assert_eq!(list_bookmarks(&conn).unwrap()[0].health.as_ref().unwrap().status, "unknown");
    }

    #[test]
    fn link_checks_are_stored_and_due_again_after_30_days() {
        let (_d, mut conn) = setup();
        store(
            &mut conn,
            1,
            &[
                bm("https://a.example/", "A", "", None),
                bm("ftp://files.example/x", "F", "", None),
            ],
            10,
        );
        let due = links_to_check(&conn, false, 1_000).unwrap();
        assert_eq!(due.len(), 1, "only web links are checked");
        let id = due[0].0;

        let now = 1_000;
        store_check(&conn, id, &result(LinkStatus::Dead, Some("https://web.archive.org/x")), now).unwrap();
        assert!(links_to_check(&conn, false, now + 1).unwrap().is_empty());
        assert_eq!(links_to_check(&conn, true, now + 1).unwrap().len(), 1);
        assert_eq!(links_to_check(&conn, false, now + RECHECK_AFTER_MS + 1).unwrap().len(), 1);
        // A shorter recheck interval makes links due sooner.
        assert!(links_to_check(&conn, false, now + 7 * DAY_MS + 1).unwrap().is_empty());
        set_recheck_days(&conn, 7).unwrap();
        assert_eq!(links_to_check(&conn, false, now + 7 * DAY_MS + 1).unwrap().len(), 1);
        set_recheck_days(&conn, 30).unwrap();

        // A later check without archive lookup keeps the archive copy found before.
        store_check(&conn, id, &result(LinkStatus::Dead, None), now + 5).unwrap();
        let item = list_bookmarks(&conn).unwrap().into_iter().find(|b| b.id == id).unwrap();
        let health = item.health.unwrap();
        assert_eq!(health.status, "dead");
        assert_eq!(health.archive_url.as_deref(), Some("https://web.archive.org/x"));

        // Once the link works again the archive copy is dropped.
        store_check(&conn, id, &result(LinkStatus::Ok, None), now + 6).unwrap();
        let item = list_bookmarks(&conn).unwrap().into_iter().find(|b| b.id == id).unwrap();
        assert_eq!(item.health.unwrap().archive_url, None);
    }

    #[test]
    fn archive_lookup_is_off_until_switched_on() {
        let (_d, conn) = setup();
        assert!(!settings(&conn).unwrap().archive_lookup);
        set_archive_lookup(&conn, true).unwrap();
        assert!(settings(&conn).unwrap().archive_lookup);
    }

    /// Scans the real browsers on this computer into a throwaway database and
    /// prints counts only (no URLs or titles). Run with:
    /// `cargo test scan_this_computer -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn scan_this_computer() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = db::open(&dir.path().join("t.db")).unwrap();
        let started = std::time::Instant::now();
        let report = scan(&mut conn, 1).unwrap();
        let took = started.elapsed();
        for s in list_sources(&conn).unwrap() {
            let r = report.sources.iter().find(|r| r.source_id == s.id).unwrap();
            println!(
                "{:<22} stored {:>6}  skipped {:>4}  {}",
                s.browser_label,
                r.stored,
                r.skipped,
                r.error.as_deref().unwrap_or("ok")
            );
        }
        let items = list_bookmarks(&conn).unwrap();
        let multi = items.iter().filter(|b| b.locations.len() > 1).count();
        let dated = items.iter().filter(|b| b.added_at.is_some()).count();
        println!(
            "unique bookmarks {}, in several places {}, with date {}, scan took {:?}",
            items.len(),
            multi,
            dated,
            took
        );
    }

    #[test]
    fn importing_a_non_bookmark_file_fails_cleanly() {
        let (dir, mut conn) = setup();
        let file = dir.path().join("notes.html");
        std::fs::write(&file, "<html><body>hello</body></html>").unwrap();
        assert!(matches!(import_file(&mut conn, &file, 10), Err(LibraryError::Read(_))));
        assert_eq!(list_sources(&conn).unwrap().len(), 2, "no source was added");
    }
}
