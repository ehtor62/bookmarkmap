//! Reading what the writing AI needs, and keeping what it wrote.

use rusqlite::{params, Connection, OptionalExtension};

use crate::linkcheck::page::strip_clutter;

pub struct TopicInput {
    pub id: i64,
    pub keywords: Vec<String>,
    /// Titles of the bookmarks nearest the topic's middle: the most typical.
    pub titles: Vec<String>,
}

/// Topics without an AI name yet.
pub fn topics_to_name(conn: &Connection, titles: usize) -> rusqlite::Result<Vec<TopicInput>> {
    let ids: Vec<(i64, String)> = {
        let mut stmt = conn.prepare("SELECT id, keywords FROM topics WHERE ai_name IS NULL ORDER BY id")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut stmt = conn.prepare(
        "SELECT COALESCE(NULLIF(b.title, ''), p.title, b.url) FROM topic_members m
         JOIN topics t ON t.id = m.topic_id
         JOIN bookmarks b ON b.id = m.bookmark_id
         LEFT JOIN pages p ON p.bookmark_id = b.id
         WHERE m.topic_id = ?1 AND b.removed_at IS NULL
         ORDER BY (m.x - t.x) * (m.x - t.x) + (m.y - t.y) * (m.y - t.y)
         LIMIT ?2",
    )?;
    let mut out = Vec::new();
    for (id, keywords) in ids {
        let titles = stmt.query_map(params![id, titles as i64], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        out.push(TopicInput { id, keywords: serde_json::from_str(&keywords).unwrap_or_default(), titles });
    }
    Ok(out)
}

/// Themes without an AI name yet, with the names of their topics.
pub fn themes_to_name(conn: &Connection) -> rusqlite::Result<Vec<(i64, Vec<String>)>> {
    let ids: Vec<i64> = {
        let mut stmt = conn.prepare("SELECT id FROM themes WHERE ai_name IS NULL ORDER BY id")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    // Largest topics first: they say most about the theme.
    let mut stmt = conn.prepare(
        "SELECT COALESCE(t.ai_name, t.name) FROM topics t
         LEFT JOIN topic_members m ON m.topic_id = t.id
         WHERE t.theme_id = ?1 GROUP BY t.id ORDER BY COUNT(m.bookmark_id) DESC, t.id",
    )?;
    let mut out = Vec::new();
    for id in ids {
        let names = stmt.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        out.push((id, names));
    }
    Ok(out)
}

pub fn set_topic_name(conn: &Connection, id: i64, name: &str) -> rusqlite::Result<()> {
    conn.execute("UPDATE topics SET ai_name = ?1 WHERE id = ?2", params![name, id]).map(|_| ())
}

pub fn set_theme_name(conn: &Connection, id: i64, name: &str) -> rusqlite::Result<()> {
    conn.execute("UPDATE themes SET ai_name = ?1 WHERE id = ?2", params![name, id]).map(|_| ())
}

/// A name written before from the same input.
pub fn cached_name(conn: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT name FROM ai_names WHERE input_hash = ?1", [key], |r| r.get(0)).optional()
}

pub fn remember_name(conn: &Connection, key: &str, name: &str, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO ai_names (input_hash, name, made_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(input_hash) DO UPDATE SET name = excluded.name, made_at = excluded.made_at",
        params![key, name, now],
    )
    .map(|_| ())
}

/// Topics named so far, of all.
pub fn named_count(conn: &Connection) -> rusqlite::Result<(i64, i64)> {
    conn.query_row("SELECT COUNT(ai_name), COUNT(*) FROM topics", [], |r| Ok((r.get(0)?, r.get(1)?)))
}

/// What a bookmark's summary is written from: title, description, page text.
pub fn summary_input(conn: &Connection, id: i64) -> rusqlite::Result<Option<(String, Option<String>, String)>> {
    conn.query_row(
        "SELECT COALESCE(NULLIF(b.title, ''), p.title, b.url), p.description, COALESCE(p.text, '')
         FROM bookmarks b LEFT JOIN pages p ON p.bookmark_id = b.id WHERE b.id = ?1",
        [id],
        |r| {
            let description: Option<String> = r.get(1)?;
            Ok((
                r.get(0)?,
                description.map(|d| strip_clutter(&d)),
                strip_clutter(&r.get::<_, String>(2)?),
            ))
        },
    )
    .optional()
}

/// The summary written before, if it was made from the same input.
pub fn cached_summary(conn: &Connection, id: i64, key: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT text FROM ai_summaries WHERE bookmark_id = ?1 AND input_hash = ?2",
        params![id, key],
        |r| r.get(0),
    )
    .optional()
}

pub fn save_summary(conn: &Connection, id: i64, key: &str, text: &str, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO ai_summaries (bookmark_id, input_hash, text, made_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(bookmark_id) DO UPDATE SET input_hash = excluded.input_hash, text = excluded.text,
             made_at = excluded.made_at",
        params![id, key, text, now],
    )
    .map(|_| ())
}

/// Back to the keyword names, when the model is removed.
pub fn forget_all(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "UPDATE topics SET ai_name = NULL; UPDATE themes SET ai_name = NULL;
         DELETE FROM ai_names; DELETE FROM ai_summaries;",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    fn setup() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let conn = db::open(&dir.path().join("test.db")).unwrap();
        conn.execute_batch(
            "INSERT INTO themes (id, name, keywords) VALUES (1, 'food · garden', '[\"food\"]');
             INSERT INTO topics (id, theme_id, name, keywords, centre, x, y, r)
                 VALUES (1, 1, 'pasta · sauce', '[\"pasta\",\"sauce\"]', x'', 0, 0, 10);
             INSERT INTO bookmarks (id, url, url_normalized, title, first_seen_at) VALUES
                 (1, 'https://a.example/', 'a', 'Far away', 1),
                 (2, 'https://b.example/', 'b', 'Right in the middle', 1),
                 (3, 'https://c.example/', 'c', '', 1);
             INSERT INTO pages (bookmark_id, title, text, read_at) VALUES (3, 'Title from the page', '', 1);
             INSERT INTO topic_members (bookmark_id, topic_id, grouped, placed_at, x, y) VALUES
                 (1, 1, 1, 1, 9, 9), (2, 1, 1, 1, 0, 1), (3, 1, 1, 1, 3, 3);",
        )
        .unwrap();
        (dir, conn)
    }

    #[test]
    fn finds_what_to_name_and_keeps_the_names() {
        let (_d, conn) = setup();
        let todo = topics_to_name(&conn, 8).unwrap();
        assert_eq!(todo.len(), 1);
        assert_eq!(todo[0].keywords, ["pasta", "sauce"]);
        assert_eq!(todo[0].titles, ["Right in the middle", "Title from the page", "Far away"], "nearest the middle first");

        set_topic_name(&conn, 1, "Pasta recipes").unwrap();
        assert!(topics_to_name(&conn, 8).unwrap().is_empty());
        assert_eq!(named_count(&conn).unwrap(), (1, 1));
        assert_eq!(themes_to_name(&conn).unwrap(), [(1, vec!["Pasta recipes".to_string()])]);
        set_theme_name(&conn, 1, "Food").unwrap();

        // Everything that shows names shows the AI's.
        let themes = crate::topics::store::themes(&conn).unwrap();
        assert_eq!((themes[0].name.as_str(), themes[0].topics[0].name.as_str()), ("Food", "Pasta recipes"));

        remember_name(&conn, "key", "Pasta recipes", 5).unwrap();
        assert_eq!(cached_name(&conn, "key").unwrap().as_deref(), Some("Pasta recipes"));
        save_summary(&conn, 2, "k1", "A summary.", 5).unwrap();
        assert_eq!(cached_summary(&conn, 2, "k1").unwrap().as_deref(), Some("A summary."));
        assert_eq!(cached_summary(&conn, 2, "k2").unwrap(), None, "made from other text: written again");

        forget_all(&conn).unwrap();
        let themes = crate::topics::store::themes(&conn).unwrap();
        assert_eq!(themes[0].topics[0].name, "pasta · sauce", "back to the keyword name");
        assert_eq!(cached_name(&conn, "key").unwrap(), None);
    }
}
