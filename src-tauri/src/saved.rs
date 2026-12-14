//! Pages saved with the BookmarkMap browser extension.
//!
//! They form one source of their own ("Saved with the extension") that lives
//! only in BookmarkMap's database: the browsers' bookmarks are never changed.
//! The text of the open tab comes along, so even pages behind a sign-in are
//! understood by what they say.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::library::refresh_bookmarks;
use crate::linkcheck::page::{language_code, shorten, strip_clutter, MAX_TEXT_CHARS};
use crate::normalize;
use crate::sources::{browser_label, HTML_FILE, SAVED, SAVED_PATH};

/// What the extension sends when the user saves the open tab or a link.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Page {
    pub url: String,
    pub title: String,
    pub description: Option<String>,
    /// `lang` of the page, e.g. "de-DE".
    pub lang: Option<String>,
    /// The visible text of the tab; empty when a link was saved.
    pub text: String,
}

/// What BookmarkMap knows about a link, for the extension's popup.
#[derive(Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Lookup {
    /// It is somewhere in BookmarkMap (a browser, a file, or saved).
    pub known: bool,
    /// It is among the pages saved with the extension.
    pub saved: bool,
    /// The earliest date it was bookmarked, unix ms.
    pub added_at: Option<i64>,
    /// Where it is bookmarked, e.g. "Google Chrome: Bookmarks bar/Recipes".
    pub places: Vec<String>,
    /// The name of the topic it is in.
    pub topic: Option<String>,
    /// The latest link check: ok, redirected, soft_dead, parked, dead, unknown.
    pub health: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("Only web pages (http and https) can be saved.")]
    NotAWebPage,
}

fn web_key(url: &str) -> Result<String, SaveError> {
    let lower = url.trim().to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(SaveError::NotAWebPage);
    }
    normalize::key(url).ok_or(SaveError::NotAWebPage)
}

/// The one source holding saved pages; made on first use.
fn saved_source(conn: &Connection) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT INTO sources (browser, profile, path) VALUES (?1, ?2, ?3) ON CONFLICT(path) DO NOTHING",
        params![SAVED, "BookmarkMap", SAVED_PATH],
    )?;
    conn.query_row("SELECT id FROM sources WHERE path = ?1", [SAVED_PATH], |r| r.get(0))
}

/// Saves a page. Saving it again updates its title and text. Returns whether
/// the link is new to BookmarkMap.
pub fn save(conn: &mut Connection, page: &Page, now: i64) -> Result<bool, SaveError> {
    let key = web_key(&page.url)?;
    let title = page.title.trim();
    let tx = conn.transaction()?;
    let source = saved_source(&tx)?;
    let added = tx.execute(
        "INSERT INTO bookmarks (url, url_normalized, title, added_at, first_seen_at)
         VALUES (?1, ?2, ?3, ?4, ?4) ON CONFLICT(url_normalized) DO NOTHING",
        params![page.url.trim(), key, title, now],
    )? > 0;
    let id: i64 = tx.query_row("SELECT id FROM bookmarks WHERE url_normalized = ?1", [&key], |r| r.get(0))?;
    // Saving again keeps the first date.
    tx.execute(
        "INSERT INTO bookmark_locations (bookmark_id, source_id, folder_path, title, added_at)
         VALUES (?1, ?2, '', ?3, ?4)
         ON CONFLICT(bookmark_id, source_id, folder_path) DO UPDATE SET title = excluded.title",
        params![id, source, title, now],
    )?;

    let text = shorten(&strip_clutter(&page.text), MAX_TEXT_CHARS);
    let description = page
        .description
        .as_deref()
        .map(|d| shorten(&strip_clutter(d), 500))
        .filter(|d| !d.is_empty());
    if !text.is_empty() || description.is_some() {
        tx.execute(
            "INSERT INTO pages (bookmark_id, lang, title, description, text, read_at, from_tab)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1)
             ON CONFLICT(bookmark_id) DO UPDATE SET
                 lang = COALESCE(excluded.lang, pages.lang),
                 title = excluded.title,
                 description = COALESCE(excluded.description, pages.description),
                 text = CASE WHEN excluded.text = '' THEN pages.text ELSE excluded.text END,
                 read_at = excluded.read_at,
                 from_tab = 1",
            params![
                id,
                page.lang.as_deref().and_then(language_code),
                Some(title).filter(|t| !t.is_empty()),
                description,
                text,
                now
            ],
        )?;
    }
    refresh_bookmarks(&tx, now)?;
    tx.commit()?;
    Ok(added)
}

/// Takes a page out of the saved pages. It stays in BookmarkMap if a browser
/// or an imported file has it too.
pub fn remove(conn: &mut Connection, url: &str, now: i64) -> Result<(), SaveError> {
    let key = web_key(url)?;
    let tx = conn.transaction()?;
    tx.execute(
        "DELETE FROM bookmark_locations
         WHERE source_id IN (SELECT id FROM sources WHERE path = ?1)
           AND bookmark_id IN (SELECT id FROM bookmarks WHERE url_normalized = ?2)",
        params![SAVED_PATH, key],
    )?;
    refresh_bookmarks(&tx, now)?;
    tx.commit()?;
    Ok(())
}

/// What BookmarkMap knows about a link.
pub fn lookup(conn: &Connection, url: &str) -> Result<Lookup, SaveError> {
    let Ok(key) = web_key(url) else { return Ok(Lookup::default()) };
    let found: Option<(i64, Option<i64>)> = conn
        .query_row(
            "SELECT id, added_at FROM bookmarks WHERE url_normalized = ?1 AND removed_at IS NULL",
            [&key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((id, added_at)) = found else { return Ok(Lookup::default()) };

    let mut stmt = conn.prepare(
        "SELECT s.browser, s.profile, l.folder_path FROM bookmark_locations l
         JOIN sources s ON s.id = l.source_id
         WHERE l.bookmark_id = ?1 AND s.enabled = 1
         ORDER BY s.browser = ?2 DESC, s.id, l.folder_path",
    )?;
    let mut saved = false;
    let mut places = Vec::new();
    let rows = stmt.query_map(params![id, SAVED], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
    })?;
    for row in rows {
        let (browser, profile, folder) = row?;
        if browser == SAVED {
            saved = true;
            places.push(browser_label(SAVED).to_string());
            continue;
        }
        let name = if browser == HTML_FILE { profile } else { browser_label(&browser).to_string() };
        places.push(if folder.is_empty() { name } else { format!("{name}: {folder}") });
    }
    places.dedup();

    let topic = conn
        .query_row(
            "SELECT COALESCE(t.ai_name, t.name) FROM topic_members m JOIN topics t ON t.id = m.topic_id WHERE m.bookmark_id = ?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    let health = conn
        .query_row("SELECT status FROM link_checks WHERE bookmark_id = ?1", [id], |r| r.get(0))
        .optional()?;
    Ok(Lookup { known: true, saved, added_at, places, topic, health })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::library;
    use crate::linkcheck::classify::LinkStatus;
    use crate::linkcheck::page::PageInfo;
    use crate::linkcheck::CheckResult;

    fn setup() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let conn = db::open(&dir.path().join("test.db")).unwrap();
        (dir, conn)
    }

    fn page(url: &str, text: &str) -> Page {
        Page {
            url: url.into(),
            title: "Pasta sauce".into(),
            description: Some("How to make it".into()),
            lang: Some("en-GB".into()),
            text: text.into(),
        }
    }

    #[test]
    fn saves_looks_up_and_removes_a_page() {
        let (_d, mut conn) = setup();
        assert_eq!(lookup(&conn, "https://food.example/pasta").unwrap(), Lookup::default());

        assert!(save(&mut conn, &page("https://food.example/pasta", "Skip to content\nBoil water."), 100).unwrap());
        assert!(!save(&mut conn, &page("https://food.example/pasta#top", ""), 200).unwrap(), "same link");

        let found = lookup(&conn, "https://FOOD.example/pasta").unwrap();
        assert!(found.known && found.saved);
        assert_eq!(found.added_at, Some(100), "saving again keeps the first date");
        assert_eq!(found.places, ["Saved with the extension"]);

        let (text, lang, from_tab): (String, String, i64) = conn
            .query_row("SELECT text, lang, from_tab FROM pages", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        assert_eq!(text, "Boil water.", "clutter is left out; saving without text keeps it");
        assert_eq!((lang.as_str(), from_tab), ("en", 1));

        remove(&mut conn, "https://food.example/pasta", 300).unwrap();
        assert!(!lookup(&conn, "https://food.example/pasta").unwrap().known);
    }

    #[test]
    fn only_web_pages_can_be_saved() {
        let (_d, mut conn) = setup();
        for url in ["chrome://settings", "about:blank", "file:///C:/x.html", "not a link"] {
            assert!(matches!(save(&mut conn, &page(url, ""), 1), Err(SaveError::NotAWebPage)), "{url}");
        }
    }

    #[test]
    fn a_page_bookmarked_in_a_browser_too_shows_both_and_stays_when_removed() {
        let (_d, mut conn) = setup();
        save(&mut conn, &page("https://food.example/pasta", "Boil water."), 100).unwrap();
        conn.execute("INSERT INTO sources (browser, profile, path) VALUES ('chrome', 'Default', 'C:/B')", [])
            .unwrap();
        let chrome: i64 = conn.query_row("SELECT id FROM sources WHERE browser = 'chrome'", [], |r| r.get(0)).unwrap();
        let bookmark: i64 = conn.query_row("SELECT id FROM bookmarks", [], |r| r.get(0)).unwrap();
        conn.execute(
            "INSERT INTO bookmark_locations (bookmark_id, source_id, folder_path, added_at) VALUES (?1, ?2, 'Recipes', 50)",
            params![bookmark, chrome],
        )
        .unwrap();

        let found = lookup(&conn, "https://food.example/pasta").unwrap();
        assert_eq!(found.places, ["Saved with the extension", "Google Chrome: Recipes"]);
        remove(&mut conn, "https://food.example/pasta", 300).unwrap();
        let found = lookup(&conn, "https://food.example/pasta").unwrap();
        assert!(found.known && !found.saved);
    }

    #[test]
    fn scans_and_link_checks_leave_saved_pages_alone() {
        let (_d, mut conn) = setup();
        save(&mut conn, &page("https://food.example/pasta", "Boil water."), 100).unwrap();

        // A scan reads only real files, and a missing file doesn't remove the saved pages.
        library::scan(&mut conn, 200).unwrap();
        assert!(lookup(&conn, "https://food.example/pasta").unwrap().saved);

        // A later link check reading the page again keeps the text from the tab.
        let id: i64 = conn.query_row("SELECT id FROM bookmarks", [], |r| r.get(0)).unwrap();
        let check = CheckResult {
            status: LinkStatus::Ok,
            http_status: Some(200),
            final_url: None,
            reason: None,
            rescued_url: None,
            archive_url: None,
            page: Some(PageInfo {
                lang: None,
                title: Some("Sign in".into()),
                description: None,
                text: "Please sign in to continue.".into(),
            }),
        };
        library::store_check(&conn, id, &check, 300).unwrap();
        let text: String = conn.query_row("SELECT text FROM pages", [], |r| r.get(0)).unwrap();
        assert_eq!(text, "Boil water.");
    }
}
