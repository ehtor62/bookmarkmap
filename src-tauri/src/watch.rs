//! Noticing changes to the browsers' bookmark files while the app runs.
//!
//! Each browser profile's folder is watched (browsers replace their bookmark
//! file instead of writing into it, so watching the file itself would lose
//! track). When a bookmark file changes, that profile is read again once
//! things have been quiet for a few seconds. New bookmarks are then
//! understood and placed into topics as usual.
//!
//! The app's own data folder is watched too: the browser extension's helper
//! touches a signal file there after saving a page.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use notify::{EventKind, RecursiveMode, Watcher};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::db::Db;
use crate::native_host::SIGNAL_FILE;
use crate::{library, now_ms, with_db};

pub const CHANGED_EVENT: &str = "bookmarks-changed";

/// Read a changed profile once its file has been quiet this long...
const QUIET: Duration = Duration::from_secs(8);
/// ... but at the latest this long after the first change (Firefox writes
/// its database often while you browse).
const MAX_WAIT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Changed {
    pub new_bookmarks: usize,
    /// The change came from the browser extension, not a browser's bookmarks.
    pub from_extension: bool,
}

/// A save from the extension shows after this short pause.
const SIGNAL_QUIET: Duration = Duration::from_millis(500);

/// The running watcher; dropping it stops watching (and its thread ends).
#[derive(Default)]
pub struct WatchState(Mutex<Option<notify::RecommendedWatcher>>);

/// Starts watching the switched-on browser profiles (unless the user turned
/// that off) and the app's data folder. Call again when sources or the
/// setting change.
pub fn restart(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<WatchState>();
    let mut current = state.0.lock().map_err(|e| e.to_string())?;
    *current = None;
    let db = app.state::<Db>();
    let (enabled, files) = with_db(&db, |conn| {
        Ok::<_, library::LibraryError>((library::settings(conn)?.watch_browsers, library::watched_files(conn)?))
    })
    .map_err(|e| e.to_string())?;
    let files = if enabled { files } else { Vec::new() };
    let data_dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let signal = data_dir.join(SIGNAL_FILE);

    let (tx, rx) = channel::<PathBuf>();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if let Ok(event) = event {
            if matches!(event.kind, EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)) {
                for path in event.paths {
                    let _ = tx.send(path);
                }
            }
        }
    })
    .map_err(|e| e.to_string())?;
    let mut dirs: HashSet<PathBuf> = files.iter().filter_map(|(_, f)| f.parent().map(PathBuf::from)).collect();
    dirs.insert(data_dir);
    for dir in &dirs {
        // A profile that can't be watched is still read on every scan.
        let _ = watcher.watch(dir, RecursiveMode::NonRecursive);
    }
    *current = Some(watcher);
    drop(current);

    let app = app.clone();
    std::thread::spawn(move || {
        let mut pending: HashSet<i64> = HashSet::new();
        let mut first = Instant::now();
        let mut last = Instant::now();
        let mut signalled: Option<Instant> = None;
        loop {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(path) if path.file_name() == Some(SIGNAL_FILE.as_ref()) => signalled = Some(Instant::now()),
                Ok(path) => {
                    let hits = sources_for(&files, &path);
                    if !hits.is_empty() {
                        if pending.is_empty() {
                            first = Instant::now();
                        }
                        last = Instant::now();
                        pending.extend(hits);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                // The watcher was replaced or switched off.
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if signalled.is_some_and(|at| at.elapsed() >= SIGNAL_QUIET) {
                signalled = None;
                saved_from_extension(&app, &signal);
            }
            if !pending.is_empty() && (last.elapsed() >= QUIET || first.elapsed() >= MAX_WAIT) {
                let ids: Vec<i64> = pending.drain().collect();
                rescan(&app, &ids);
            }
        }
    });
    Ok(())
}

/// The profiles whose bookmark file `path` is (or belongs to, like Firefox's
/// `places.sqlite-wal`).
fn sources_for(files: &[(i64, PathBuf)], path: &std::path::Path) -> Vec<i64> {
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_lowercase()) else { return Vec::new() };
    files
        .iter()
        .filter(|(_, file)| {
            let file_name = file.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            file.parent() == path.parent() && !file_name.is_empty() && name.starts_with(&file_name)
        })
        .map(|(id, _)| *id)
        .collect()
}

fn rescan(app: &AppHandle, ids: &[i64]) {
    let db = app.state::<Db>();
    let result = with_db(&db, |conn| {
        let before = library::fingerprint(conn)?;
        let report = library::scan_sources(conn, now_ms(), Some(ids))?;
        let after = library::fingerprint(conn)?;
        Ok::<_, library::LibraryError>((before != after, report.new_bookmarks))
    });
    if let Ok((true, new_bookmarks)) = result {
        let _ = app.emit(CHANGED_EVENT, Changed { new_bookmarks, from_extension: false });
    }
}

/// The extension's helper saved or removed a page (it wrote straight into
/// the database). The signal file says whether the link was new.
fn saved_from_extension(app: &AppHandle, signal: &std::path::Path) {
    let what = std::fs::read_to_string(signal).unwrap_or_default();
    let new_bookmarks = usize::from(what.split_whitespace().nth(1) == Some("added"));
    let _ = app.emit(CHANGED_EVENT, Changed { new_bookmarks, from_extension: true });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn finds_the_profile_a_changed_file_belongs_to() {
        let files = vec![
            (1, PathBuf::from("C:/Chrome/Default/Bookmarks")),
            (2, PathBuf::from("C:/Firefox/abc.default/places.sqlite")),
        ];
        assert_eq!(sources_for(&files, Path::new("C:/Chrome/Default/Bookmarks")), [1]);
        assert_eq!(sources_for(&files, Path::new("C:/Firefox/abc.default/places.sqlite-wal")), [2]);
        assert!(sources_for(&files, Path::new("C:/Chrome/Default/History")).is_empty());
        assert!(sources_for(&files, Path::new("C:/Chrome/Other/Bookmarks")).is_empty());
    }
}
