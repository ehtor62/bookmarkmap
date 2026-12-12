//! Reading the material for the AI model and saving its results.

use std::collections::HashMap;

use rusqlite::{params, Connection};

use super::embed::DIMENSIONS;
use super::text::{input_hash, input_text, Material};

/// Every current bookmark with what is known about it.
pub fn materials(conn: &Connection) -> rusqlite::Result<Vec<Material>> {
    let mut folders: HashMap<i64, Vec<String>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT l.bookmark_id, l.folder_path
             FROM bookmark_locations l JOIN sources s ON s.id = l.source_id
             WHERE s.enabled = 1
             ORDER BY l.bookmark_id, l.source_id, l.folder_path",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            folders.entry(r.get(0)?).or_default().push(r.get(1)?);
        }
    }
    let mut stmt = conn.prepare(
        "SELECT b.id, b.url, COALESCE(b.title, ''), p.title, p.description, COALESCE(p.text, '')
         FROM bookmarks b LEFT JOIN pages p ON p.bookmark_id = b.id
         WHERE b.removed_at IS NULL
         ORDER BY b.id",
    )?;
    let rows = stmt.query_map([], |r| {
        let id: i64 = r.get(0)?;
        Ok(Material {
            id,
            url: r.get(1)?,
            title: r.get(2)?,
            folders: Vec::new(),
            page_title: r.get(3)?,
            description: r.get(4)?,
            page_text: r.get(5)?,
        })
    })?;
    let mut items = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    for m in &mut items {
        m.folders = folders.remove(&m.id).unwrap_or_default();
    }
    Ok(items)
}

/// A bookmark whose fingerprint is missing or out of date.
pub struct Pending {
    pub id: i64,
    pub text: String,
    pub hash: String,
}

/// What needs (re)computing, plus how many bookmarks are up to date.
pub fn pending(conn: &Connection, model: &str) -> rusqlite::Result<(Vec<Pending>, usize)> {
    let mut done: HashMap<i64, String> = HashMap::new();
    {
        let mut stmt = conn.prepare("SELECT bookmark_id, input_hash FROM embeddings WHERE model = ?1")?;
        let mut rows = stmt.query([model])?;
        while let Some(r) = rows.next()? {
            done.insert(r.get(0)?, r.get(1)?);
        }
    }
    let mut todo = Vec::new();
    let mut up_to_date = 0;
    for m in materials(conn)? {
        let text = input_text(&m);
        let hash = input_hash(&text);
        if done.get(&m.id) == Some(&hash) {
            up_to_date += 1;
        } else {
            todo.push(Pending { id: m.id, text, hash });
        }
    }
    Ok((todo, up_to_date))
}

pub fn save(
    conn: &mut Connection,
    model: &str,
    results: &[(&Pending, Vec<f32>)],
    now: i64,
) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    {
        let mut stmt = tx.prepare(
            "INSERT INTO embeddings (bookmark_id, model, input_hash, vector, made_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(bookmark_id) DO UPDATE SET
                 model = excluded.model, input_hash = excluded.input_hash,
                 vector = excluded.vector, made_at = excluded.made_at",
        )?;
        for (item, vector) in results {
            let bytes: Vec<u8> = vector.iter().flat_map(|v| v.to_le_bytes()).collect();
            // The bookmark may have been removed by a scan meanwhile.
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM bookmarks WHERE id = ?1)",
                [item.id],
                |r| r.get(0),
            )?;
            if exists {
                stmt.execute(params![item.id, model, item.hash, bytes, now])?;
            }
        }
    }
    tx.commit()
}

/// All fingerprints of current bookmarks.
pub fn vectors(conn: &Connection, model: &str) -> rusqlite::Result<Vec<(i64, Vec<f32>)>> {
    let mut stmt = conn.prepare(
        "SELECT e.bookmark_id, e.vector FROM embeddings e JOIN bookmarks b ON b.id = e.bookmark_id
         WHERE e.model = ?1 AND b.removed_at IS NULL",
    )?;
    let rows = stmt.query_map([model], |r| {
        let bytes: Vec<u8> = r.get(1)?;
        let vector: Vec<f32> = bytes
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        Ok((r.get(0)?, vector))
    })?;
    Ok(rows
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .filter(|(_, v)| v.len() == DIMENSIONS)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&dir.path().join("t.db")).unwrap();
        conn.execute_batch(
            "INSERT INTO sources (id, browser, profile, path, enabled) VALUES (1, 'chrome', 'P', 'x', 1);
             INSERT INTO bookmarks (id, url, url_normalized, title, first_seen_at)
                 VALUES (1, 'https://a.example/pasta', 'a', 'Pasta', 0),
                        (2, 'https://b.example/', 'b', 'B', 0);
             INSERT INTO bookmark_locations (bookmark_id, source_id, folder_path)
                 VALUES (1, 1, 'Bookmarks bar/Cooking');",
        )
        .unwrap();
        (dir, conn)
    }

    #[test]
    fn only_new_or_changed_bookmarks_are_pending() {
        let (_d, mut conn) = setup();
        let (todo, done) = pending(&conn, "m").unwrap();
        assert_eq!((todo.len(), done), (2, 0));
        assert!(todo[0].text.contains("Cooking"), "folder names are hints");

        let unit = |i: usize| (0..DIMENSIONS).map(|d| if d == i { 1.0 } else { 0.0 }).collect::<Vec<f32>>();
        let results: Vec<_> = todo.iter().enumerate().map(|(i, p)| (p, unit(i))).collect();
        save(&mut conn, "m", &results, 5).unwrap();
        assert_eq!(pending(&conn, "m").unwrap().1, 2);

        let stored = vectors(&conn, "m").unwrap();
        assert_eq!(stored.len(), 2);
        assert_eq!(stored.iter().find(|(id, _)| *id == 1).unwrap().1, unit(0));

        // A changed title, or a different model, makes it pending again.
        conn.execute("UPDATE bookmarks SET title = 'Fresh pasta' WHERE id = 1", []).unwrap();
        let (todo, done) = pending(&conn, "m").unwrap();
        assert_eq!((todo.len(), done), (1, 1));
        assert_eq!(pending(&conn, "other model").unwrap().0.len(), 2);
    }
}
