# BookmarkMap

A desktop app that reads the bookmarks from every browser on your computer, checks which links still work, and shows them as a zoomable map of automatically named topics. It runs locally (including its AI) and never changes your browsers' bookmarks.

See [PLAN.md](PLAN.md) for the full design and roadmap.

## Status

Milestone **M0** (project setup) is done: an empty app window, the local database, and an automated Windows installer build. Bookmark scanning arrives in M1.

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
.github/workflows/   CI: tests and installer builds
PLAN.md              design and roadmap
```
