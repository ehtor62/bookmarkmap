//! The icon in the notification area, shown when the user lets BookmarkMap
//! keep running with its window closed (so links are rechecked meanwhile).

use std::sync::atomic::{AtomicBool, Ordering};

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Runtime, Window, WindowEvent};

const TRAY_ID: &str = "main";
const MAIN_WINDOW: &str = "main";

/// Whether closing the window keeps the app running in the notification area.
#[derive(Default)]
pub struct TrayState {
    keep: AtomicBool,
}

/// Shows the icon (or removes it) to match the setting.
pub fn set_keep_running<R: Runtime>(app: &AppHandle<R>, keep: bool) -> tauri::Result<()> {
    if keep && app.tray_by_id(TRAY_ID).is_none() {
        add_icon(app)?;
    } else if !keep {
        app.remove_tray_by_id(TRAY_ID);
    }
    // Only once there is an icon to open the window with again.
    app.state::<TrayState>().keep.store(keep, Ordering::SeqCst);
    Ok(())
}

fn add_icon<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open BookmarkMap", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit BookmarkMap", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &quit])?;
    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("BookmarkMap")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => show_window(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// Closing the window only hides it while the app keeps running.
pub fn on_window_event<R: Runtime>(window: &Window<R>, event: &WindowEvent) {
    if let WindowEvent::CloseRequested { api, .. } = event {
        if window.app_handle().state::<TrayState>().keep.load(Ordering::SeqCst) {
            api.prevent_close();
            let _ = window.hide();
        }
    }
}

/// Brings the window back (from the notification area or behind others).
pub fn show_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Says on the icon how many links stopped working since the user last looked.
pub fn show_broken<R: Runtime>(app: &AppHandle<R>, newly_broken: usize) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let tip = match newly_broken {
            0 => "BookmarkMap".to_string(),
            1 => "BookmarkMap: 1 link stopped working".to_string(),
            n => format!("BookmarkMap: {n} links stopped working"),
        };
        let _ = tray.set_tooltip(Some(tip));
    }
}
