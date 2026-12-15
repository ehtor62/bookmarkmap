//! Clearing up after the browser extension, which version 0.1.0 had.
//!
//! That version registered itself with the browsers (a registry entry per
//! browser family and two description files), so they could start it to save
//! a page. Without the extension those entries lead nowhere and are taken
//! away. Pages saved with it stay in the library.

use std::path::Path;

#[cfg(windows)]
const REGISTRY_KEYS: &[&str] = &[
    r"Software\Google\Chrome\NativeMessagingHosts\app.bookmarkmap.host",
    r"Software\Chromium\NativeMessagingHosts\app.bookmarkmap.host",
    r"Software\Microsoft\Edge\NativeMessagingHosts\app.bookmarkmap.host",
    r"Software\Mozilla\NativeMessagingHosts\app.bookmarkmap.host",
];

/// Removes what is left, if anything. Failing is harmless: it is tried again
/// at the next start.
pub fn clean_up(data_dir: &Path) {
    #[cfg(windows)]
    {
        use winreg::{enums::HKEY_CURRENT_USER, RegKey};
        let user = RegKey::predef(HKEY_CURRENT_USER);
        for key in REGISTRY_KEYS {
            let _ = user.delete_subkey_all(key);
        }
    }
    remove_files(data_dir);
}

fn remove_files(data_dir: &Path) {
    let _ = std::fs::remove_dir_all(data_dir.join("native-host"));
    let _ = std::fs::remove_file(data_dir.join("extension-saved.signal"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_only_the_extensions_files() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        std::fs::create_dir(at("native-host")).unwrap();
        for name in ["native-host/chromium.json", "extension-saved.signal", "bookmarkmap.db"] {
            std::fs::write(at(name), "x").unwrap();
        }
        remove_files(dir.path());
        remove_files(dir.path()); // nothing left: fine
        assert!(!at("native-host").exists() && !at("extension-saved.signal").exists());
        assert!(at("bookmarkmap.db").exists());
    }
}
