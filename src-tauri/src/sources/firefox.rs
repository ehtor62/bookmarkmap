//! Firefox and its forks (Waterfox, LibreWolf, Zen, Floorp).
//!
//! Bookmarks live in the `places.sqlite` database of each profile. Firefox
//! locks that file while it runs, so we read a temporary copy (plus its
//! write-ahead log, which holds the most recent changes).

use std::collections::HashMap;
use std::path::Path;

use rusqlite::Connection;

use super::{subdirs, DiscoveredSource, RawBookmark};

const TYPE_BOOKMARK: i64 = 1;
const TYPE_FOLDER: i64 = 2;

const ROOT_GUID: &str = "root________";
/// Tags are stored as folders, but they are labels, not places.
const TAGS_GUID: &str = "tags________";

fn root_label(guid: &str) -> Option<&'static str> {
    match guid {
        "menu________" => Some("Bookmarks Menu"),
        "toolbar_____" => Some("Bookmarks Toolbar"),
        "unfiled_____" => Some("Other Bookmarks"),
        "mobile______" => Some("Mobile Bookmarks"),
        _ => None,
    }
}

pub fn read(path: &Path) -> Result<Vec<RawBookmark>, String> {
    let dir = tempfile::tempdir().map_err(|e| format!("Could not create a temporary folder: {e}"))?;
    let copy = dir.path().join("places.sqlite");
    std::fs::copy(path, &copy)
        .map_err(|e| format!("Could not copy the Firefox bookmark database: {e}"))?;

    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    let wal = Path::new(&wal);
    if wal.is_file() {
        // Best effort: without it we only miss the very latest changes.
        let _ = std::fs::copy(wal, dir.path().join("places.sqlite-wal"));
    }

    let conn = Connection::open(&copy)
        .map_err(|e| format!("Could not open the Firefox bookmark database: {e}"))?;
    read_from(&conn).map_err(|e| format!("Could not read the Firefox bookmark database: {e}"))
}

struct Folder {
    parent: i64,
    title: String,
    guid: String,
}

pub fn read_from(conn: &Connection) -> rusqlite::Result<Vec<RawBookmark>> {
    let mut stmt = conn.prepare(
        "SELECT b.id, b.type, b.parent, COALESCE(b.title, ''), b.dateAdded, COALESCE(b.guid, ''), p.url
         FROM moz_bookmarks b
         LEFT JOIN moz_places p ON p.id = b.fk",
    )?;
    let mut folders: HashMap<i64, Folder> = HashMap::new();
    let mut items = Vec::new();
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let kind: i64 = row.get(1)?;
        let parent: i64 = row.get(2)?;
        let title: String = row.get(3)?;
        let added: Option<i64> = row.get(4)?;
        let guid: String = row.get(5)?;
        let url: Option<String> = row.get(6)?;
        match kind {
            TYPE_FOLDER => {
                folders.insert(id, Folder { parent, title, guid });
            }
            TYPE_BOOKMARK => {
                if let Some(url) = url {
                    // dateAdded is microseconds since 1970.
                    let added_at = added.filter(|&t| t > 0).map(|t| t / 1000);
                    items.push((parent, title, url, added_at));
                }
            }
            _ => {}
        }
    }

    let mut cache = HashMap::new();
    let mut out = Vec::with_capacity(items.len());
    for (parent, title, url, added_at) in items {
        if let Some(folder_path) = folder_path(parent, &folders, &mut cache) {
            out.push(RawBookmark {
                url,
                title: title.trim().to_string(),
                folder_path,
                added_at,
            });
        }
    }
    Ok(out)
}

/// The folder path of a folder, or `None` if it is inside the tags folder
/// (or not connected to the bookmark tree).
fn folder_path(
    id: i64,
    folders: &HashMap<i64, Folder>,
    cache: &mut HashMap<i64, Option<String>>,
) -> Option<String> {
    if let Some(known) = cache.get(&id) {
        return known.clone();
    }
    let mut names = Vec::new();
    let mut current = id;
    let result = loop {
        let Some(folder) = folders.get(&current) else {
            break None;
        };
        match folder.guid.as_str() {
            ROOT_GUID => break Some(()),
            TAGS_GUID => break None,
            guid => names.push(
                root_label(guid)
                    .map(str::to_string)
                    .unwrap_or_else(|| folder.title.trim().to_string()),
            ),
        }
        current = folder.parent;
        if names.len() > 200 {
            break None; // a loop in the folder tree; ignore
        }
    };
    let path = result.map(|()| {
        names.reverse();
        names.join("/")
    });
    cache.insert(id, path.clone());
    path
}

/// Adds every profile with a `places.sqlite` under a Firefox-family folder.
/// Windows and macOS keep profiles in a `Profiles` subfolder; Linux keeps
/// them directly in the browser folder.
pub fn discover_profiles(browser: &'static str, root: &Path, out: &mut Vec<DiscoveredSource>) {
    for dir in [root.join("Profiles"), root.to_path_buf()] {
        for profile in subdirs(&dir) {
            let file = profile.join("places.sqlite");
            if !file.is_file() {
                continue;
            }
            // Folder names look like "a1b2c3d4.default-release".
            let folder = profile.file_name().unwrap_or_default().to_string_lossy().to_string();
            let name = folder
                .split_once('.')
                .map(|(_, n)| n.to_string())
                .filter(|n| !n.is_empty())
                .unwrap_or(folder);
            out.push(DiscoveredSource {
                browser,
                profile: name,
                path: file,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE moz_places (id INTEGER PRIMARY KEY, url TEXT);
             CREATE TABLE moz_bookmarks (id INTEGER PRIMARY KEY, type INTEGER, fk INTEGER,
                 parent INTEGER, title TEXT, dateAdded INTEGER, guid TEXT);
             INSERT INTO moz_places VALUES (1, 'https://mozilla.org/'), (2, 'https://tagged.example/'),
                 (3, 'https://deep.example/');
             INSERT INTO moz_bookmarks VALUES
                 (1, 2, NULL, 0, '',        0, 'root________'),
                 (2, 2, NULL, 1, 'menu',    0, 'menu________'),
                 (3, 2, NULL, 1, 'toolbar', 0, 'toolbar_____'),
                 (4, 2, NULL, 1, 'tags',    0, 'tags________'),
                 (5, 2, NULL, 3, 'Dev',     0, 'devfolder000'),
                 (6, 2, NULL, 4, 'rust',    0, 'tagrust00000'),
                 (10, 1, 1, 2, 'Mozilla', 1600000000000000, 'bm1'),
                 (11, 1, 2, 6, 'Tagged',  1600000000000000, 'bm2'),
                 (12, 1, 3, 5, NULL,      0,                'bm3'),
                 (13, 3, NULL, 2, NULL,   0,                'sep');",
        )
        .unwrap();
        conn
    }

    #[test]
    fn reads_bookmarks_with_folder_paths() {
        let items = read_from(&sample_db()).unwrap();
        assert_eq!(items.len(), 2, "tag entries and separators are skipped");

        let mozilla = items.iter().find(|b| b.title == "Mozilla").unwrap();
        assert_eq!(mozilla.folder_path, "Bookmarks Menu");
        assert_eq!(mozilla.added_at, Some(1_600_000_000_000));

        let deep = items.iter().find(|b| b.url == "https://deep.example/").unwrap();
        assert_eq!(deep.folder_path, "Bookmarks Toolbar/Dev");
        assert_eq!(deep.title, "");
        assert_eq!(deep.added_at, None);
    }
}
