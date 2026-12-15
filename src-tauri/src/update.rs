//! Finding and installing new versions of BookmarkMap.
//!
//! New versions are published as GitHub releases. Each release has a small
//! file (latest.json) naming the newest version and the installer for each
//! system, with a signature. The app only installs an installer signed with
//! the private key whose public half is in tauri.conf.json, so a changed
//! download is refused.
//!
//! The app checks quietly a minute after it starts and once a day while it
//! runs (not in development builds), and when the user asks in Settings.
//! It installs only when the user says so.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::db::Db;
use crate::library;
use crate::with_db;

pub const AVAILABLE_EVENT: &str = "update-available";
pub const PROGRESS_EVENT: &str = "update-progress";

const FIRST_CHECK_AFTER: Duration = Duration::from_secs(60);
const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Default)]
pub struct UpdateState {
    /// The newer version found by the last check, ready to install.
    found: Mutex<Option<Update>>,
    installing: AtomicBool,
}

/// A newer version.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub version: String,
    pub current_version: String,
    /// What's new, as written in the release.
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub done: u64,
    pub total: Option<u64>,
}

fn info(update: &Update) -> UpdateInfo {
    UpdateInfo {
        version: update.version.clone(),
        current_version: update.current_version.clone(),
        notes: update.body.clone().filter(|b| !b.trim().is_empty()),
    }
}

/// Asks GitHub whether there is a newer version. `None`: this is the newest.
pub async fn check(app: &AppHandle) -> Result<Option<UpdateInfo>, String> {
    let updater = app.updater().map_err(|e| format!("Could not check for updates: {e}"))?;
    let found = updater.check().await.map_err(|e| match e {
        tauri_plugin_updater::Error::Reqwest(_) | tauri_plugin_updater::Error::Network(_) => {
            "Could not reach GitHub to check for updates. Is this computer online?".to_string()
        }
        e => format!("Could not check for updates: {e}"),
    })?;
    let result = found.as_ref().map(info);
    *app.state::<UpdateState>().found.lock().unwrap_or_else(|e| e.into_inner()) = found;
    Ok(result)
}

/// The newer version found earlier, if any.
pub fn found(app: &AppHandle) -> Option<UpdateInfo> {
    app.state::<UpdateState>().found.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(info)
}

/// Downloads the newer version found earlier and installs it. On Windows
/// the installer closes BookmarkMap and starts the new version.
pub async fn install(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<UpdateState>();
    let update = state
        .found
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or("There is no update to install. Check for updates first.")?;
    if state.installing.swap(true, Ordering::SeqCst) {
        return Err("The update is already being installed.".into());
    }
    // On Windows the installer ends this program, so this is noted beforehand.
    let _ = with_db(&app.state::<Db>(), |conn| library::set_show_after_update(conn, true));
    let mut done = 0u64;
    let mut last_sent = 0u64;
    let result = update
        .download_and_install(
            |chunk, total| {
                done += chunk as u64;
                // About every 1 MB, not for every small piece.
                if done - last_sent >= 1_000_000 || Some(done) == total {
                    last_sent = done;
                    let _ = app.emit(PROGRESS_EVENT, Progress { done, total });
                }
            },
            || {},
        )
        .await;
    state.installing.store(false, Ordering::SeqCst);
    if let Err(e) = result {
        let _ = with_db(&app.state::<Db>(), |conn| library::set_show_after_update(conn, false));
        return Err(format!("Could not install the update: {e}"));
    }
    // Windows has already closed the app at this point; elsewhere restart.
    app.restart();
}

/// Checks quietly now and then, and tells the window when there is a newer version.
pub fn spawn(app: AppHandle) {
    if cfg!(debug_assertions) {
        return; // a development build would offer to replace itself
    }
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_CHECK_AFTER).await;
        loop {
            let wanted = with_db(&app.state::<Db>(), |conn| library::settings(conn))
                .map(|s| s.check_updates)
                .unwrap_or(false);
            if wanted {
                // Offline or no release yet: try again tomorrow, without a word.
                if let Ok(Some(found)) = check(&app).await {
                    let _ = app.emit(AVAILABLE_EVENT, found);
                }
            }
            tokio::time::sleep(CHECK_EVERY).await;
        }
    });
}
