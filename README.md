# BookmarkMap

A desktop app that reads the bookmarks from every browser on your computer, checks which links still work, and shows them as a zoomable map of automatically named topics. It runs locally (including its AI) and never changes your browsers' bookmarks.

See [PLAN.md](PLAN.md) for the full design and roadmap.

## Status

Milestones **M0** (project setup) and **M1** (import) are done. **Scan** reads the bookmarks of every Chromium-based browser (Edge, Chrome, Brave, Opera, Vivaldi, ...) and every Firefox-based browser on this computer, plus exported `.html` bookmark files. Duplicates are merged, and a searchable list shows where each bookmark is saved and how old it is.

Milestone **M2** (link health) is done too. **Check links** visits every bookmarked page (16 at a time, at most 2 per website) and labels it *Works*, *Moved*, *Probably gone* (error page, or sends you to the home page), *Domain for sale*, *Dead* or *Couldn't check* (blocked, timed out, server error). For broken links it tries shorter versions of the link and, if switched on, looks for an archived copy on archive.org. Links are rechecked after 30 days (changeable in Settings).

Milestone **M3** (understanding) is done. While checking a link, the app also reads what the page says about itself (title, description, the start of its text) and shows it under each bookmark. An AI model that runs on this computer (`multilingual-e5-small`, about 100 languages, a one-time 252 MB download after you click to get it) turns each bookmark into a "meaning fingerprint". Search can then find bookmarks **by meaning**, in any language.

Milestones **M4** (topics) and **M5** (the map) are done. Once the AI has understood at least 30 bookmarks, they are grouped into **topics** by what the pages are about (about 130 for 6,000 bookmarks, in about 15 seconds), and topics into up to 8 broad **themes**. Folder names are ignored, since they are often wrong. Each topic is named by the words that set it apart, like "pasta · recipe · Food". The sidebar lists themes and topics; click one to see its bookmarks. **Map** (top bar) shows the topics as bubbles: similar topics sit close together, lines join related ones, and zooming in shows each bookmark as a dot, with bookmarks that fit two topics in between. Search and filters highlight their matches on the map. Broken links show as hollow rings and old bookmarks are fainter. Click a bookmark for its details (summary, age, link health, rescue links, every folder it is in). Filters for link health, age and browser work in the list and on the map, and a time slider shows the map as it was in any year. The grouping stays put: new bookmarks join the topic most of their nearest neighbours are in. Everything is regrouped when you click **Regroup all**, or by itself when more than a quarter of the bookmarks are new or changed.

Milestone **M6** (polish) is done. While the app is open it notices new bookmarks in your browsers by itself. **Settings** (the gear in the top bar) switch that off, set how often links are checked again and show where your data is stored. **Export a cleaned bookmark file** saves your bookmarks as a file any browser can import, without broken links, with the new address of moved ones, in the original folders or arranged by topic. Your browsers' own bookmarks are never changed.

Milestone **M7** (browser extension) is done. The BookmarkMap extension for Chrome, Edge, Brave, Vivaldi and Firefox shows whether the page you are on is saved already (where, since when, its topic, whether the link works) and saves it with one click, the right-click menu or Alt+Shift+B. Saved pages stay in BookmarkMap, with the text the tab showed, and appear in the app within a second. Until the extension is in the add-on stores, load it by hand: see Settings › Browser extension.

Milestone **M8** (writing AI) is done. An optional second AI model (1.1 GB, downloaded only when you click) names your topics and themes in plain English ("Pasta recipes" instead of "pasta · rezept · sauce") and writes a one-sentence summary of a bookmark when you open it on the map. It runs on this computer like the first one. Settings can remove it again.

Milestone **M9** (background rechecks) is done. While BookmarkMap is open, it quietly rechecks a few due links every 10 minutes and tells you when a link that used to work has stopped working. If you like, it keeps running in the notification area when you close the window.

Milestone **M10** (auto-updates) is done. BookmarkMap looks for new versions on GitHub once a day and installs them when you say so. Updates are signed, and the app refuses one that isn't.

Milestone **M11** (extension for the stores) is prepared. `pnpm extension:build` packs the extension for the Chrome Web Store, Edge Add-ons and Firefox Add-ons; the store texts, images and answers to the stores' questions are in `store/`, and the privacy policy is [PRIVACY.md](PRIVACY.md). Submitting is done by hand (see "Publishing the extension" below).

## Tech

- [Tauri 2](https://tauri.app): Rust backend in `src-tauri/`, web UI in `src/`
- React + TypeScript + Vite for the UI
- SQLite (via `rusqlite`) for local storage, at `%APPDATA%\app.bookmarkmap.desktop\bookmarkmap.db` on Windows
- [tract](https://github.com/sonos/tract) runs the AI model (pure Rust, nothing extra to install); the model is stored in `models\` next to the database
- [candle](https://github.com/huggingface/candle) runs the optional writing AI (Qwen3-1.7B, also pure Rust)
- [umap-rs](https://github.com/wilsonzlin/umap-rs) and [hdbscan](https://github.com/tom-whitehead/hdbscan) group the bookmarks into topics

## Development

Requirements: [Rust](https://rustup.rs), Node.js 20+, pnpm, and on Windows the Visual Studio C++ Build Tools.

```powershell
pnpm install
pnpm tauri dev      # run the app with live reload
pnpm tauri build    # build the installers into src-tauri/target/release/bundle
```

To publish a release:

1. Raise the version in `package.json`, `src-tauri/Cargo.toml` and `src-tauri/tauri.conf.json` (all three the same).
2. Push a version tag (for example `git tag v0.2.0` then `git push origin v0.2.0`). GitHub Actions builds the installers, signs them for the updater and attaches them and `latest.json` to a draft release.
3. Publish the draft by hand on GitHub. Installed copies find the new version within a day (or at once with Settings › Check now).

Signing updates needs two repository secrets (GitHub › Settings › Secrets and variables › Actions): `TAURI_SIGNING_PRIVATE_KEY` (the contents of the private key file made by `pnpm tauri signer generate`) and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. Keep the key file safe: without it, installed copies can't be updated. The installers are not code-signed for Windows yet, so SmartScreen warns before the first start.

To try the browser extension while developing: run the app once (it registers itself with the browsers), then load the `extension` folder in `chrome://extensions` or `edge://extensions` with "Developer mode" and "Load unpacked". The extension's id is fixed by the `key` in its manifest, so the app accepts it.

### Publishing the extension

The extension only works if the app knows its id. Firefox uses the fixed id from the manifest. The Chrome Web Store and Edge Add-ons give it a new id on the first upload, so the app has to learn those ids before the store versions are published:

1. `pnpm extension:build` writes one package per store to `dist-extension/`. Raise `version` in `extension/manifest.json` before each new upload; it doesn't have to match the app's version.
2. **Chrome Web Store:** register at the [Chrome Web Store developer dashboard](https://chrome.google.com/webstore/devconsole) (one-time fee of US$5). Add a new item and upload `bookmarkmap-chrome-….zip`. Fill in the listing from `store/listing.md` and the images from `store/images/out`, and **save it as a draft without submitting it**. Note the item id shown in the dashboard.
3. **Edge Add-ons:** register at [Partner Center](https://partner.microsoft.com/dashboard/microsoftedge) (free), create a new extension and upload `bookmarkmap-edge-….zip`. Fill in the listing the same way and note the extension id Partner Center shows for it.
4. Add both ids to `CHROMIUM_EXTENSION_IDS` in `src-tauri/src/native_host.rs` and publish a new app version (steps above). Copies that have updated then accept the store versions.
5. Submit the Chrome and Edge drafts for review. Reviews take from a few days to a few weeks.
6. **Firefox Add-ons:** submit `bookmarkmap-firefox-….zip` at [addons.mozilla.org](https://addons.mozilla.org/developers/) at any time, since the app already knows its id.
7. Once the store pages are live, point Settings › Browser extension to them instead of the "Load unpacked" steps.

`node store/images/render.cjs` draws the store images again (needs Microsoft Edge or Chrome). The screenshots show the real popup with made-up data.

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
$env:BOOKMARKMAP_EVAL_DB = "C:\temp\eval.db"   # a separate test database, never the app's own
cargo test build_eval_database -- --ignored --nocapture        # scans this computer into it and understands everything
cargo test group_this_computers_bookmarks -- --ignored --nocapture
$env:BOOKMARKMAP_WRITER_DIR = "$env:APPDATA\app.bookmarkmap.desktop\models\qwen3-1.7b"
cargo test writes_names_and_summaries -- --ignored --nocapture    # sample names and a summary, with timings
```

## Project layout

```
src/                 UI (React)
src-tauri/src/       backend (Rust)
  lib.rs             app startup and commands the UI can call
  native_host.rs     the bridge to the browser extension (native messaging)
  db.rs              SQLite database and schema migrations
  export.rs          writing a cleaned bookmark file
  library.rs         scanning: keeps the database in step with the sources
  normalize.rs       URL keys used to merge duplicate bookmarks
  saved.rs           pages saved with the browser extension
  watch.rs           noticing changes to the browsers' bookmark files
  tray.rs            the icon in the notification area (keep running when closed)
  update.rs          finding and installing new versions (Tauri updater)
  linkcheck/         checking whether links still work
    background.rs    rechecking due links a few at a time while the app runs
    classify.rs      what an answer means (pure rules, no network)
    mod.rs           the HTTP checker, shorter-link rescue, archive.org lookup
    page.rs          reading a page's language, title, description and text
    run.rs           background run with progress events and Stop
  writer/            the optional writing AI: topic names, summaries (candle)
    engine.rs        running the chat model, reusing the fixed part of each prompt
    prompts.rs       what it is asked, with worked examples; tidying its answers
    store.rs         what to name; keeping names and summaries
    mod.rs           download, naming in the background, summaries
  understand/        the local AI: what each bookmark is about
    model.rs         the model files: pinned download, hash check
    embed.rs         running the model (text in, meaning fingerprint out)
    text.rs          the text the model reads for each bookmark
    store.rs         which bookmarks need (re)doing; saving fingerprints
    mod.rs           background run, search by meaning
  topics/            grouping bookmarks into topics and themes
    group.rs         neighbours, UMAP + HDBSCAN, joining by neighbours, themes (Ward)
    layout.rs        the map: bubbles placed by similarity, bookmarks inside them
    names.rs         naming topics by their most telling words (c-TF-IDF)
    store.rs         saving topics; placing new bookmarks; map data
    mod.rs           background run, keeping topics stable
  sources/           finding browser profiles and reading their bookmarks
    chromium.rs      Edge, Chrome, Brave, Opera, Vivaldi (JSON "Bookmarks" file)
    firefox.rs       Firefox and forks (places.sqlite)
    html.rs          exported bookmark files (Netscape HTML format)
extension/          the browser extension (Chrome, Edge, Firefox; plain JavaScript)
store/              packing the extension for the stores, store texts and images
PRIVACY.md          privacy policy (app and extension), linked from the store pages
.github/workflows/   CI: tests and installer builds; release.yml builds a draft release for a version tag
PLAN.md              design and roadmap
```
