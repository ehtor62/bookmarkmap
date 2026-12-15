//! Starting with Windows, if the user wants it.
//!
//! Windows starts every program listed in the user's "Run" registry key when
//! they sign in. BookmarkMap's entry has the app's own name, because the
//! .exe uninstaller removes the entry with that name. The entry starts it
//! quietly: only the icon in the notification area, no window.
//!
//! The entry itself is the setting; nothing is kept in the database. So it is
//! right too when the user switches it off in Windows' own settings (or the
//! Task Manager), which mark the entry as off in a second key.

use serde::Serialize;

/// Starts without a window; given by the entry in the registry.
pub const QUIET_ARG: &str = "--background";

/// Whether a command line asks for a quiet start.
pub fn is_quiet<S: AsRef<str>>(args: impl IntoIterator<Item = S>) -> bool {
    args.into_iter().any(|a| a.as_ref() == QUIET_ARG)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub enabled: bool,
    /// It can be switched on. Not in a development build, whose program file
    /// only works together with the development server.
    pub available: bool,
}

#[cfg(windows)]
mod entry {
    use std::io;
    use std::path::{Path, PathBuf};

    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};
    use winreg::RegKey;

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    /// Must stay the product name in tauri.conf.json (see above).
    const NAME: &str = "BookmarkMap";

    /// The two registry keys, below `root` (the user's own part of the
    /// registry, or a scratch key in tests).
    pub struct Entry {
        root: RegKey,
    }

    fn ignore_missing(result: io::Result<()>) -> io::Result<()> {
        match result {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }

    impl Entry {
        pub fn of_user() -> Self {
            Self { root: RegKey::predef(HKEY_CURRENT_USER) }
        }

        #[cfg(test)]
        pub fn below(root: RegKey) -> Self {
            Self { root }
        }

        fn command(&self) -> Option<String> {
            self.root.open_subkey_with_flags(RUN, KEY_READ).ok()?.get_value(NAME).ok()
        }

        /// Windows marks entries the user switched off with an odd first byte.
        fn switched_off_in_windows(&self) -> bool {
            self.root
                .open_subkey_with_flags(APPROVED, KEY_READ)
                .and_then(|k| k.get_raw_value(NAME))
                .is_ok_and(|v| v.bytes.first().is_some_and(|b| b & 1 == 1))
        }

        pub fn enabled(&self) -> bool {
            self.command().is_some() && !self.switched_off_in_windows()
        }

        fn write(&self, exe: &Path) -> io::Result<()> {
            let (run, _) = self.root.create_subkey_with_flags(RUN, KEY_WRITE)?;
            run.set_value(NAME, &format!("\"{}\" {}", exe.display(), super::QUIET_ARG))
        }

        pub fn enable(&self, exe: &Path) -> io::Result<()> {
            self.write(exe)?;
            self.forget_mark()
        }

        pub fn disable(&self) -> io::Result<()> {
            match self.root.open_subkey_with_flags(RUN, KEY_WRITE) {
                Ok(run) => ignore_missing(run.delete_value(NAME))?,
                Err(e) => ignore_missing(Err(e))?,
            }
            self.forget_mark()
        }

        /// Without a mark, Windows takes the entry as switched on.
        fn forget_mark(&self) -> io::Result<()> {
            match self.root.open_subkey_with_flags(APPROVED, KEY_WRITE) {
                Ok(approved) => ignore_missing(approved.delete_value(NAME)),
                Err(e) => ignore_missing(Err(e)),
            }
        }

        /// Points the entry at `exe` if the program it names is gone (e.g.
        /// BookmarkMap was installed again in another folder). Whether it is
        /// switched on stays as it is.
        pub fn repair(&self, exe: &Path) -> io::Result<()> {
            let Some(command) = self.command() else { return Ok(()) };
            let named = command.strip_prefix('"').and_then(|c| c.split('"').next()).map(PathBuf::from);
            match named {
                Some(path) if path.exists() => Ok(()),
                _ => self.write(exe),
            }
        }
    }
}

/// `None` where BookmarkMap can't do this (not on Windows).
pub fn status() -> Option<Status> {
    #[cfg(windows)]
    return Some(Status { enabled: entry::Entry::of_user().enabled(), available: !cfg!(debug_assertions) });
    #[cfg(not(windows))]
    None
}

pub fn set_enabled(enabled: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        let entry = entry::Entry::of_user();
        let result = if !enabled {
            entry.disable()
        } else if cfg!(debug_assertions) {
            return Err("Only the installed BookmarkMap can start with Windows, not a development build.".into());
        } else {
            std::env::current_exe().and_then(|exe| entry.enable(&exe))
        };
        result.map_err(|e| format!("Could not change whether BookmarkMap starts with Windows: {e}"))
    }
    #[cfg(not(windows))]
    {
        if enabled { Err("BookmarkMap can't start by itself on this system yet.".into()) } else { Ok(()) }
    }
}

/// At every start of the installed app: keeps the entry pointing at it.
pub fn repair() {
    #[cfg(windows)]
    if !cfg!(debug_assertions) {
        if let Err(e) = std::env::current_exe().and_then(|exe| entry::Entry::of_user().repair(&exe)) {
            eprintln!("Could not update the entry that starts BookmarkMap with Windows: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_a_quiet_start() {
        assert!(is_quiet(["bookmarkmap.exe", "--background"]));
        assert!(!is_quiet(["bookmarkmap.exe"]));
        assert!(!is_quiet(["bookmarkmap.exe", "--background-color"]));
    }

    #[cfg(windows)]
    mod registry {
        use super::super::entry::Entry;
        use super::super::QUIET_ARG;
        use std::path::Path;
        use winreg::enums::{RegType, HKEY_CURRENT_USER};
        use winreg::{RegKey, RegValue};

        const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
        const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

        /// A scratch key, so tests never touch what really starts with Windows.
        struct Scratch(String);

        impl Scratch {
            fn new(name: &str) -> Self {
                Self(format!(r"Software\app.bookmarkmap.test-{}-{name}", std::process::id()))
            }
            fn root(&self) -> RegKey {
                RegKey::predef(HKEY_CURRENT_USER).create_subkey(&self.0).unwrap().0
            }
            fn command(&self) -> Option<String> {
                self.root().open_subkey(RUN).ok()?.get_value("BookmarkMap").ok()
            }
            /// What Windows' settings write when the user flips the switch there.
            fn mark(&self, first_byte: u8) {
                let mut bytes = vec![0u8; 12];
                bytes[0] = first_byte;
                let (key, _) = self.root().create_subkey(APPROVED).unwrap();
                key.set_raw_value("BookmarkMap", &RegValue { vtype: RegType::REG_BINARY, bytes: bytes.into() }).unwrap();
            }
        }

        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(&self.0);
            }
        }

        #[test]
        fn switches_on_and_off() {
            let scratch = Scratch::new("switch");
            let entry = Entry::below(scratch.root());
            assert!(!entry.enabled());
            entry.disable().unwrap(); // nothing there: fine

            entry.enable(Path::new(r"C:\Some Folder\bookmarkmap.exe")).unwrap();
            assert!(entry.enabled());
            assert_eq!(scratch.command().unwrap(), format!("\"C:\\Some Folder\\bookmarkmap.exe\" {QUIET_ARG}"));

            let (run, _) = scratch.root().create_subkey(RUN).unwrap();
            run.set_value("Another app", &"other.exe").unwrap();
            entry.disable().unwrap();
            assert!(!entry.enabled() && scratch.command().is_none());
            assert!(run.get_value::<String, _>("Another app").is_ok(), "other programs stay");
        }

        #[test]
        fn respects_the_switch_in_windows_settings() {
            let scratch = Scratch::new("approved");
            let entry = Entry::below(scratch.root());
            entry.enable(Path::new(r"C:\gone\bookmarkmap.exe")).unwrap();
            scratch.mark(3);
            assert!(!entry.enabled());
            entry.repair(Path::new(r"C:\new\bookmarkmap.exe")).unwrap();
            assert!(!entry.enabled(), "repairing doesn't switch it on");
            scratch.mark(2);
            assert!(entry.enabled());
            scratch.mark(3);
            entry.enable(Path::new(r"C:\new\bookmarkmap.exe")).unwrap();
            assert!(entry.enabled(), "switched on again in BookmarkMap");
        }

        #[test]
        fn repairs_only_an_entry_whose_program_is_gone() {
            let scratch = Scratch::new("repair");
            let entry = Entry::below(scratch.root());
            let dir = tempfile::tempdir().unwrap();
            let (old, new) = (dir.path().join("old.exe"), dir.path().join("new.exe"));
            entry.repair(&new).unwrap();
            assert!(scratch.command().is_none(), "never adds an entry");

            std::fs::write(&old, "x").unwrap();
            entry.enable(&old).unwrap();
            entry.repair(&new).unwrap();
            assert!(scratch.command().unwrap().contains("old.exe"));
            std::fs::remove_file(&old).unwrap();
            entry.repair(&new).unwrap();
            assert!(scratch.command().unwrap().contains("new.exe"));
        }
    }
}
