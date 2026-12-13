// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // The browser starts this program to pass on pages saved with the
    // extension: answer it without opening a window.
    let args: Vec<String> = std::env::args().collect();
    if bookmarkmap_lib::native_host::launched_by_browser(&args) {
        bookmarkmap_lib::native_host::run();
        return;
    }
    bookmarkmap_lib::run()
}
