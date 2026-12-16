//! The user's own new folder structure.
//!
//! The AI proposes folders (one per theme with one per topic inside) with
//! the bookmarks already in them. The user corrects it over time: moves
//! bookmarks, renames, adds and removes folders. Nothing here touches the
//! browsers' bookmarks: the result leaves the app as a bookmark file with
//! one main folder holding everything, which the user imports.
//!
//! Regrouping the topics doesn't change the plan. Bookmarks that came later
//! are "not sorted yet", with a folder suggested from similar bookmarks.
//!
//! After the import the app finds its main folder in the browser again. So
//! it can say whether everything arrived, and a bookmark saved straight into
//! one of the new folders is in that folder here too.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;

use ndarray::Array2;
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};

use crate::topics;

/// Exported for bookmarks that are in no folder yet.
pub const UNSORTED: &str = "Not sorted yet";
/// Names the exported main folder had, oldest first (JSON).
const SETTING_ROOTS: &str = "plan_roots";
const DEFAULT_ROOT: &str = "BookmarkMap";
/// The proposal has no folders for topics with fewer bookmarks than this.
const MIN_IN_FOLDER: usize = 3;
/// Suggestions look at this many similar bookmarks that are in a folder. They
/// vote for theirs, closer ones with more weight. Tried on a real library:
/// with this share of the votes more than 9 of 10 are right ...
const NEIGHBOURS: usize = 8;
const SURE_SHARE: f32 = 0.6;
/// ... if at least this many agree ...
const SURE_VOTES: usize = 5;
/// ... and below this share most are wrong, so there is no suggestion.
const GUESS_SHARE: f32 = 0.3;
const MAX_UNDO: usize = 30;
const MAX_NAME_CHARS: usize = 100;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub id: i64,
    /// `None` at the top level.
    pub parent_id: Option<i64>,
    pub name: String,
}

/// A bookmark in a folder.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub bookmark_id: i64,
    pub folder_id: i64,
    /// The user put it there or agreed; otherwise it is the AI's proposal.
    pub confirmed: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub folders: Vec<Folder>,
    pub items: Vec<Item>,
    /// What "Undo" would take back.
    pub undo: Option<String>,
}

/// A saved row. `folder: None`: the user took it out of its folder.
#[derive(Debug, Clone, Copy)]
struct Placed {
    bookmark: i64,
    folder: Option<i64>,
    confirmed: bool,
    at: i64,
}

/// The plan as it was before a change.
#[derive(Debug, Clone)]
struct Snapshot {
    folders: Vec<Folder>,
    placed: Vec<Placed>,
}

/// Changes that can be taken back (until the app closes), newest last.
#[derive(Default)]
pub struct UndoState(Mutex<Vec<(String, Snapshot)>>);

impl UndoState {
    fn stack(&self) -> std::sync::MutexGuard<'_, Vec<(String, Snapshot)>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

type Result<T> = std::result::Result<T, String>;

fn db(e: rusqlite::Error) -> String {
    format!("database error: {e}")
}

// Reading

fn folders(conn: &Connection) -> rusqlite::Result<Vec<Folder>> {
    let mut stmt = conn.prepare("SELECT id, parent_id, name FROM plan_folders ORDER BY id")?;
    let rows = stmt.query_map([], |r| Ok(Folder { id: r.get(0)?, parent_id: r.get(1)?, name: r.get(2)? }))?;
    rows.collect()
}

fn placed(conn: &Connection) -> rusqlite::Result<Vec<Placed>> {
    let mut stmt =
        conn.prepare("SELECT bookmark_id, folder_id, confirmed, placed_at FROM plan_items ORDER BY bookmark_id")?;
    let rows = stmt.query_map([], |r| {
        Ok(Placed { bookmark: r.get(0)?, folder: r.get(1)?, confirmed: r.get(2)?, at: r.get(3)? })
    })?;
    rows.collect()
}

/// Every bookmark that is in a folder.
pub fn items(conn: &Connection) -> rusqlite::Result<Vec<Item>> {
    Ok(placed(conn)?
        .into_iter()
        .filter_map(|p| Some(Item { bookmark_id: p.bookmark, folder_id: p.folder?, confirmed: p.confirmed }))
        .collect())
}

/// Each folder's names from the top level down to itself.
fn paths(folders: &[Folder]) -> HashMap<i64, Vec<String>> {
    let by_id: HashMap<i64, &Folder> = folders.iter().map(|f| (f.id, f)).collect();
    folders
        .iter()
        .map(|f| {
            let mut path = vec![f.name.clone()];
            let mut parent = f.parent_id;
            while let Some(p) = parent.and_then(|id| by_id.get(&id)) {
                path.push(p.name.clone());
                parent = p.parent_id;
            }
            path.reverse();
            (f.id, path)
        })
        .collect()
}

/// Where each sorted bookmark goes in the exported file, below the main folder.
pub fn export_paths(conn: &Connection) -> rusqlite::Result<HashMap<i64, Vec<String>>> {
    let paths = paths(&folders(conn)?);
    Ok(items(conn)?.into_iter().filter_map(|i| Some((i.bookmark_id, paths.get(&i.folder_id)?.clone()))).collect())
}

pub fn read(conn: &Connection, undo: &UndoState) -> Result<Plan> {
    Ok(Plan {
        folders: folders(conn).map_err(db)?,
        items: items(conn).map_err(db)?,
        undo: undo.stack().last().map(|(label, _)| label.clone()),
    })
}

// Changing

/// One change the user makes; every one can be undone.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum Change {
    /// Start over with the AI's folders: one per theme, one per topic inside.
    Propose,
    CreateFolder { parent_id: Option<i64>, name: String },
    RenameFolder { id: i64, name: String },
    MoveFolder { id: i64, parent_id: Option<i64> },
    /// What is in it moves up one level.
    DeleteFolder { id: i64 },
    /// `None`: back to "not sorted yet".
    MoveItems { ids: Vec<i64>, folder_id: Option<i64> },
    /// They are in the right folder already.
    Confirm { ids: Vec<i64> },
    /// Bookmarks, each with the folder suggested for it.
    Accept { items: Vec<(i64, i64)> },
}

fn count(n: usize) -> String {
    if n == 1 { "1 bookmark".into() } else { format!("{n} bookmarks") }
}

pub fn apply(conn: &mut Connection, undo: &UndoState, change: &Change, now: i64) -> Result<()> {
    let before = Snapshot { folders: folders(conn).map_err(db)?, placed: placed(conn).map_err(db)? };
    let tx = conn.transaction().map_err(db)?;
    let known = |id: i64| {
        before.folders.iter().find(|f| f.id == id).ok_or_else(|| "This folder no longer exists.".to_string())
    };
    let label = match change {
        Change::Propose => {
            propose(&tx, now)?;
            "New proposal".to_string()
        }
        Change::CreateFolder { parent_id, name } => {
            if let Some(p) = parent_id {
                known(*p)?;
            }
            let name = free_name(&before.folders, *parent_id, name, None)?;
            insert_folder(&tx, *parent_id, &name).map_err(db)?;
            format!("New folder “{name}”")
        }
        Change::RenameFolder { id, name } => {
            let folder = known(*id)?;
            let name = free_name(&before.folders, folder.parent_id, name, Some(*id))?;
            tx.execute("UPDATE plan_folders SET name = ?1 WHERE id = ?2", params![name, id]).map_err(db)?;
            format!("Rename “{}”", folder.name)
        }
        Change::MoveFolder { id, parent_id } => {
            let folder = known(*id)?;
            let mut above = *parent_id;
            while let Some(p) = above {
                if p == *id {
                    return Err("A folder can't be moved into itself.".into());
                }
                above = known(p)?.parent_id;
            }
            free_name(&before.folders, *parent_id, &folder.name, Some(*id))?;
            tx.execute("UPDATE plan_folders SET parent_id = ?1 WHERE id = ?2", params![parent_id, id]).map_err(db)?;
            format!("Move folder “{}”", folder.name)
        }
        Change::DeleteFolder { id } => {
            let folder = known(*id)?;
            let parent = folder.parent_id;
            // Its folders move up; one whose name is taken there gets a number.
            let mut left: Vec<Folder> = before.folders.iter().filter(|f| f.id != *id).cloned().collect();
            for child in before.folders.iter().filter(|f| f.parent_id == Some(*id)) {
                let name = numbered(&left, parent, &child.name);
                tx.execute(
                    "UPDATE plan_folders SET parent_id = ?1, name = ?2 WHERE id = ?3",
                    params![parent, name, child.id],
                )
                .map_err(db)?;
                if let Some(f) = left.iter_mut().find(|f| f.id == child.id) {
                    f.parent_id = parent;
                    f.name = name;
                }
            }
            // At the top level there is no folder above: not sorted any more.
            tx.execute("UPDATE plan_items SET folder_id = ?1 WHERE folder_id = ?2", params![parent, id]).map_err(db)?;
            tx.execute("DELETE FROM plan_folders WHERE id = ?1", [id]).map_err(db)?;
            format!("Remove folder “{}”", folder.name)
        }
        Change::MoveItems { ids, folder_id } => {
            if let Some(f) = folder_id {
                known(*f)?;
            }
            for id in ids {
                put(&tx, Placed { bookmark: *id, folder: *folder_id, confirmed: true, at: now }).map_err(db)?;
            }
            format!("Move {}", count(ids.len()))
        }
        Change::Confirm { ids } => {
            let mut stmt = tx.prepare("UPDATE plan_items SET confirmed = 1 WHERE bookmark_id = ?1").map_err(db)?;
            for id in ids {
                stmt.execute([id]).map_err(db)?;
            }
            format!("Confirm {}", count(ids.len()))
        }
        Change::Accept { items } => {
            for (id, folder) in items {
                known(*folder)?;
                put(&tx, Placed { bookmark: *id, folder: Some(*folder), confirmed: true, at: now }).map_err(db)?;
            }
            format!("Sort {}", count(items.len()))
        }
    };
    tx.commit().map_err(db)?;
    let mut stack = undo.stack();
    stack.push((label, before));
    if stack.len() > MAX_UNDO {
        stack.remove(0);
    }
    Ok(())
}

/// Takes back the last change.
pub fn take_back(conn: &mut Connection, undo: &UndoState) -> Result<()> {
    let Some((_, before)) = undo.stack().last().cloned() else { return Ok(()) };
    restore(conn, &before).map_err(db)?;
    undo.stack().pop();
    Ok(())
}

fn restore(conn: &mut Connection, before: &Snapshot) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    // A folder may come before the one it is in; checked at the end.
    tx.execute_batch("PRAGMA defer_foreign_keys = ON; DELETE FROM plan_items; DELETE FROM plan_folders;")?;
    for f in &before.folders {
        tx.execute(
            "INSERT INTO plan_folders (id, parent_id, name) VALUES (?1, ?2, ?3)",
            params![f.id, f.parent_id, f.name],
        )?;
    }
    for p in &before.placed {
        put(&tx, *p)?;
    }
    tx.commit()
}

fn insert_folder(tx: &Transaction, parent: Option<i64>, name: &str) -> rusqlite::Result<i64> {
    tx.execute("INSERT INTO plan_folders (parent_id, name) VALUES (?1, ?2)", params![parent, name])?;
    Ok(tx.last_insert_rowid())
}

fn put(tx: &Transaction, p: Placed) -> rusqlite::Result<()> {
    // The bookmark may have been deleted meanwhile.
    tx.prepare_cached(
        "INSERT INTO plan_items (bookmark_id, folder_id, confirmed, placed_at)
         SELECT ?1, ?2, ?3, ?4 WHERE EXISTS (SELECT 1 FROM bookmarks WHERE id = ?1)
         ON CONFLICT(bookmark_id) DO UPDATE SET
             folder_id = excluded.folder_id, confirmed = excluded.confirmed, placed_at = excluded.placed_at",
    )?
    .execute(params![p.bookmark, p.folder, p.confirmed, p.at])?;
    Ok(())
}

fn taken(folders: &[Folder], parent: Option<i64>, name: &str, except: Option<i64>) -> bool {
    let name = name.to_lowercase();
    (parent.is_none() && name == UNSORTED.to_lowercase())
        || folders.iter().any(|f| f.parent_id == parent && Some(f.id) != except && f.name.to_lowercase() == name)
}

/// The tidied name, if no folder next to it has it already.
fn free_name(folders: &[Folder], parent: Option<i64>, name: &str, except: Option<i64>) -> Result<String> {
    let name = tidy(name);
    if name.is_empty() {
        return Err("A folder needs a name.".into());
    }
    if taken(folders, parent, &name, except) {
        return Err(format!("There is already a folder named “{name}” here."));
    }
    Ok(name)
}

fn tidy(name: &str) -> String {
    let one_line = name.split_whitespace().collect::<Vec<_>>().join(" ");
    one_line.chars().take(MAX_NAME_CHARS).collect::<String>().trim().to_string()
}

fn numbered(folders: &[Folder], parent: Option<i64>, name: &str) -> String {
    std::iter::once(name.to_string())
        .chain((2..).map(|n| format!("{name} {n}")))
        .find(|n| !taken(folders, parent, n, None))
        .expect("some number is free")
}

/// Replaces the plan with a folder per theme and one per topic inside.
fn propose(tx: &Transaction, now: i64) -> Result<()> {
    let themes = topics::store::themes(tx).map_err(db)?;
    if themes.iter().all(|t| t.topics.is_empty()) {
        return Err("Group your bookmarks into topics first (Topics, on the left).".into());
    }
    // Only what the user sees: not bookmarks of switched-off browsers.
    let current: HashSet<i64> = tx
        .prepare("SELECT id FROM bookmarks WHERE removed_at IS NULL")
        .and_then(|mut stmt| stmt.query_map([], |r| r.get(0))?.collect())
        .map_err(db)?;
    let mut members: Vec<(i64, i64)> = topics::store::members(tx)
        .map_err(db)?
        .into_iter()
        .filter(|(bookmark, _)| current.contains(bookmark))
        .filter_map(|(bookmark, member)| Some((bookmark, member.topic?)))
        .collect();
    members.sort_unstable();
    let mut size: HashMap<i64, usize> = HashMap::new();
    for (_, topic) in &members {
        *size.entry(*topic).or_default() += 1;
    }
    tx.execute_batch("DELETE FROM plan_items; DELETE FROM plan_folders;").map_err(db)?;
    let mut made: Vec<Folder> = Vec::new();
    let mut folder_of: HashMap<i64, i64> = HashMap::new();
    let mut add = |parent: Option<i64>, name: &str| -> Result<i64> {
        let name = tidy(name);
        let name = numbered(&made, parent, if name.is_empty() { "Folder" } else { &name });
        let id = insert_folder(tx, parent, &name).map_err(db)?;
        made.push(Folder { id, parent_id: parent, name });
        Ok(id)
    };
    for theme in &themes {
        let used: Vec<_> = theme.topics.iter().filter(|t| size.contains_key(&t.id)).collect();
        if used.is_empty() {
            continue;
        }
        let top = add(None, &theme.name)?;
        for topic in &used {
            // A theme with a single topic needs no folder inside; small
            // topics would only make folders with one or two bookmarks.
            let own = used.len() > 1 && size[&topic.id] >= MIN_IN_FOLDER;
            folder_of.insert(topic.id, if own { add(Some(top), &topic.name)? } else { top });
        }
    }
    for (bookmark, topic) in members {
        if let Some(folder) = folder_of.get(&topic) {
            put(tx, Placed { bookmark, folder: Some(*folder), confirmed: false, at: now }).map_err(db)?;
        }
    }
    Ok(())
}

// Suggestions

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub bookmark_id: i64,
    pub folder_id: i64,
    /// Many similar bookmarks are in that folder.
    pub sure: bool,
}

/// For bookmarks in no folder: the folder most of the bookmarks with the
/// closest meaning are in, unless they disagree too much.
pub fn suggest(vectors: &[(i64, Vec<f32>)], items: &[Item]) -> Vec<Suggestion> {
    let folder_of: HashMap<i64, i64> = items.iter().map(|i| (i.bookmark_id, i.folder_id)).collect();
    let (sorted, open): (Vec<_>, Vec<_>) = vectors.iter().partition(|(id, _)| folder_of.contains_key(id));
    if sorted.is_empty() || open.is_empty() {
        return Vec::new();
    }
    let matrix = |rows: &[&(i64, Vec<f32>)]| {
        let dims = rows[0].1.len();
        Array2::from_shape_vec((rows.len(), dims), rows.iter().flat_map(|(_, v)| v.iter().copied()).collect())
            .expect("all fingerprints have the same size")
    };
    let sims = matrix(&open).dot(&matrix(&sorted).t());
    let k = NEIGHBOURS.min(sorted.len());
    open.iter()
        .zip(sims.outer_iter())
        .filter_map(|((id, _), row)| {
            let mut order: Vec<usize> = (0..row.len()).collect();
            order.select_nth_unstable_by(k - 1, |a, b| row[*b].total_cmp(&row[*a]));
            let mut votes: BTreeMap<i64, (usize, f32)> = BTreeMap::new();
            for &j in &order[..k] {
                let vote = votes.entry(folder_of[&sorted[j].0]).or_default();
                vote.0 += 1;
                vote.1 += row[j].max(0.0).powi(8);
            }
            let all: f32 = votes.values().map(|v| v.1).sum();
            let (folder_id, (n, weight)) = votes.into_iter().max_by(|(_, a), (_, b)| a.1.total_cmp(&b.1))?;
            // Not a number if nothing is similar at all: no suggestion either.
            let share = weight / all;
            (share >= GUESS_SHARE).then_some(Suggestion {
                bookmark_id: *id,
                folder_id,
                sure: share >= SURE_SHARE && n >= SURE_VOTES,
            })
        })
        .collect()
}

// Finding the exported folder in the browsers again

fn roots(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let json: Option<String> =
        conn.query_row("SELECT value FROM settings WHERE key = ?1", [SETTING_ROOTS], |r| r.get(0)).optional()?;
    Ok(json.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default())
}

/// Remembers the main folder's name of an exported file.
pub fn remember_root(conn: &Connection, name: &str) -> rusqlite::Result<()> {
    let mut all = roots(conn)?;
    all.retain(|r| r != name);
    all.push(name.to_string());
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![SETTING_ROOTS, serde_json::to_string(&all).unwrap_or_else(|_| "[]".into())],
    )?;
    Ok(())
}

/// The tidied name for the exported main folder. Without slashes, because
/// browser folder paths are kept with slashes between the names.
pub fn root_name(name: Option<&str>) -> String {
    let name = tidy(&name.unwrap_or_default().replace('/', " "));
    if name.is_empty() { DEFAULT_ROOT.into() } else { name }
}

/// The part of a browser folder path below the main folder `root`; `None` if
/// it isn't in there. Browsers put imports into folders of their own.
fn below<'a>(path: &'a str, root: &str) -> Option<&'a str> {
    let mut rest = path;
    loop {
        if let Some(after) = rest.strip_prefix(root) {
            if after.is_empty() {
                return Some("");
            }
            if let Some(inside) = after.strip_prefix('/') {
                return Some(inside);
            }
        }
        rest = rest.split_once('/')?.1;
    }
}

struct Location {
    bookmark: i64,
    source: i64,
    path: String,
}

/// Where the switched-on browsers have the bookmarks (not imported files).
fn locations(conn: &Connection) -> rusqlite::Result<Vec<Location>> {
    let mut stmt = conn.prepare(
        "SELECT l.bookmark_id, l.source_id, l.folder_path FROM bookmark_locations l
         JOIN sources s ON s.id = l.source_id
         WHERE s.enabled = 1 AND s.browser NOT IN (?1, ?2)",
    )?;
    let rows = stmt.query_map([crate::sources::HTML_FILE, crate::sources::SAVED], |r| {
        Ok(Location { bookmark: r.get(0)?, source: r.get(1)?, path: r.get(2)? })
    })?;
    rows.collect()
}

/// The newest exported main folder that is in a browser.
fn current_root(roots: &[String], locations: &[Location]) -> Option<String> {
    roots.iter().rev().find(|r| locations.iter().any(|l| below(&l.path, r).is_some())).cloned()
}

/// Bookmarks never sorted here that the browser has in one of the new
/// folders are put there: saved straight into it, or imported with the new
/// address of a moved page.
pub fn adopt(conn: &mut Connection, now: i64) -> Result<usize> {
    let roots = roots(conn).map_err(db)?;
    if roots.is_empty() {
        return Ok(0);
    }
    let locations = locations(conn).map_err(db)?;
    let Some(root) = current_root(&roots, &locations) else { return Ok(0) };
    let known: HashSet<i64> = placed(conn).map_err(db)?.iter().map(|p| p.bookmark).collect();
    let folder_at: HashMap<String, i64> =
        paths(&folders(conn).map_err(db)?).into_iter().map(|(id, path)| (path.join("/"), id)).collect();
    let found: HashMap<i64, i64> = locations
        .iter()
        .filter(|l| !known.contains(&l.bookmark))
        .filter_map(|l| Some((l.bookmark, *folder_at.get(below(&l.path, &root)?)?)))
        .collect();
    if found.is_empty() {
        return Ok(0);
    }
    let tx = conn.transaction().map_err(db)?;
    for (bookmark, folder) in &found {
        put(&tx, Placed { bookmark: *bookmark, folder: Some(*folder), confirmed: true, at: now }).map_err(db)?;
    }
    tx.commit().map_err(db)?;
    Ok(found.len())
}

/// How much of the library one browser has in the new main folder.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Arrived {
    pub source_id: i64,
    pub there: usize,
    /// Not there, and broken: left out of the export, or broke since.
    pub broken: usize,
    /// Not there: these would be lost if all old folders were deleted.
    pub missing: Vec<i64>,
    /// Bookmarks this browser still has outside the new main folder.
    pub outside: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportStatus {
    /// The main folder found in a browser; `None` before the first import.
    pub root: Option<String>,
    pub browsers: Vec<Arrived>,
    /// A main folder name for the next export that no browser has yet.
    pub next_root: String,
}

/// Compares what the browsers have in the new main folder with the whole
/// library. `today` is only used in a suggested name.
pub fn import_status(conn: &Connection, today: &str) -> rusqlite::Result<ImportStatus> {
    let locations = locations(conn)?;
    let exists = |name: &str| locations.iter().any(|l| below(&l.path, name).is_some());
    let next_root = [DEFAULT_ROOT.to_string(), format!("{DEFAULT_ROOT} {today}")]
        .into_iter()
        .chain((2..).map(|n| format!("{DEFAULT_ROOT} {today} ({n})")))
        .find(|n| !exists(n))
        .expect("some name is free");
    let Some(root) = current_root(&roots(conn)?, &locations) else {
        return Ok(ImportStatus { root: None, browsers: Vec::new(), next_root });
    };

    // Every current bookmark, and for moved ones the bookmark of the new address.
    let mut stmt = conn.prepare(
        "SELECT b.id, c.status, c.final_url FROM bookmarks b
         LEFT JOIN link_checks c ON c.bookmark_id = b.id WHERE b.removed_at IS NULL ORDER BY b.id",
    )?;
    let library = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<Vec<(i64, Option<String>, Option<String>)>>>()?;
    let mut find = conn.prepare("SELECT id FROM bookmarks WHERE url_normalized = ?1")?;
    let mut moved_to: HashMap<i64, i64> = HashMap::new();
    for (id, status, url) in &library {
        if status.as_deref() != Some("redirected") {
            continue;
        }
        if let Some(key) = url.as_deref().and_then(crate::normalize::key) {
            if let Some(new) = find.query_row([key], |r| r.get(0)).optional()? {
                moved_to.insert(*id, new);
            }
        }
    }

    let mut found: BTreeMap<i64, (HashSet<i64>, HashSet<i64>)> = BTreeMap::new();
    for l in &locations {
        let (inside, outside) = found.entry(l.source).or_default();
        if below(&l.path, &root).is_some() {
            inside.insert(l.bookmark);
        } else {
            outside.insert(l.bookmark);
        }
    }
    let mut browsers = Vec::new();
    for (source_id, (inside, outside)) in found {
        if inside.is_empty() {
            continue;
        }
        let mut a = Arrived { source_id, there: 0, broken: 0, missing: Vec::new(), outside: outside.len() };
        for (id, status, _) in &library {
            if inside.contains(id) || moved_to.get(id).is_some_and(|new| inside.contains(new)) {
                a.there += 1;
            } else if status.as_deref().is_some_and(|s| crate::export::BROKEN.contains(&s)) {
                a.broken += 1;
            } else {
                a.missing.push(*id);
            }
        }
        browsers.push(a);
    }
    Ok(ImportStatus { root: Some(root), browsers, next_root })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, Connection, UndoState) {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&dir.path().join("t.db")).unwrap();
        conn.execute_batch(
            "INSERT INTO sources (id, browser, profile, path) VALUES
                 (1, 'brave', 'Default', 'a'), (2, 'edge', 'Default', 'b');
             INSERT INTO themes (id, name, keywords) VALUES (1, 'Food', '[]'), (2, 'Bikes', '[]');
             INSERT INTO topics (id, theme_id, name, keywords, centre, x, y, r) VALUES
                 (1, 1, 'Pasta', '[]', x'', 0, 0, 1), (2, 1, 'pasta', '[]', x'', 0, 0, 1),
                 (3, 2, 'Tours', '[]', x'', 0, 0, 1);",
        )
        .unwrap();
        for id in 1..=6i64 {
            add_bookmark(&conn, id, &format!("https://x.test/{id}"));
            locate(&conn, id, 1, "Bookmarks bar/Old");
        }
        for (bookmark, topic) in [(1, Some(1)), (2, Some(2)), (3, Some(3)), (4, None::<i64>)] {
            conn.execute(
                "INSERT INTO topic_members (bookmark_id, topic_id, grouped, placed_at, x, y)
                 VALUES (?1, ?2, 1, 0, 0, 0)",
                params![bookmark, topic],
            )
            .unwrap();
        }
        (dir, conn, UndoState::default())
    }

    fn add_bookmark(conn: &Connection, id: i64, url: &str) {
        conn.execute(
            "INSERT INTO bookmarks (id, url, url_normalized, first_seen_at) VALUES (?1, ?2, ?3, 0)",
            params![id, url, crate::normalize::key(url)],
        )
        .unwrap();
    }

    fn locate(conn: &Connection, bookmark: i64, source: i64, path: &str) {
        conn.execute(
            "INSERT INTO bookmark_locations (bookmark_id, source_id, folder_path) VALUES (?1, ?2, ?3)",
            params![bookmark, source, path],
        )
        .unwrap();
    }

    /// "Food/Pasta: 1 2" and so on, the AI's proposals with a question mark.
    fn shape(conn: &Connection) -> Vec<String> {
        let folders = folders(conn).unwrap();
        let paths = paths(&folders);
        let items = items(conn).unwrap();
        let mut lines: Vec<String> = folders
            .iter()
            .map(|f| {
                let inside: Vec<String> = items
                    .iter()
                    .filter(|i| i.folder_id == f.id)
                    .map(|i| format!("{}{}", i.bookmark_id, if i.confirmed { "" } else { "?" }))
                    .collect();
                format!("{}: {}", paths[&f.id].join("/"), inside.join(" ")).trim().to_string()
            })
            .collect();
        lines.sort();
        lines
    }

    fn id_of(conn: &Connection, path: &str) -> i64 {
        *paths(&folders(conn).unwrap()).iter().find(|(_, p)| p.join("/") == path).unwrap().0
    }

    /// The AI's folders. Fillers make the topics big enough for folders.
    fn propose_all(conn: &mut Connection, undo: &UndoState) {
        for topic in 1..=3i64 {
            for id in [1000 + topic, 2000 + topic] {
                add_bookmark(conn, id, &format!("https://filler.test/{id}"));
                conn.execute(
                    "INSERT INTO topic_members (bookmark_id, topic_id, grouped, placed_at, x, y)
                     VALUES (?1, ?2, 1, 0, 0, 0)",
                    params![id, topic],
                )
                .unwrap();
            }
        }
        apply(conn, undo, &Change::Propose, 1).unwrap();
        for table in ["plan_items", "topic_members"] {
            conn.execute(&format!("DELETE FROM {table} WHERE bookmark_id > 1000"), []).unwrap();
        }
        conn.execute("DELETE FROM bookmarks WHERE id > 1000", []).unwrap();
    }

    #[test]
    fn proposes_no_folders_for_a_few_or_hidden_bookmarks() {
        let (_d, mut conn, undo) = setup();
        conn.execute_batch(
            "UPDATE topic_members SET topic_id = 1 WHERE bookmark_id = 4;
             INSERT INTO topic_members (bookmark_id, topic_id, grouped, placed_at, x, y) VALUES (5, 1, 1, 0, 0, 0);
             UPDATE bookmarks SET removed_at = 1 WHERE id = 3;",
        )
        .unwrap();
        apply(&mut conn, &undo, &Change::Propose, 1).unwrap();
        assert_eq!(shape(&conn), ["Food/Pasta: 1? 4? 5?", "Food: 2?"]);
    }

    #[test]
    fn proposes_folders_from_the_topics() {
        let (_d, mut conn, undo) = setup();
        propose_all(&mut conn, &undo);
        assert_eq!(shape(&conn), ["Bikes: 3?", "Food/Pasta: 1?", "Food/pasta 2: 2?", "Food:"]);
    }

    #[test]
    fn needs_topics_for_a_proposal() {
        let (_d, mut conn, undo) = setup();
        apply(&mut conn, &undo, &Change::CreateFolder { parent_id: None, name: "Mine".into() }, 1).unwrap();
        conn.execute_batch("DELETE FROM topic_members; DELETE FROM topics;").unwrap();
        assert!(apply(&mut conn, &undo, &Change::Propose, 1).is_err());
        assert_eq!(shape(&conn), ["Mine:"]);
        assert_eq!(read(&conn, &undo).unwrap().undo.as_deref(), Some("New folder “Mine”"), "failed: nothing to undo");
    }

    #[test]
    fn every_step_can_be_undone() {
        let (_d, mut conn, undo) = setup();
        propose_all(&mut conn, &undo);
        let (food, pasta, bikes) = (id_of(&conn, "Food"), id_of(&conn, "Food/Pasta"), id_of(&conn, "Bikes"));
        let mut history = vec![shape(&conn)];
        let mut step = |conn: &mut Connection, change: Change| -> Vec<String> {
            apply(conn, &undo, &change, 2).unwrap();
            history.push(shape(conn));
            shape(conn)
        };
        let now = step(&mut conn, Change::MoveItems { ids: vec![4, 3], folder_id: Some(pasta) });
        assert_eq!(now, ["Bikes:", "Food/Pasta: 1? 3 4", "Food/pasta 2: 2?", "Food:"]);
        step(&mut conn, Change::Confirm { ids: vec![1] });
        step(&mut conn, Change::MoveItems { ids: vec![3], folder_id: None });
        step(&mut conn, Change::CreateFolder { parent_id: Some(bikes), name: "  Long \n tours ".into() });
        step(&mut conn, Change::MoveFolder { id: food, parent_id: Some(bikes) });
        let now = step(&mut conn, Change::RenameFolder { id: food, name: "Eating".into() });
        assert_eq!(
            now,
            ["Bikes/Eating/Pasta: 1 4", "Bikes/Eating/pasta 2: 2?", "Bikes/Eating:", "Bikes/Long tours:", "Bikes:"]
        );
        let now = step(&mut conn, Change::DeleteFolder { id: food });
        assert_eq!(now, ["Bikes/Long tours:", "Bikes/Pasta: 1 4", "Bikes/pasta 2: 2?", "Bikes:"]);
        let now = step(&mut conn, Change::DeleteFolder { id: pasta });
        assert_eq!(now, ["Bikes/Long tours:", "Bikes/pasta 2: 2?", "Bikes: 1 4"]);
        let now = step(&mut conn, Change::DeleteFolder { id: bikes });
        assert_eq!(now, ["Long tours:", "pasta 2: 2?"], "top level: not sorted any more");

        while let Some(expected) = history.pop() {
            assert_eq!(shape(&conn), expected);
            take_back(&mut conn, &undo).unwrap();
        }
        assert!(shape(&conn).is_empty());
        take_back(&mut conn, &undo).unwrap(); // nothing left: fine
    }

    #[test]
    fn refuses_what_would_confuse_the_folders() {
        let (_d, mut conn, undo) = setup();
        propose_all(&mut conn, &undo);
        let (food, pasta) = (id_of(&conn, "Food"), id_of(&conn, "Food/Pasta"));
        let before = shape(&conn);
        for change in [
            Change::MoveFolder { id: food, parent_id: Some(pasta) },
            Change::MoveFolder { id: food, parent_id: Some(food) },
            Change::CreateFolder { parent_id: None, name: "FOOD".into() },
            Change::CreateFolder { parent_id: None, name: "not sorted yet".into() },
            Change::CreateFolder { parent_id: None, name: "  ".into() },
            Change::RenameFolder { id: pasta, name: "Pasta 2".into() },
            Change::MoveItems { ids: vec![1], folder_id: Some(999) },
        ] {
            assert!(apply(&mut conn, &undo, &change, 1).is_err(), "{change:?}");
        }
        assert_eq!(shape(&conn), before);
        // Only changing how it is written is fine.
        apply(&mut conn, &undo, &Change::RenameFolder { id: pasta, name: "PASTA".into() }, 1).unwrap();
    }

    #[test]
    fn suggests_the_folder_of_similar_bookmarks() {
        let item = |bookmark_id, folder_id| Item { bookmark_id, folder_id, confirmed: true };
        let mut vectors: Vec<(i64, Vec<f32>)> = Vec::new();
        let mut items = Vec::new();
        for i in 0..8 {
            vectors.push((i, vec![1.0, 0.0]));
            items.push(item(i, 10));
            vectors.push((100 + i, vec![0.0, 1.0]));
            items.push(item(100 + i, 20));
        }
        vectors.push((200, vec![0.1, 0.9]));
        vectors.push((201, vec![-1.0, -1.0])); // like nothing else
        assert_eq!(suggest(&vectors, &items), [Suggestion { bookmark_id: 200, folder_id: 20, sure: true }]);
        assert!(suggest(&vectors, &[]).is_empty());
        // Few bookmarks are in folders yet: a guess, but not a sure one.
        assert_eq!(suggest(&vectors[..3], &items[..2]).first().map(|s| s.sure), Some(false));
    }

    #[test]
    fn finds_the_main_folder_in_a_browser_path() {
        assert_eq!(below("Other bookmarks/Imported/BookmarkMap/Food/Pasta", "BookmarkMap"), Some("Food/Pasta"));
        assert_eq!(below("BookmarkMap", "BookmarkMap"), Some(""));
        assert_eq!(below("Bar/BookmarkMap 2/Food", "BookmarkMap"), None);
        assert_eq!(below("Bar/My BookmarkMap/Food", "BookmarkMap"), None);
        assert_eq!(below("", "BookmarkMap"), None);
        assert_eq!(below("Bücher/Über/BookmarkMap/Ä", "BookmarkMap"), Some("Ä"));
        assert_eq!(root_name(Some(" My/links ")), "My links");
        assert_eq!(root_name(Some("/")), "BookmarkMap");
    }

    #[test]
    fn recognises_the_imported_folders() {
        let (_d, mut conn, undo) = setup();
        propose_all(&mut conn, &undo);
        let before = import_status(&conn, "2026-12-16").unwrap();
        assert_eq!((before.root, before.next_root.as_str()), (None, "BookmarkMap"));

        // Exported as "BookmarkMap" and imported into Brave: 1, 2 and 6
        // arrived, 3 under its new address (bookmark 7), 4 is broken and was
        // left out, 5 is only in the old folder.
        remember_root(&conn, "BookmarkMap").unwrap();
        conn.execute_batch(
            "INSERT INTO link_checks (bookmark_id, checked_at, status, final_url) VALUES
                 (3, 0, 'redirected', 'https://new.test/3'), (4, 0, 'dead', NULL);",
        )
        .unwrap();
        add_bookmark(&conn, 7, "https://new.test/3");
        locate(&conn, 1, 1, "Imported/BookmarkMap/Food/Pasta");
        locate(&conn, 2, 1, "Imported/BookmarkMap/Food/pasta 2");
        locate(&conn, 7, 1, "Imported/BookmarkMap/Bikes");
        locate(&conn, 6, 1, "Imported/BookmarkMap/Not sorted yet");
        locate(&conn, 5, 2, "Favourites");

        let status = import_status(&conn, "2026-12-16").unwrap();
        assert_eq!(status.root.as_deref(), Some("BookmarkMap"));
        assert_eq!(status.next_root, "BookmarkMap 2026-12-16");
        assert_eq!(status.browsers, [Arrived { source_id: 1, there: 5, broken: 1, missing: vec![5], outside: 6 }]);

        // The new address joins the folder the browser has it in.
        assert_eq!(adopt(&mut conn, 5).unwrap(), 1);
        assert_eq!(shape(&conn)[0], "Bikes: 3? 7");
        // Taken out of its folder by the user: it stays out.
        apply(&mut conn, &undo, &Change::MoveItems { ids: vec![7], folder_id: None }, 6).unwrap();
        assert_eq!(adopt(&mut conn, 7).unwrap(), 0);
        assert_eq!(shape(&conn)[0], "Bikes: 3?");
    }

    /// Runs the whole way (proposal, suggestions, export, import) on a copy of a
    /// real library and prints counts and timings only. Changes the copy. Run with:
    /// `$env:BOOKMARKMAP_DB="copy.db"; cargo test real_library -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_library() {
        use crate::{export, library, understand};
        use std::time::Instant;
        let path = std::env::var("BOOKMARKMAP_DB").expect("set BOOKMARKMAP_DB to a copy");
        let mut conn = crate::db::open(std::path::Path::new(&path)).unwrap();
        let undo = UndoState::default();
        let total = library::list_bookmarks(&conn).unwrap().len();

        let t = Instant::now();
        apply(&mut conn, &undo, &Change::Propose, 1).unwrap();
        let plan = read(&conn, &undo).unwrap();
        let top = plan.folders.iter().filter(|f| f.parent_id.is_none()).count();
        println!(
            "{total} bookmarks: {} folders ({top} on top), {} placed, {:?}",
            plan.folders.len(),
            plan.items.len(),
            t.elapsed()
        );

        let t = Instant::now();
        let vectors = understand::store::vectors(&conn, understand::model::MODEL_ID).unwrap();
        let found = suggest(&vectors, &items(&conn).unwrap());
        println!("{} suggestions, {} sure, {:?}", found.len(), found.iter().filter(|s| s.sure).count(), t.elapsed());

        // How good they are: hide every tenth placed bookmark and ask for it again.
        let (hidden, kept): (Vec<_>, Vec<_>) =
            plan.items.iter().cloned().enumerate().partition(|(i, _)| i % 10 == 0);
        let kept: Vec<Item> = kept.into_iter().map(|(_, i)| i).collect();
        let truth: HashMap<i64, i64> = hidden.into_iter().map(|(_, i)| (i.bookmark_id, i.folder_id)).collect();
        let asked: Vec<_> = suggest(&vectors, &kept).into_iter().filter(|s| truth.contains_key(&s.bookmark_id)).collect();
        for sure in [true, false] {
            let of: Vec<_> = asked.iter().filter(|s| s.sure == sure).collect();
            let right = of.iter().filter(|s| truth[&s.bookmark_id] == s.folder_id).count();
            println!("hidden ones, sure {sure}: {right} of {} right", of.len());
        }

        let t = Instant::now();
        let ids: Vec<i64> = plan.items.iter().map(|i| i.bookmark_id).collect();
        apply(&mut conn, &undo, &Change::Confirm { ids }, 2).unwrap();
        println!("confirm all: {:?}", t.elapsed());
        take_back(&mut conn, &undo).unwrap();
        assert!(items(&conn).unwrap().iter().all(|i| !i.confirmed));

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("new.html");
        let options = export::ExportOptions {
            arrange: export::Arrange::Plan,
            leave_out_broken: true,
            use_new_addresses: true,
            ids: None,
            root: Some("BookmarkMap test".into()),
        };
        let report = export::export(&conn, &file, &options).unwrap();
        println!("exported {}, broken {}, new addresses {}", report.exported, report.left_out_broken, report.new_addresses);

        // The browser after the import: its old bookmarks, and the file's.
        let source: i64 = conn
            .query_row(
                "SELECT l.source_id FROM bookmark_locations l JOIN sources s ON s.id = l.source_id
                 WHERE s.enabled = 1 AND s.browser NOT IN ('html', 'saved')
                 GROUP BY l.source_id ORDER BY COUNT(*) DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let t = Instant::now();
        let imported = library::import_file(&mut conn, &file, 3).unwrap().source_id;
        conn.execute("UPDATE OR IGNORE bookmark_locations SET source_id = ?1 WHERE source_id = ?2", [source, imported]).unwrap();
        conn.execute("DELETE FROM sources WHERE id = ?1", [imported]).unwrap();
        println!("import: {:?}", t.elapsed());
        let now = library::list_bookmarks(&conn).unwrap().len();
        let t = Instant::now();
        let adopted = adopt(&mut conn, 4).unwrap();
        println!("{} new addresses, {adopted} adopted, {:?}", now - total, t.elapsed());
        let t = Instant::now();
        let status = import_status(&conn, "2026-01-01").unwrap();
        assert_eq!(status.root.as_deref(), Some("BookmarkMap test"));
        for b in &status.browsers {
            println!(
                "browser: {} there, {} missing, {} broken, {} outside, {:?}",
                b.there,
                b.missing.len(),
                b.broken,
                b.outside,
                t.elapsed()
            );
        }
    }
}
