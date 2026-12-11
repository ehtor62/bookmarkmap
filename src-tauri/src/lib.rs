mod db;
mod library;
mod normalize;
mod sources;

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use serde::Serialize;
use tauri::{Manager, State};

use db::Db;
use library::{BookmarkItem, ScanReport, SourceInfo, SourceReport};

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Runs `f` with the database connection, turning errors into messages for the UI.
fn with_db<T, E: std::fmt::Display>(
    db: &Db,
    f: impl FnOnce(&mut Connection) -> Result<T, E>,
) -> Result<T, String> {
    let mut conn = db.0.lock().map_err(|_| "The database is unavailable. Please restart BookmarkMap.".to_string())?;
    f(&mut conn).map_err(|e| e.to_string())
}

/// Basic facts about the running app.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppStatus {
    version: String,
    database_path: String,
    schema_version: i64,
    bookmark_count: i64,
}

// Commands marked `async` run off the UI thread, so the window stays
// responsive while they work.

#[tauri::command(async)]
fn app_status(app: tauri::AppHandle, db: State<'_, Db>) -> Result<AppStatus, String> {
    with_db(&db, |conn| -> rusqlite::Result<_> {
        Ok(AppStatus {
            version: app.package_info().version.to_string(),
            database_path: conn.path().unwrap_or_default().to_string(),
            schema_version: db::schema_version(conn)?,
            bookmark_count: db::bookmark_count(conn)?,
        })
    })
}

/// Looks for browser profiles on this computer and lists all sources.
#[tauri::command(async)]
fn list_sources(db: State<'_, Db>) -> Result<Vec<SourceInfo>, String> {
    with_db(&db, |conn| {
        library::discover_sources(conn, now_ms())?;
        library::list_sources(conn)
    })
}

#[tauri::command(async)]
fn scan_bookmarks(db: State<'_, Db>) -> Result<ScanReport, String> {
    with_db(&db, |conn| library::scan(conn, now_ms()))
}

#[tauri::command(async)]
fn import_bookmark_file(db: State<'_, Db>, path: PathBuf) -> Result<SourceReport, String> {
    with_db(&db, |conn| library::import_file(conn, &path, now_ms()))
}

#[tauri::command(async)]
fn set_source_enabled(db: State<'_, Db>, id: i64, enabled: bool) -> Result<(), String> {
    with_db(&db, |conn| library::set_source_enabled(conn, id, enabled, now_ms()))
}

#[tauri::command(async)]
fn remove_file_source(db: State<'_, Db>, id: i64) -> Result<(), String> {
    with_db(&db, |conn| library::remove_file_source(conn, id, now_ms()))
}

#[tauri::command(async)]
fn list_bookmarks(db: State<'_, Db>) -> Result<Vec<BookmarkItem>, String> {
    with_db(&db, |conn| library::list_bookmarks(conn))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // %APPDATA%\app.bookmarkmap.desktop on Windows; the matching
            // per-user folder on other platforms.
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            let conn = db::open(&data_dir.join("bookmarkmap.db"))?;
            app.manage(Db(Mutex::new(conn)));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_status,
            list_sources,
            scan_bookmarks,
            import_bookmark_file,
            set_source_enabled,
            remove_file_source,
            list_bookmarks,
        ])
        .run(tauri::generate_context!())
        .expect("error while running BookmarkMap");
}
