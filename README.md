# BookmarkMap

A desktop app that reads the bookmarks from every browser on your computer, checks which links still work, and shows them as a zoomable map of automatically named topics. It runs locally (including its AI) and never changes your browsers' bookmarks.

See [PLAN.md](PLAN.md) for the full design and roadmap.

## Status

Milestones **M0** (project setup) and **M1** (import) are done. **Scan** reads the bookmarks of every Chromium-based browser (Edge, Chrome, Brave, Opera, Vivaldi, ...) and every Firefox-based browser on this computer, plus exported `.html` bookmark files. Duplicates are merged, and a searchable list shows where each bookmark is saved and how old it is. Link checking arrives in M2.

## Tech

- [Tauri 2](https://tauri.app): Rust backend in `src-tauri/`, web UI in `src/`
- React + TypeScript + Vite for the UI
- SQLite (via `rusqlite`) for local storage, at `%APPDATA%\app.bookmarkmap.desktop\bookmarkmap.db` on Windows

## Development

Requirements: [Rust](https://rustup.rs), Node.js 20+, pnpm, and on Windows the Visual Studio C++ Build Tools.

```powershell
pnpm install
pnpm tauri dev      # run the app with live reload
pnpm tauri build    # build the installers into src-tauri/target/release/bundle
```

Backend tests:

```powershell
cd src-tauri
cargo test
```

## Project layout

```
src/                 UI (React)
src-tauri/src/       backend (Rust)
  lib.rs             app startup and commands the UI can call
  db.rs              SQLite database and schema migrations
  library.rs         scanning: keeps the database in step with the sources
  normalize.rs       URL keys used to merge duplicate bookmarks
  sources/           finding browser profiles and reading their bookmarks
    chromium.rs      Edge, Chrome, Brave, Opera, Vivaldi (JSON "Bookmarks" file)
    firefox.rs       Firefox and forks (places.sqlite)
    html.rs          exported bookmark files (Netscape HTML format)
.github/workflows/   CI: tests and installer builds
PLAN.md              design and roadmap
```
