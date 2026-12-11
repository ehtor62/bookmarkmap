mod db;

use std::sync::Mutex;

use serde::Serialize;
use tauri::{Manager, State};

use db::Db;

/// Basic facts about the running app, shown on the start screen.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppStatus {
    version: String,
    database_path: String,
    schema_version: i64,
    bookmark_count: i64,
}

#[tauri::command]
fn app_status(app: tauri::AppHandle, db: State<'_, Db>) -> Result<AppStatus, String> {
    let conn = db.0.lock().map_err(|e| e.to_string())?;
    let database_path = conn.path().unwrap_or_default().to_string();
    Ok(AppStatus {
        version: app.package_info().version.to_string(),
        database_path,
        schema_version: db::schema_version(&conn).map_err(|e| e.to_string())?,
        bookmark_count: db::bookmark_count(&conn).map_err(|e| e.to_string())?,
    })
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            // %APPDATA%\app.bookmarkmap.desktop on Windows; the matching
            // per-user folder on other platforms.
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            let conn = db::open(&data_dir.join("bookmarkmap.db"))?;
            app.manage(Db(Mutex::new(conn)));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![app_status])
        .run(tauri::generate_context!())
        .expect("error while running BookmarkMap");
}
