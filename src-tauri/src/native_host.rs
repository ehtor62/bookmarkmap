//! The bridge between the browser extension and BookmarkMap ("native
//! messaging").
//!
//! The browser starts BookmarkMap's own program for each message, with the
//! extension's address as argument; it then answers on standard output
//! instead of opening a window. Messages are JSON, each preceded by its
//! length (4 bytes, little-endian). No network port is opened, only this
//! extension may talk to it, and it works while the app is closed: the page
//! is written straight into the database, and an open app is told through a
//! small signal file next to it.
//!
//! For the browser to find the program, it is registered per user (no
//! administrator rights): a small description file in the app's data folder,
//! and a registry entry per browser pointing to it.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::{db, now_ms, saved};

/// The name the extension asks for (lower case, dots allowed).
pub const HOST_NAME: &str = "app.bookmarkmap.host";
/// The extension's id when loaded by hand ("Load unpacked"), fixed by the
/// `key` in `extension/manifest.json`.
pub const CHROMIUM_EXTENSION_ID: &str = "cplnjdafpmeplpmlnbdeoeibhjggckah";
/// Every Chromium id that may talk to the app. The Chrome Web Store and Edge
/// Add-ons each give the extension an id of their own on its first upload;
/// add those here (README: "Publishing the extension").
pub const CHROMIUM_EXTENSION_IDS: &[&str] = &[CHROMIUM_EXTENSION_ID];
/// The extension's id in Firefox (`browser_specific_settings` in the manifest).
pub const FIREFOX_EXTENSION_ID: &str = "extension@bookmarkmap.app";
/// Same as `identifier` in `tauri.conf.json`: names the data folder.
const APP_IDENTIFIER: &str = "app.bookmarkmap.desktop";
/// Touched after each save, so a running app shows the page at once.
pub const SIGNAL_FILE: &str = "extension-saved.signal";
/// Browsers refuse larger messages from the program.
const MAX_REPLY: usize = 1024 * 1024;
/// Larger messages from the extension are refused (the text is cut to a
/// few thousand characters anyway).
const MAX_REQUEST: u32 = 8 * 1024 * 1024;

/// Whether the browser started this program to talk to the extension: Chrome
/// and Edge pass the extension's address, Firefox its manifest path and id.
pub fn launched_by_browser(args: &[String]) -> bool {
    args.iter().skip(1).any(|a| a.starts_with("chrome-extension://") || a == FIREFOX_EXTENSION_ID)
}

/// BookmarkMap's data folder, as Tauri's `app_data_dir` finds it.
/// `BOOKMARKMAP_DATA_DIR` points elsewhere, for tests.
pub fn data_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("BOOKMARKMAP_DATA_DIR") {
        return Some(PathBuf::from(dir));
    }
    dirs::data_dir().map(|d| d.join(APP_IDENTIFIER))
}

/// Answers the extension until the browser closes the connection.
pub fn run() {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let Some(dir) = data_dir() else { return };
    while let Ok(Some(message)) = read_message(&mut input) {
        let reply = answer(&dir, message);
        if write_message(&mut output, &reply).is_err() {
            return;
        }
    }
}

pub fn read_message(r: &mut impl Read) -> io::Result<Option<Value>> {
    let mut len = [0u8; 4];
    match r.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_le_bytes(len);
    if len > MAX_REQUEST {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "message too large"));
    }
    let mut body = vec![0u8; len as usize];
    r.read_exact(&mut body)?;
    serde_json::from_slice(&body).map(Some).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub fn write_message(w: &mut impl Write, message: &Value) -> io::Result<()> {
    let mut body = serde_json::to_vec(message)?;
    if body.len() > MAX_REPLY {
        body = serde_json::to_vec(&json!({ "ok": false, "error": "The answer is too large." }))?;
    }
    w.write_all(&(body.len() as u32).to_le_bytes())?;
    w.write_all(&body)?;
    w.flush()
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Request {
    /// Is BookmarkMap there, and which version?
    Hello,
    Lookup { url: String },
    Save { page: saved::Page },
    Remove { url: String },
}

fn answer(dir: &Path, message: Value) -> Value {
    match handle(dir, message) {
        Ok(reply) => reply,
        Err(error) => json!({ "ok": false, "error": error }),
    }
}

fn handle(dir: &Path, message: Value) -> Result<Value, String> {
    let request: Request =
        serde_json::from_value(message).map_err(|_| "BookmarkMap did not understand the extension.".to_string())?;
    let open = || -> Result<rusqlite::Connection, String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        db::open(&dir.join("bookmarkmap.db")).map_err(|e| e.to_string())
    };
    let text = |e: saved::SaveError| e.to_string();
    match request {
        Request::Hello => Ok(json!({ "ok": true, "version": env!("CARGO_PKG_VERSION") })),
        Request::Lookup { url } => {
            let lookup = saved::lookup(&open()?, &url).map_err(text)?;
            Ok(json!({ "ok": true, "lookup": lookup }))
        }
        Request::Save { page } => {
            let mut conn = open()?;
            let added = saved::save(&mut conn, &page, now_ms()).map_err(text)?;
            signal(dir, if added { "added" } else { "updated" });
            let lookup = saved::lookup(&conn, &page.url).map_err(text)?;
            Ok(json!({ "ok": true, "added": added, "lookup": lookup }))
        }
        Request::Remove { url } => {
            let mut conn = open()?;
            saved::remove(&mut conn, &url, now_ms()).map_err(text)?;
            signal(dir, "removed");
            let lookup = saved::lookup(&conn, &url).map_err(text)?;
            Ok(json!({ "ok": true, "lookup": lookup }))
        }
    }
}

/// Tells a running app that saved pages changed: the time and what happened
/// ("added", "updated" or "removed").
fn signal(dir: &Path, what: &str) {
    let _ = std::fs::write(dir.join(SIGNAL_FILE), format!("{} {what}", now_ms()));
}

// ---- Registering with the browsers ----

/// Registry keys under which each browser family looks for the program.
/// Brave, Vivaldi and Opera read Chrome's.
#[cfg(windows)]
const REGISTRY_KEYS: &[(&str, bool)] = &[
    (r"Software\Google\Chrome\NativeMessagingHosts", false),
    (r"Software\Chromium\NativeMessagingHosts", false),
    (r"Software\Microsoft\Edge\NativeMessagingHosts", false),
    (r"Software\Mozilla\NativeMessagingHosts", true),
];

fn manifest(exe: &Path, firefox: bool) -> Value {
    let mut m = json!({
        "name": HOST_NAME,
        "description": "BookmarkMap: saves pages from the browser extension",
        "path": exe,
        "type": "stdio",
    });
    if firefox {
        m["allowed_extensions"] = json!([FIREFOX_EXTENSION_ID]);
    } else {
        let origins: Vec<String> =
            CHROMIUM_EXTENSION_IDS.iter().map(|id| format!("chrome-extension://{id}/")).collect();
        m["allowed_origins"] = json!(origins);
    }
    m
}

fn manifest_path(dir: &Path, firefox: bool) -> PathBuf {
    dir.join("native-host").join(if firefox { "firefox.json" } else { "chromium.json" })
}

/// Lets the extension reach this program (for the current user only).
/// Called at every start, so the entry follows the program if it moves.
pub fn register(dir: &Path) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    for firefox in [false, true] {
        let path = manifest_path(dir, firefox);
        std::fs::create_dir_all(path.parent().unwrap_or(dir))?;
        let text = serde_json::to_string_pretty(&manifest(&exe, firefox))?;
        if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
            std::fs::write(&path, text)?;
        }
    }
    #[cfg(windows)]
    {
        use winreg::{enums::HKEY_CURRENT_USER, RegKey};
        let user = RegKey::predef(HKEY_CURRENT_USER);
        for (key, firefox) in REGISTRY_KEYS {
            let (entry, _) = user.create_subkey(format!(r"{key}\{HOST_NAME}"))?;
            let target = manifest_path(dir, *firefox).to_string_lossy().to_string();
            if entry.get_value::<String, _>("").ok().as_deref() != Some(target.as_str()) {
                entry.set_value("", &target)?;
            }
        }
    }
    // macOS and Linux: the description files go into each browser's own
    // folder; that comes with those builds (phase 3).
    Ok(())
}

/// Takes the registration away again, when the user switches the extension off.
pub fn unregister(dir: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use winreg::{enums::HKEY_CURRENT_USER, RegKey};
        let user = RegKey::predef(HKEY_CURRENT_USER);
        for (key, _) in REGISTRY_KEYS {
            match user.delete_subkey_all(format!(r"{key}\{HOST_NAME}")) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
    }
    let _ = std::fs::remove_dir_all(dir.join("native-host"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(dir: &Path, request: Value) -> Value {
        let mut input = Vec::new();
        write_message(&mut input, &request).unwrap();
        let message = read_message(&mut input.as_slice()).unwrap().unwrap();
        let reply = answer(dir, message);
        let mut out = Vec::new();
        write_message(&mut out, &reply).unwrap();
        read_message(&mut out.as_slice()).unwrap().unwrap()
    }

    #[test]
    fn knows_when_a_browser_started_it() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(launched_by_browser(&args(&["bm.exe", "chrome-extension://cplnjdafpmeplpmlnbdeoeibhjggckah/", "--parent-window=0"])));
        assert!(launched_by_browser(&args(&["bm.exe", r"C:\x\firefox.json", FIREFOX_EXTENSION_ID])));
        assert!(!launched_by_browser(&args(&["bm.exe"])));
        assert!(!launched_by_browser(&args(&["bm.exe", "--something"])));
    }

    #[test]
    fn messages_are_length_prefixed_json() {
        let mut buf = Vec::new();
        write_message(&mut buf, &json!({"type": "hello"})).unwrap();
        assert_eq!(&buf[..4], &16u32.to_le_bytes());
        assert_eq!(&buf[4..], br#"{"type":"hello"}"#);
        let mut r = buf.as_slice();
        assert_eq!(read_message(&mut r).unwrap(), Some(json!({"type": "hello"})));
        assert_eq!(read_message(&mut r).unwrap(), None, "the browser closed the connection");
    }

    #[test]
    fn saves_looks_up_and_removes_through_messages() {
        let dir = tempfile::tempdir().unwrap();
        let hello = roundtrip(dir.path(), json!({"type": "hello"}));
        assert_eq!(hello["ok"], true);

        let url = "https://food.example/pasta";
        let reply = roundtrip(dir.path(), json!({"type": "lookup", "url": url}));
        assert_eq!(reply["lookup"]["known"], false);

        let page = json!({"url": url, "title": "Pasta", "lang": "en", "text": "Boil water."});
        let reply = roundtrip(dir.path(), json!({"type": "save", "page": page}));
        assert_eq!((reply["ok"].clone(), reply["added"].clone()), (json!(true), json!(true)));
        assert_eq!(reply["lookup"]["saved"], true);
        let signal = std::fs::read_to_string(dir.path().join(SIGNAL_FILE)).unwrap();
        assert!(signal.ends_with(" added"), "an open app is told: {signal}");

        let reply = roundtrip(dir.path(), json!({"type": "remove", "url": url}));
        assert_eq!(reply["lookup"]["known"], false);

        let reply = roundtrip(dir.path(), json!({"type": "save", "page": {"url": "chrome://settings"}}));
        assert_eq!(reply["ok"], false);
        assert_eq!(reply["error"], "Only web pages (http and https) can be saved.");
        let reply = roundtrip(dir.path(), json!({"type": "format the disk"}));
        assert_eq!(reply["ok"], false);
    }

    #[test]
    fn manifests_allow_only_this_extension() {
        let exe = Path::new(r"C:\Apps\BookmarkMap\bookmarkmap.exe");
        let chromium = manifest(exe, false);
        assert_eq!(chromium["name"], HOST_NAME);
        assert_eq!(chromium["type"], "stdio");
        let origins = chromium["allowed_origins"].as_array().unwrap();
        assert_eq!(origins[0], "chrome-extension://cplnjdafpmeplpmlnbdeoeibhjggckah/");
        assert_eq!(origins.len(), CHROMIUM_EXTENSION_IDS.len());
        for id in CHROMIUM_EXTENSION_IDS {
            // Chromium ids are 32 letters a–p.
            assert!(id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b)), "{id}");
        }
        assert!(chromium.get("allowed_extensions").is_none());
        assert_eq!(manifest(exe, true)["allowed_extensions"], json!([FIREFOX_EXTENSION_ID]));
    }

    #[test]
    fn ids_match_the_extension_and_the_app() {
        use base64::Engine;
        use sha2::{Digest, Sha256};
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));

        // Chromium derives the id from the extension's public key.
        let manifest: Value =
            serde_json::from_str(&std::fs::read_to_string(root.join("../extension/manifest.json")).unwrap()).unwrap();
        let key = base64::engine::general_purpose::STANDARD.decode(manifest["key"].as_str().unwrap()).unwrap();
        let id: String = Sha256::digest(&key)[..16]
            .iter()
            .flat_map(|b| [b >> 4, b & 15])
            .map(|n| (b'a' + n) as char)
            .collect();
        assert_eq!(id, CHROMIUM_EXTENSION_ID);
        assert_eq!(manifest["browser_specific_settings"]["gecko"]["id"], FIREFOX_EXTENSION_ID);

        let conf: Value =
            serde_json::from_str(&std::fs::read_to_string(root.join("tauri.conf.json")).unwrap()).unwrap();
        assert_eq!(conf["identifier"], APP_IDENTIFIER);
    }
}
