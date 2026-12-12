# BookmarkMap

A desktop app that reads the bookmarks from every browser on your computer, checks which links still work, and shows them as a zoomable map of automatically named topics. It runs locally (including its AI) and never changes your browsers' bookmarks.

See [PLAN.md](PLAN.md) for the full design and roadmap.

## Status

Milestones **M0** (project setup) and **M1** (import) are done. **Scan** reads the bookmarks of every Chromium-based browser (Edge, Chrome, Brave, Opera, Vivaldi, ...) and every Firefox-based browser on this computer, plus exported `.html` bookmark files. Duplicates are merged, and a searchable list shows where each bookmark is saved and how old it is.

Milestone **M2** (link health) is done too. **Check links** visits every bookmarked page (16 at a time, at most 2 per website) and labels it *Works*, *Moved*, *Probably gone* (error page, or sends you to the home page), *Domain for sale*, *Dead* or *Couldn't check* (blocked, timed out, server error). For broken links it tries shorter versions of the link and, if switched on, looks for an archived copy on archive.org. Links are rechecked after 30 days.

Milestone **M3** (understanding) is done. While checking a link, the app also reads what the page says about itself (title, description, the start of its text) and shows it under each bookmark. An AI model that runs on this computer (`multilingual-e5-small`, about 100 languages, a one-time 252 MB download after you click to get it) turns each bookmark into a "meaning fingerprint". Search can then find bookmarks **by meaning**, in any language. Topics and the map arrive in M4–M5.

## Tech

- [Tauri 2](https://tauri.app): Rust backend in `src-tauri/`, web UI in `src/`
- React + TypeScript + Vite for the UI
- SQLite (via `rusqlite`) for local storage, at `%APPDATA%\app.bookmarkmap.desktop\bookmarkmap.db` on Windows
- [tract](https://github.com/sonos/tract) runs the AI model (pure Rust, nothing extra to install); the model is stored in `models\` next to the database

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

Some ignored tests run against the real browsers on this computer and print counts only. The AI tests need the downloaded model: point `BOOKMARKMAP_MODEL_DIR` at its folder.

```powershell
cargo test scan_this_computer -- --ignored --nocapture
cargo test check_sample_of_this_computer -- --ignored --nocapture   # checks 200 real links online
$env:BOOKMARKMAP_MODEL_DIR = "$env:APPDATA\app.bookmarkmap.desktop\models\multilingual-e5-small"
cargo test model_groups_by_meaning -- --ignored --nocapture
cargo test understand_sample_of_this_computer -- --ignored --nocapture
```

## Project layout

```
src/                 UI (React)
src-tauri/src/       backend (Rust)
  lib.rs             app startup and commands the UI can call
  db.rs              SQLite database and schema migrations
  library.rs         scanning: keeps the database in step with the sources
  normalize.rs       URL keys used to merge duplicate bookmarks
  linkcheck/         checking whether links still work
    classify.rs      what an answer means (pure rules, no network)
    mod.rs           the HTTP checker, shorter-link rescue, archive.org lookup
    page.rs          reading a page's language, title, description and text
    run.rs           background run with progress events and Stop
  understand/        the local AI: what each bookmark is about
    model.rs         the model files: pinned download, hash check
    embed.rs         running the model (text in, meaning fingerprint out)
    text.rs          the text the model reads for each bookmark
    store.rs         which bookmarks need (re)doing; saving fingerprints
    mod.rs           background run, search by meaning
  sources/           finding browser profiles and reading their bookmarks
    chromium.rs      Edge, Chrome, Brave, Opera, Vivaldi (JSON "Bookmarks" file)
    firefox.rs       Firefox and forks (places.sqlite)
    html.rs          exported bookmark files (Netscape HTML format)
.github/workflows/   CI: tests and installer builds
PLAN.md              design and roadmap
```
