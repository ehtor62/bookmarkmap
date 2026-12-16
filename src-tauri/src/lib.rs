mod autostart;
mod db;
mod export;
mod library;
mod linkcheck;
mod normalize;
mod old_extension;
mod plan;
mod sources;
mod topics;
mod tray;
mod understand;
mod update;
mod watch;
mod writer;

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use serde::Serialize;
use tauri::{Emitter, Manager, State};

use db::Db;
use library::{BookmarkItem, ScanReport, Settings, SourceInfo, SourceReport};
use linkcheck::run::{LinkCheckState, FINISHED_EVENT};
use topics::TopicsState;
use understand::UnderstandState;

pub(crate) fn now_ms() -> i64 {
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
fn scan_bookmarks(app: tauri::AppHandle, db: State<'_, Db>) -> Result<ScanReport, String> {
    let report = with_db(&db, |conn| library::scan(conn, now_ms()))?;
    // The scan may have found new browser profiles to watch.
    let _ = watch::restart(&app);
    Ok(report)
}

#[tauri::command(async)]
fn import_bookmark_file(db: State<'_, Db>, path: PathBuf) -> Result<SourceReport, String> {
    with_db(&db, |conn| library::import_file(conn, &path, now_ms()))
}

#[tauri::command(async)]
fn set_source_enabled(app: tauri::AppHandle, db: State<'_, Db>, id: i64, enabled: bool) -> Result<(), String> {
    with_db(&db, |conn| library::set_source_enabled(conn, id, enabled, now_ms()))?;
    let _ = watch::restart(&app);
    Ok(())
}

#[tauri::command(async)]
fn remove_file_source(db: State<'_, Db>, id: i64) -> Result<(), String> {
    with_db(&db, |conn| library::remove_file_source(conn, id, now_ms()))
}

#[tauri::command(async)]
fn list_bookmarks(db: State<'_, Db>) -> Result<Vec<BookmarkItem>, String> {
    with_db(&db, |conn| library::list_bookmarks(conn))
}

#[tauri::command(async)]
fn set_watch_browsers(app: tauri::AppHandle, db: State<'_, Db>, enabled: bool) -> Result<(), String> {
    with_db(&db, |conn| library::set_watch_browsers(conn, enabled))?;
    watch::restart(&app)?;
    if enabled {
        watch::catch_up(&app);
    }
    Ok(())
}

#[tauri::command(async)]
fn set_recheck_days(db: State<'_, Db>, days: i64) -> Result<(), String> {
    with_db(&db, |conn| library::set_recheck_days(conn, days))
}

/// The user says a link works although checks call it broken, or takes it back.
#[tauri::command(async)]
fn set_link_works(db: State<'_, Db>, bookmark_id: i64, works: bool) -> Result<(), String> {
    with_db(&db, |conn| library::set_link_works(conn, bookmark_id, works))
}

#[tauri::command(async)]
fn set_background_checks(db: State<'_, Db>, enabled: bool) -> Result<(), String> {
    with_db(&db, |conn| library::set_background_checks(conn, enabled))
}

/// Closing the window keeps BookmarkMap running in the notification area.
/// Starting with Windows needs this, so switching it off ends that too.
#[tauri::command]
fn set_keep_in_tray(app: tauri::AppHandle, db: State<'_, Db>, enabled: bool) -> Result<(), String> {
    if !enabled {
        autostart::set_enabled(false)?;
    }
    tray::set_keep_running(&app, enabled).map_err(|e| format!("Could not show the icon: {e}"))?;
    with_db(&db, |conn| library::set_keep_in_tray(conn, enabled))
}

/// Whether BookmarkMap starts with Windows; `None` on other systems.
#[tauri::command(async)]
fn autostart_status() -> Option<autostart::Status> {
    autostart::status()
}

/// Starts BookmarkMap quietly when the user signs in to Windows. It then
/// keeps running with its window closed, so that is switched on as well.
#[tauri::command]
fn set_autostart(app: tauri::AppHandle, db: State<'_, Db>, enabled: bool) -> Result<(), String> {
    autostart::set_enabled(enabled)?;
    if enabled {
        set_keep_in_tray(app, db, true)?;
    }
    Ok(())
}

#[tauri::command(async)]
fn set_check_updates(db: State<'_, Db>, enabled: bool) -> Result<(), String> {
    with_db(&db, |conn| library::set_check_updates(conn, enabled))
}

/// Asks GitHub whether there is a newer version of BookmarkMap.
#[tauri::command]
async fn check_for_update(app: tauri::AppHandle) -> Result<Option<update::UpdateInfo>, String> {
    update::check(&app).await
}

/// A newer version found by an earlier check (e.g. the quiet one at start).
#[tauri::command]
fn found_update(app: tauri::AppHandle) -> Option<update::UpdateInfo> {
    update::found(&app)
}

/// Downloads and installs the newer version; BookmarkMap then restarts.
#[tauri::command]
async fn install_update(app: tauri::AppHandle) -> Result<(), String> {
    update::install(&app).await
}

/// Rechecking in the background: how many links are due, how many broke.
#[tauri::command(async)]
fn background_check_status(app: tauri::AppHandle) -> Result<linkcheck::background::Status, String> {
    linkcheck::background::status(&app)
}

/// The user has seen the links that stopped working.
#[tauri::command(async)]
fn mark_broken_seen(app: tauri::AppHandle, db: State<'_, Db>) -> Result<(), String> {
    with_db(&db, |conn| library::mark_broken_seen(conn, now_ms()))?;
    tray::show_broken(&app, 0);
    Ok(())
}

/// Writes a cleaned bookmark file to `path` (the UI asks where).
#[tauri::command(async)]
fn export_bookmarks(db: State<'_, Db>, path: PathBuf, options: export::ExportOptions) -> Result<export::ExportReport, String> {
    with_db(&db, |conn| export::export(conn, &path, &options))
}

/// The user's new folders and which bookmarks are in them.
#[tauri::command(async)]
fn folder_plan(db: State<'_, Db>, undo: State<'_, plan::UndoState>) -> Result<plan::Plan, String> {
    with_db(&db, |conn| {
        plan::adopt(conn, now_ms())?;
        plan::read(conn, &undo)
    })
}

#[tauri::command(async)]
fn change_folder_plan(db: State<'_, Db>, undo: State<'_, plan::UndoState>, change: plan::Change) -> Result<plan::Plan, String> {
    with_db(&db, |conn| {
        plan::apply(conn, &undo, &change, now_ms())?;
        plan::read(conn, &undo)
    })
}

#[tauri::command(async)]
fn undo_folder_plan(db: State<'_, Db>, undo: State<'_, plan::UndoState>) -> Result<plan::Plan, String> {
    with_db(&db, |conn| {
        plan::take_back(conn, &undo)?;
        plan::read(conn, &undo)
    })
}

/// A folder for each bookmark that is in none, from similar bookmarks.
#[tauri::command(async)]
fn folder_suggestions(db: State<'_, Db>) -> Result<Vec<plan::Suggestion>, String> {
    // Comparing takes a moment: the database is only locked to read.
    let (vectors, items) = with_db(&db, |conn| -> rusqlite::Result<_> {
        Ok((understand::store::vectors(conn, understand::model::MODEL_ID)?, plan::items(conn)?))
    })?;
    Ok(plan::suggest(&vectors, &items))
}

/// Whether the new folders have arrived in a browser. `today`: YYYY-MM-DD.
#[tauri::command(async)]
fn folder_import_status(db: State<'_, Db>, today: String) -> Result<plan::ImportStatus, String> {
    with_db(&db, |conn| plan::import_status(conn, &today))
}

#[tauri::command(async)]
fn get_settings(db: State<'_, Db>) -> Result<Settings, String> {
    with_db(&db, |conn| library::settings(conn))
}

#[tauri::command(async)]
fn set_archive_lookup(db: State<'_, Db>, enabled: bool) -> Result<(), String> {
    with_db(&db, |conn| library::set_archive_lookup(conn, enabled))
}

/// Starts checking links in the background and returns how many will be
/// checked. Progress arrives as `link-check-progress` events, the end as a
/// `link-check-finished` event.
#[tauri::command(async)]
fn start_link_check(
    app: tauri::AppHandle,
    db: State<'_, Db>,
    checks: State<'_, LinkCheckState>,
    recheck_all: bool,
) -> Result<usize, String> {
    if checks.running.swap(true, Ordering::SeqCst) {
        return Err("A link check is already running.".into());
    }
    // This check takes over from the quiet one in the background.
    app.state::<linkcheck::background::BackgroundState>().stop();
    checks.cancel.store(false, Ordering::SeqCst);
    let prepared = with_db(&db, |conn| -> Result<_, library::LibraryError> {
        Ok((
            library::links_to_check(conn, recheck_all, now_ms())?,
            library::settings(conn)?.archive_lookup,
        ))
    });
    let (items, archive) = match prepared {
        Ok(p) => p,
        Err(e) => {
            checks.running.store(false, Ordering::SeqCst);
            return Err(e);
        }
    };
    let total = items.len();
    let cancel = checks.cancel.clone();
    tauri::async_runtime::spawn(async move {
        let finished = linkcheck::run::run(app.clone(), items, archive, cancel).await;
        app.state::<LinkCheckState>().running.store(false, Ordering::SeqCst);
        let _ = app.emit(FINISHED_EVENT, finished);
    });
    Ok(total)
}

#[tauri::command]
fn cancel_link_check(checks: State<'_, LinkCheckState>) {
    checks.cancel.store(true, Ordering::SeqCst);
}

#[tauri::command]
fn link_check_running(checks: State<'_, LinkCheckState>) -> bool {
    checks.running.load(Ordering::SeqCst)
}


#[tauri::command(async)]
fn understanding_status(db: State<'_, Db>, ai: State<'_, UnderstandState>) -> Result<understand::Status, String> {
    with_db(&db, |conn| ai.status(conn))
}

#[tauri::command(async)]
fn writer_status(db: State<'_, Db>, writer: State<'_, writer::WriterState>) -> Result<writer::Status, String> {
    with_db(&db, |conn| writer.status(conn))
}

/// Downloads the writing AI if `download` (the UI asks first), then names
/// the topics and themes that have no AI name yet.
#[tauri::command]
fn start_writer(app: tauri::AppHandle, download: bool) -> Result<(), String> {
    writer::start(&app, download)
}

#[tauri::command]
fn cancel_writer(writer: State<'_, writer::WriterState>) {
    writer.cancel();
}

#[tauri::command(async)]
fn remove_writer(app: tauri::AppHandle) -> Result<(), String> {
    writer::remove(&app)
}

/// A bookmark's one-sentence summary by the writing AI (a few seconds the
/// first time). `None` if the page gave too little text.
#[tauri::command(async)]
fn bookmark_summary(app: tauri::AppHandle, id: i64) -> Result<Option<String>, String> {
    writer::summary(&app, id)
}

/// Downloads the AI model if needed (the UI asks first), then works out
/// what new or changed bookmarks are about.
#[tauri::command]
fn start_understanding(app: tauri::AppHandle, ai: State<'_, UnderstandState>) -> Result<(), String> {
    if ai.running.swap(true, Ordering::SeqCst) {
        return Err("The AI is already working.".into());
    }
    ai.cancel.store(false, Ordering::SeqCst);
    let cancel = ai.cancel.clone();
    tauri::async_runtime::spawn(async move {
        let finished = understand::run(app.clone(), cancel).await;
        app.state::<UnderstandState>().running.store(false, Ordering::SeqCst);
        let _ = app.emit(understand::FINISHED_EVENT, finished);
        // New fingerprints: place those bookmarks into topics (or group them the first time).
        let _ = topics::start(&app, false);
    });
    Ok(())
}

#[tauri::command]
fn cancel_understanding(ai: State<'_, UnderstandState>) {
    ai.cancel.store(true, Ordering::SeqCst);
}

#[tauri::command(async)]
fn search_by_meaning(
    db: State<'_, Db>,
    ai: State<'_, UnderstandState>,
    query: String,
    limit: usize,
) -> Result<Vec<understand::Match>, String> {
    ai.search(&db, &query, limit.min(1000))
}

#[tauri::command]
fn topics_overview(db: State<'_, Db>, state: State<'_, TopicsState>) -> Result<topics::Overview, String> {
    with_db(&db, |conn| topics::overview(conn, state.running.load(Ordering::SeqCst)))
}

/// Everything the map shows: topics with their spots, links between similar
/// topics, and every bookmark's spot.
#[tauri::command(async)]
fn topic_map(db: State<'_, Db>) -> Result<topics::store::MapData, String> {
    with_db(&db, |conn| topics::store::map(conn))
}

/// Groups all bookmarks into topics afresh; the window hears back via an event.
#[tauri::command]
fn regroup_topics(app: tauri::AppHandle) -> Result<(), String> {
    topics::start(&app, true)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // Starting BookmarkMap again shows the window that is already open
        // (perhaps hidden in the notification area), unless it is Windows
        // starting it quietly while it already runs.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if !autostart::is_quiet(args) {
                tray::show_window(app);
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // %APPDATA%\app.bookmarkmap.desktop on Windows; the matching
            // per-user folder on other platforms.
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            let conn = db::open(&data_dir.join("bookmarkmap.db"))?;
            old_extension::clean_up(&data_dir);
            app.manage(Db(Mutex::new(conn)));
            app.manage(LinkCheckState::default());
            app.manage(UnderstandState::new(understand::model::dir(&data_dir)));
            app.manage(writer::WriterState::new(writer::model::dir(&data_dir)));
            app.manage(TopicsState::default());
            app.manage(plan::UndoState::default());
            app.manage(linkcheck::background::BackgroundState::default());
            app.manage(tray::TrayState::default());
            app.manage(update::UpdateState::default());
            app.manage(watch::WatchState::default());
            if let Err(e) = watch::restart(app.handle()) {
                eprintln!("Could not watch the browsers' bookmark files: {e}");
            }
            // Bookmarks saved while the app was closed.
            watch::catch_up(app.handle());
            // Name topics left unnamed (e.g. the app closed while naming).
            let _ = writer::start(app.handle(), false);
            autostart::repair();
            // Started by Windows: only the icon. The updater passes the old
            // version's arguments on, but then the user is waiting for the window.
            let updated = with_db(&app.state::<Db>(), |conn| library::take_show_after_update(conn)).unwrap_or(false);
            let mut quiet = autostart::is_quiet(std::env::args()) && !updated;
            let keep = with_db(&app.state::<Db>(), |conn| library::settings(conn)).is_ok_and(|s| s.keep_in_tray);
            if let Err(e) = tray::set_keep_running(app.handle(), keep || quiet) {
                eprintln!("Could not show the icon in the notification area: {e}");
                quiet = false; // without the icon nobody could open the window
            }
            // The window is made hidden (tauri.conf.json), so a quiet start doesn't flash.
            if !quiet {
                tray::show_window(app.handle());
            }
            // Recheck due links a few at a time while the app runs.
            linkcheck::background::spawn(app.handle().clone());
            // Look for a newer version now and then (not in development builds).
            update::spawn(app.handle().clone());
            // Free the AI model's memory when it has been idle for a while.
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                    handle.state::<UnderstandState>().unload_if_idle();
                    handle.state::<writer::WriterState>().unload_if_idle();
                }
            });
            Ok(())
        })
        .on_window_event(tray::on_window_event)
        .invoke_handler(tauri::generate_handler![
            app_status,
            list_sources,
            scan_bookmarks,
            import_bookmark_file,
            set_source_enabled,
            remove_file_source,
            list_bookmarks,
            get_settings,
            set_archive_lookup,
            set_watch_browsers,
            set_recheck_days,
            set_background_checks,
            set_keep_in_tray,
            autostart_status,
            set_autostart,
            background_check_status,
            mark_broken_seen,
            set_check_updates,
            check_for_update,
            found_update,
            install_update,
            export_bookmarks,
            folder_plan,
            change_folder_plan,
            undo_folder_plan,
            folder_suggestions,
            folder_import_status,
            start_link_check,
            cancel_link_check,
            link_check_running,
            set_link_works,
            understanding_status,
            start_understanding,
            cancel_understanding,
            search_by_meaning,
            writer_status,
            start_writer,
            cancel_writer,
            remove_writer,
            bookmark_summary,
            topics_overview,
            regroup_topics,
            topic_map,
        ])
        .run(tauri::generate_context!())
        .expect("error while running BookmarkMap");
}
