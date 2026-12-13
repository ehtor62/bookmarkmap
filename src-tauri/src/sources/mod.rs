//! Where bookmarks come from: finding browser profiles on this computer and
//! reading their bookmark files.

pub mod chromium;
pub mod firefox;
pub mod html;

use std::path::{Path, PathBuf};

/// One bookmark as read from a source, before duplicates are merged.
#[derive(Debug, Clone, PartialEq)]
pub struct RawBookmark {
    pub url: String,
    pub title: String,
    /// Folder names from the top, joined with `/`, e.g. `Bookmarks bar/Recipes`.
    pub folder_path: String,
    /// When the bookmark was created, in unix milliseconds, if the source knows.
    pub added_at: Option<i64>,
}

/// Browser id used for bookmark files the user imported by hand.
pub const HTML_FILE: &str = "html";

/// Browser id of the pages saved with the BookmarkMap browser extension. They
/// live only in BookmarkMap's database, not in a file that is read.
pub const SAVED: &str = "saved";
/// The `path` of that one source (the column must be unique and non-empty).
pub const SAVED_PATH: &str = "bookmarkmap:saved";

/// How a source's bookmarks are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// Edge, Chrome, Brave, Opera, Vivaldi, ...: a JSON file called `Bookmarks`.
    Chromium,
    /// Firefox and its forks: the `places.sqlite` database.
    Firefox,
    /// An exported bookmark file (Netscape HTML format).
    HtmlFile,
}

const FIREFOX_FAMILY: &[&str] = &["firefox", "waterfox", "librewolf", "zen", "floorp"];

pub fn family_of(browser: &str) -> Family {
    if browser == HTML_FILE {
        Family::HtmlFile
    } else if FIREFOX_FAMILY.contains(&browser) {
        Family::Firefox
    } else {
        Family::Chromium
    }
}

pub fn browser_label(browser: &str) -> &'static str {
    match browser {
        "edge" => "Microsoft Edge",
        "edge-beta" => "Microsoft Edge Beta",
        "edge-dev" => "Microsoft Edge Dev",
        "edge-canary" => "Microsoft Edge Canary",
        "chrome" => "Google Chrome",
        "chrome-beta" => "Google Chrome Beta",
        "chrome-canary" => "Google Chrome Canary",
        "chromium" => "Chromium",
        "brave" => "Brave",
        "vivaldi" => "Vivaldi",
        "opera" => "Opera",
        "opera-gx" => "Opera GX",
        "firefox" => "Firefox",
        "waterfox" => "Waterfox",
        "librewolf" => "LibreWolf",
        "zen" => "Zen",
        "floorp" => "Floorp",
        HTML_FILE => "Imported file",
        SAVED => "Saved with the extension",
        _ => "Other browser",
    }
}

/// Reads every bookmark from one source.
pub fn read(browser: &str, path: &Path) -> Result<Vec<RawBookmark>, String> {
    if browser == SAVED {
        return Err("Pages saved with the extension are not read from a file.".into());
    }
    match family_of(browser) {
        Family::Chromium => chromium::read(path),
        Family::Firefox => firefox::read(path),
        Family::HtmlFile => html::read(path),
    }
}

/// A browser profile found on this computer.
#[derive(Debug, Clone)]
pub struct DiscoveredSource {
    pub browser: &'static str,
    pub profile: String,
    /// The file the bookmarks are read from.
    pub path: PathBuf,
}

#[derive(Clone, Copy)]
#[allow(dead_code)] // not every variant is used on every platform
enum Base {
    /// `%LOCALAPPDATA%` on Windows.
    Local,
    /// `%APPDATA%` on Windows, `~/Library/Application Support` on macOS, `~/.config` on Linux.
    Config,
    /// The user's home folder.
    Home,
}

fn base_dir(base: Base) -> Option<PathBuf> {
    match base {
        Base::Local => dirs::data_local_dir(),
        Base::Config => dirs::config_dir(),
        Base::Home => dirs::home_dir(),
    }
}

// Where each browser keeps its profiles. Chromium entries point at the
// "User Data" folder; Firefox entries at the folder holding the profiles.
#[cfg(windows)]
const CHROMIUM_DIRS: &[(&str, Base, &str)] = &[
    ("edge", Base::Local, "Microsoft/Edge/User Data"),
    ("edge-beta", Base::Local, "Microsoft/Edge Beta/User Data"),
    ("edge-dev", Base::Local, "Microsoft/Edge Dev/User Data"),
    ("edge-canary", Base::Local, "Microsoft/Edge SxS/User Data"),
    ("chrome", Base::Local, "Google/Chrome/User Data"),
    ("chrome-beta", Base::Local, "Google/Chrome Beta/User Data"),
    ("chrome-canary", Base::Local, "Google/Chrome SxS/User Data"),
    ("chromium", Base::Local, "Chromium/User Data"),
    ("brave", Base::Local, "BraveSoftware/Brave-Browser/User Data"),
    ("vivaldi", Base::Local, "Vivaldi/User Data"),
    ("opera", Base::Config, "Opera Software/Opera Stable"),
    ("opera-gx", Base::Config, "Opera Software/Opera GX Stable"),
];
#[cfg(windows)]
const FIREFOX_DIRS: &[(&str, Base, &str)] = &[
    ("firefox", Base::Config, "Mozilla/Firefox"),
    ("waterfox", Base::Config, "Waterfox"),
    ("librewolf", Base::Config, "librewolf"),
    ("zen", Base::Config, "zen"),
    ("floorp", Base::Config, "Floorp"),
];

// macOS and Linux locations are prepared for phase 3 but not yet tested.
#[cfg(target_os = "macos")]
const CHROMIUM_DIRS: &[(&str, Base, &str)] = &[
    ("edge", Base::Config, "Microsoft Edge"),
    ("chrome", Base::Config, "Google/Chrome"),
    ("chromium", Base::Config, "Chromium"),
    ("brave", Base::Config, "BraveSoftware/Brave-Browser"),
    ("vivaldi", Base::Config, "Vivaldi"),
    ("opera", Base::Config, "com.operasoftware.Opera"),
];
#[cfg(target_os = "macos")]
const FIREFOX_DIRS: &[(&str, Base, &str)] = &[
    ("firefox", Base::Config, "Firefox"),
    ("waterfox", Base::Config, "Waterfox"),
    ("librewolf", Base::Config, "librewolf"),
    ("zen", Base::Config, "zen"),
    ("floorp", Base::Config, "Floorp"),
];

#[cfg(all(unix, not(target_os = "macos")))]
const CHROMIUM_DIRS: &[(&str, Base, &str)] = &[
    ("edge", Base::Config, "microsoft-edge"),
    ("chrome", Base::Config, "google-chrome"),
    ("chromium", Base::Config, "chromium"),
    ("brave", Base::Config, "BraveSoftware/Brave-Browser"),
    ("vivaldi", Base::Config, "vivaldi"),
    ("opera", Base::Config, "opera"),
];
#[cfg(all(unix, not(target_os = "macos")))]
const FIREFOX_DIRS: &[(&str, Base, &str)] = &[
    ("firefox", Base::Home, ".mozilla/firefox"),
    ("waterfox", Base::Home, ".waterfox"),
    ("librewolf", Base::Home, ".librewolf"),
    ("zen", Base::Home, ".zen"),
    ("floorp", Base::Home, ".floorp"),
];

/// Finds every browser profile with bookmarks on this computer.
pub fn discover() -> Vec<DiscoveredSource> {
    let mut found = Vec::new();
    for &(browser, base, rel) in CHROMIUM_DIRS {
        if let Some(dir) = base_dir(base) {
            chromium::discover_profiles(browser, &dir.join(rel), &mut found);
        }
    }
    for &(browser, base, rel) in FIREFOX_DIRS {
        if let Some(dir) = base_dir(base) {
            firefox::discover_profiles(browser, &dir.join(rel), &mut found);
        }
    }
    found
}

/// Sorted subfolders of `dir` (empty if it can't be read).
fn subdirs(dir: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect()
        })
        .unwrap_or_default();
    dirs.sort();
    dirs
}

/// Joins a parent folder path and a folder name.
fn join_folder(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent}/{name}")
    }
}
