# BookmarkMap: Project Plan

BookmarkMap is a desktop app that scans all of a user's browser bookmarks, checks whether each link still works, works out what each page is about, and shows everything as a zoomable map of automatically named topics. It is meant for anyone, so it must handle thousands of bookmarks across any browser.

## Principles

1. **Read-only.** The app never changes the user's browser bookmarks. Cleanups are offered as an exported bookmark file the user can import.
2. **Local and private.** All AI runs on the user's machine. Bookmarks, page text and results stay in a local database. The only network traffic is visiting the bookmarked sites themselves to check them, plus a request to wikipedia.org or cloudflare.com to tell "this link is dead" apart from "this computer is offline" (no bookmark data is sent). The archive.org lookup for dead links is an opt-in setting, because it sends those URLs to archive.org. The AI model is downloaded once from Hugging Face, only after the user clicks to download it.
3. **Folders don't matter.** Users keep saving bookmarks wherever they like. The map is a view on top, and folder names are only hints.
4. **Cross-platform from day one.** Windows 11 first, but nothing in the design is tied to Windows.

## Technology

| Part | Choice | Why |
|---|---|---|
| App shell | **Tauri 2** | Small installer (~10 MB, compared with ~100 MB for Electron); one codebase for Windows, macOS, Linux, iOS and Android |
| Backend | **Rust** | Fast and safe for heavy work: reading files, checking thousands of links at once, running the AI |
| Frontend | **TypeScript + React** | Web UI, the same on every platform |
| Map rendering | **Sigma.js (WebGL)** | Stays smooth with thousands of nodes; zoom and pan built in |
| Database | **SQLite** (local file) | One file per user; caches every result so rescans are fast |
| Text understanding | **Local embedding model** `multilingual-e5-small`, run with **tract** (an ONNX engine written in Rust); 235 MB download, pinned version, checked by SHA-256 | Turns each bookmark into a "meaning fingerprint"; about 100 languages, so a German and an English page on the same topic land together; downloaded once, when the user asks for it |
| Topic grouping | **UMAP** (map layout) + **HDBSCAN** (clusters) | Finds the number of topics on its own; leaves odd items as "unsorted" instead of forcing them into a group |
| Topic names | **Keyword extraction (c-TF-IDF)** | Instant, no extra download; e.g. "python · django · tutorial" |
| Nicer names and summaries (optional, later) | **Small local LLM** (about 1 GB, via llama.cpp) | Names like "Python web development"; optional because of download size and speed |

### Why tract and the 16-bit model file

ONNX Runtime was tried first. Its prebuilt Windows library needs an extra 18 MB `DirectML.dll` next to the app and a newer Microsoft C++ toolchain to link. tract is plain Rust: nothing extra to ship, and it builds the same way for Windows, macOS, Linux, iOS and Android.

Measured with tract on a 6-core PC, 96 texts of 256 tokens each:

| Model file | Download | Time | Peak memory |
|---|---|---|---|
| 8-bit (`model_quantized.onnx`) | 118 MB | 34 s | 535 MB |
| 16-bit, widened to 32-bit when loaded, except the vocabulary table | 235 MB | 12 s | 681 MB |
| 32-bit (`model.onnx`) | 470 MB | 11 s | not measured |

All three give practically the same results. The 16-bit file is the chosen middle: about three times faster than the 8-bit file for twice the download. The model is unloaded from memory after five idle minutes.

### Honest trade-off of local AI

Grouping and keyword names work well locally. Written summaries for each of thousands of bookmarks would take hours on an ordinary CPU with a local LLM. The MVP therefore uses the page's own description and first sentences as its summary. A full AI summary is generated on demand, only when the user opens a bookmark.

## Bookmark sources

| Browser family | Where | Format |
|---|---|---|
| Chromium: Edge, Chrome, Brave, Opera, Vivaldi | `%LOCALAPPDATA%\<vendor>\User Data\<profile>\Bookmarks` | JSON; `date_added` in microseconds since 1601 |
| Firefox and forks: LibreWolf, Waterfox, Zen | `%APPDATA%\Mozilla\Firefox\Profiles\<profile>\places.sqlite` | SQLite; locked while Firefox runs, so copy it (with `-wal`) first |
| Safari (macOS, later) | `~/Library/Safari/Bookmarks.plist` | Needs Full Disk Access permission |
| Anything else | User picks an exported `.html` file | Netscape bookmark format, which every browser can export |

The app scans every profile of every browser it finds. The user can tick which ones to include.

## How a scan works

1. **Collect.** Read all sources, normalise URLs, merge duplicates, and remember every folder a bookmark lived in.
2. **Quick map.** Build a first map right away from titles, URLs and folder names, so the user sees something within seconds.
3. **Check links** in the background: about 16 requests in parallel, at most 2 per website, polite timeouts. Possible results: works / redirects / parked or soft-dead / dead.
4. **Rescue dead links.** Try up to three shorter versions of the URL (`/blog/2015/post` → `/blog/2015` → `/blog`), then always the home page, in the link's language if it names one (`/de`). A home-page rescue is labelled as such. Offer a web search for the bookmark's title, limited to its website if that still works (opened in the user's browser only on click). If the user allowed it, also look up an archive.org copy.
5. **Read pages.** Extract the title, description and the start of the visible text. This happens during the link check, from the same download, so no page is fetched twice.
6. **Refine the map.** Compute embeddings from the page text, re-cluster, and name the topics. The map updates in place.
7. **Cache everything.** The next scan only processes new or changed bookmarks. Links are rechecked about monthly.

Rough time for 6,000 bookmarks: the quick map in seconds, link checks in about 11 minutes, embeddings in about 4 minutes from titles alone (measured) and up to about 15 minutes once page texts are read. Later runs only process new or changed bookmarks. A progress bar is shown and the app stays usable meanwhile.

## The map

- Zoomed out: theme bubbles sized by bookmark count. Zoom in to see subtopics, then single bookmarks.
- Lines connect related topics.
- Colour shows link health; fading shows age (old bookmarks look faded).
- Side panel: search, filters (dead only, older than N years, browser, original folder), and bookmark details (summary, age, health, original folders, rescued URL).
- Time slider: shows the map as it was in any year.
- The map stays stable. New bookmarks join the nearest existing topic and are only regrouped on a full rescan, so things don't jump around.

## New bookmarks

A file watcher notices changes to the browsers' bookmark files while the app runs and places new bookmarks into topics automatically. A browser extension for instant capture comes in phase 2.

## Other devices: the important limitation

On iOS and Android, an app **cannot read other apps' bookmarks** because the operating system forbids it. The mobile plan is therefore:

- Browser sync (Edge, Chrome and Firefox sync bookmarks across devices) brings phone bookmarks to the desktop, where BookmarkMap reads them.
- The mobile app shows the map synced from the desktop and offers **Share → BookmarkMap** to save new links.

## Roadmap

### Phase 1: Windows MVP
- [x] M0 Project setup: Tauri 2 + React + TypeScript, SQLite, CI build of the Windows installer
- [x] M1 Import: Chromium + Firefox readers, HTML import, duplicate merge, simple list view with ages
- [x] M2 Link health: parallel checker, soft-dead detection, shorter-URL rescue, optional archive.org lookup
- [x] M3 Understanding: page text extraction, local embedding model (downloaded when the user asks), search by meaning
- [ ] M4 Topics: UMAP + HDBSCAN, keyword names, stable incremental placement
- [ ] M5 Map UI: Sigma.js map, zoom levels, health colours, age fading, search, filters, details panel
- [ ] M6 Polish: file watcher, settings, export of a cleaned bookmark file, installer

### Phase 2: Live and smarter
- Browser extension (Chrome, Edge, Firefox) for one-click capture
- Optional local LLM for topic names and summaries
- Time slider, scheduled link rechecks

### Phase 3: Everywhere
- macOS (with Safari) and Linux builds
- Desktop-to-mobile sync, iOS and Android apps with the Share sheet

### Before a public release
- Windows code-signing certificate, so users don't see SmartScreen warnings
- Auto-updates (Tauri updater)
- Choose a license and decide whether the project is open source

## Development setup (Windows)

Installed: Rust (stable, via rustup), Node.js 24, pnpm, Git, WebView2, Visual Studio Build Tools 2019 with the C++ tools. See [README.md](README.md) for the build commands.
