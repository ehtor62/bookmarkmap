# BookmarkMap: Project Plan

BookmarkMap is a desktop app that scans all of a user's browser bookmarks, checks whether each link still works, works out what each page is about, and shows everything as a zoomable map of automatically named topics. It is meant for anyone, so it must handle thousands of bookmarks across any browser.

## Principles

1. **Read-only.** The app never changes the user's browser bookmarks. Cleanups are offered as an exported bookmark file the user can import.
2. **Local and private.** All AI runs on the user's machine. Bookmarks, page text and results stay in a local database. The only network traffic is visiting the bookmarked sites themselves to check them, plus a request to wikipedia.org or cloudflare.com to tell "this link is dead" apart from "this computer is offline" (no bookmark data is sent). The archive.org lookup for dead links is an opt-in setting, because it sends those URLs to archive.org. The AI model is downloaded once from Hugging Face, only after the user clicks to download it.
3. **Old folders don't matter.** Users keep saving bookmarks wherever they like, and folder names are often wrong. Topics come from what the pages are about only: folder names are not used at all, neither for the AI nor for names. A user who wants good folders builds new ones here (see "New folders").
4. **Cross-platform from day one.** Windows 11 first, but nothing in the design is tied to Windows.

## Technology

| Part | Choice | Why |
|---|---|---|
| App shell | **Tauri 2** | Small installer (~10 MB, compared with ~100 MB for Electron); one codebase for Windows, macOS, Linux, iOS and Android |
| Backend | **Rust** | Fast and safe for heavy work: reading files, checking thousands of links at once, running the AI |
| Frontend | **TypeScript + React** | Web UI, the same on every platform |
| Map rendering | **Canvas 2D**, drawn by the app itself | About 150 bubbles, 300 lines and 6,000 dots draw smoothly without a graph library; Sigma.js (WebGL) stays the fallback if much bigger libraries get slow |
| Database | **SQLite** (local file) | One file per user; caches every result so rescans are fast |
| Text understanding | **Local embedding model** `multilingual-e5-small`, run with **tract** (an ONNX engine written in Rust); 235 MB download, pinned version, checked by SHA-256 | Turns each bookmark into a "meaning fingerprint"; about 100 languages, so a German and an English page on the same topic land together; downloaded once, when the user asks for it |
| Topic grouping | **UMAP** (`umap-rs`) + **HDBSCAN** (`hdbscan`), themes by **Ward** merging | Finds the number of topics on its own; leaves odd items as "unsorted" instead of forcing them into a group |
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

## How topics are found

Each bookmark's fingerprint comes from its title, the page's title and description, words from its address and the start of the page's own text: at most 250 characters of it when the page has a description, 600 when not. A long body text made very different pages look alike. Page clutter is left out: "Skip to content" links, cookie and consent notices, "please enable JavaScript", hidden text and menus (by role, class or id). Measured on a real library of 6,345 bookmarks: with the old, longer and uncleaned page text, 1 of 3 groupings put 68% of all bookmarks into one topic named "content · Skip · data"; with the cleaned, shorter text the largest topic held at most 4.5% in 13 runs. Re-reading the 2,094 changed fingerprints took about 4 minutes.

1. **Neighbours.** For each bookmark, find the 15 bookmarks closest in meaning.
2. **Squeeze.** UMAP turns the 384 numbers of each fingerprint into 5, keeping neighbours together. Grouping by density does not work in 384 dimensions: there, everything is about equally far apart (tried: only 2 groups).
3. **Group.** HDBSCAN finds dense groups and decides how many there are. The smallest group grows slowly with the library (5 to 15 bookmarks). No topic may hold more than 5% of all bookmarks (at least 60): without that limit, HDBSCAN kept thousands of loosely related bookmarks from 3,361 websites as one topic (69% of a real library, once page texts were read), because one big group scored better than its weaker parts. Bigger groups are split into their parts. Bookmarks that fit nowhere are left "unsorted".
4. **Join by neighbours.** An unsorted bookmark joins a topic if at least 3 of its 14 nearest neighbours are in it. This brings "unsorted" from about 30% down to about 6%.
5. **Themes.** Topics are merged into about 1.3 × √(topics) themes (at most 8, so each has its own colour on the map) with Ward's method. Plain "average" merging was tried first and made one theme hold half of everything; Ward keeps themes of similar size.
6. **Names.** Each topic and theme is named by its 3 most telling words (c-TF-IDF) from titles, page titles, descriptions and the start of the page text, in many languages. Common words, the website's own name and words most titles of one website share (like "YouTube") are left out.
7. **Map layout.** Topics become bubbles (area by bookmark count). They are placed so that similar topics sit close (classical MDS, then stress majorisation on the distances between topic averages) and pushed apart until none overlap. Each topic links to its 3 most similar topics, keeping only the closest 10% of all pairs. Inside a bubble, the most typical bookmarks sit near the middle; a bookmark that is almost as close to another topic is pulled toward it, so a restaurant page lands between "food" and "travel". This part has no randomness.
8. **Stay put.** The result is saved. New or changed bookmarks join the topic most of their nearest neighbours are in and go on the map by the same rules. Everything is regrouped when the user asks, or by itself when more than a quarter of the bookmarks are new or changed, because UMAP has some randomness: two runs agree to about 86%.

Measured on 6,346 real bookmarks, from page content only: 127 topics in 8 themes, about 19% unsorted, about 14 seconds in all (debug build). With folder names as hints it was 5.8% unsorted, but folders decided too much of the grouping.

## How a scan works

1. **Collect.** Read all sources, normalise URLs, merge duplicates, and remember every folder a bookmark lived in.
2. **Quick map.** Build a first map right away from titles and URLs, so the user sees something within seconds.
3. **Check links** in the background: about 16 requests in parallel, at most 2 per website, polite timeouts. Possible results: works / redirects / parked or soft-dead / dead.
4. **Rescue dead links.** Try up to three shorter versions of the URL (`/blog/2015/post` → `/blog/2015` → `/blog`), then always the home page, in the link's language if it names one (`/de`). A home-page rescue is labelled as such. Offer a web search for the bookmark's title, limited to its website if that still works (opened in the user's browser only on click). If the user allowed it, also look up an archive.org copy.
   The user can overrule a check with "this link works" (`link_checks.found_status` then keeps what the check found, `status` is `ok`), so the export, the map and the new folders treat it as working. Shopify's `/password` ("opening soon") leading to the home page counts as working by itself.
5. **Read pages.** Extract the title, description and the start of the visible text. This happens during the link check, from the same download, so no page is fetched twice.
6. **Refine the map.** Compute embeddings from the page text, re-cluster, and name the topics. The map updates in place.
7. **Cache everything.** The next scan only processes new or changed bookmarks. Links are rechecked about monthly.

Rough time for 6,000 bookmarks: the quick map in seconds, link checks in about 11 minutes, embeddings in about 4 minutes from titles alone (measured) and up to about 15 minutes once page texts are read. Later runs only process new or changed bookmarks. A progress bar is shown and the app stays usable meanwhile.

## The map

- Done (M5, first part): topic bubbles sized by bookmark count, coloured by theme, with theme names when zoomed out. Zoom in to see single bookmarks as dots; bookmarks in no topic show as grey dots in between.
- Done: lines connect related topics; hovering or clicking a topic shows only its lines.
- Done: search and filters highlight their matches on the map; clicking a bubble or dot opens a side panel with the topic's bookmarks, similar topics and "Show in list".
- Done: broken links (dead, probably gone, domain for sale) are hollow rings, so health is shown by shape, not by another colour on top of the theme colours. Old bookmarks are fainter: from full strength when new down to 35% at 15 years or more, the same scale as the age bar in the list. Topic tooltips count broken links.
- Done: filters for link health, age (saved in the last year, older than 1, 3, 5 or 10 years) and browser apply to the list and the map alike; search also finds original folder names. Clicking a bookmark shows its details: summary, when it was saved, link health with the reason, links to the new address, a shorter working link or an archived copy, and every browser folder it is saved in.
- Done: a time slider shows the map as it was at the end of any year since the oldest bookmark; topics with no bookmarks yet fade out. Bookmarks without a date only show for "now".
- The map stays stable. New bookmarks join the nearest existing topic and are only regrouped on a full rescan, so things don't jump around.

## New bookmarks

A file watcher notices changes to the browsers' bookmark files while the app runs and places new bookmarks into topics automatically.

- Done (M6): each switched-on browser profile's folder is watched (browsers replace their bookmark file rather than writing into it). When its bookmark file changes, only that profile is read again, once the file has been quiet for 8 seconds, or at the latest after a minute (Firefox writes its database often while you browse). Firefox is read from a copy, so reading never triggers the watcher. New bookmarks are understood and placed into topics as usual, with a short notice. Settings can switch watching off.
- Done (M13): bookmarks saved while BookmarkMap was closed. Five seconds after a start (and when watching is switched on) the app reads all switched-on browser profiles once, including profiles that are new on the computer; about half a second for 8,500 entries in five browsers. Not before the user's first scan, and not with watching switched off.
- Bookmarks that arrive while the AI or the grouping is busy are taken up in a short run right after it.

## New folders

- Done (M14): a **Folders** view where the user builds a new folder structure, meant to replace the old one in the browser in the end. The AI proposes it (a folder per theme, with a folder per topic inside) with the bookmarks already placed; topics with fewer than three bookmarks go into the theme's folder, and bookmarks of switched-off browsers are not part of it. The user corrects it by drag and drop, over weeks if they like.
- The plan is stored on its own (`plan_folders`, `plan_items`). Grouping topics again never changes it.
- A placement is either the AI's proposal or checked by the user (moved by hand, or "✓ Right"). The view counts what is checked.
- New bookmarks are "Not sorted yet" and get a suggestion from the 8 most similar sorted bookmarks, which vote for their folder (closer ones count more). From 60% of the votes it is a clear one, below 30% there is none. On a real library of 6,380 bookmarks, 433 of 445 clear ones were right (with 972 bookmarks: 304 of 335). Nothing is filed without the user.
- Removing a folder moves what is in it up one level. The last 30 changes can be undone until the app closes.
- Export puts everything into one main folder ("BookmarkMap"), so an import adds one branch next to the old folders. The app never changes or deletes browser bookmarks (principle 1): the user imports the file and deletes the old folders.
- After the import the app finds the main folder in the browser and says per browser what is in it, what is missing and which broken links were left out, so the user knows when the old folders can go.
- Bookmarks saved straight into one of the new folders in the browser are sorted there in the app too. Moving a bookmark between folders in the browser afterwards is not taken over.

## Settings, export and installer

- Done (M6): a settings screen (gear in the top bar) for watching the browsers, how often links are checked again (7, 30, 90 days or a year), the archive.org lookup, and where the data is stored (with "Show in folder").
- Done (M6): **Export a cleaned bookmark file** writes a standard bookmark file (Netscape HTML, which every browser imports). Choose all bookmarks or only those the list shows, the original folders (one per browser, duplicates merged) or one folder per theme and topic, and whether to leave out broken links and use the new address of moved ones. This is how BookmarkMap cleans up without ever changing the browsers' own bookmarks.
- Done (M6): the Windows installers. The .exe (NSIS) installs for the current user without administrator rights; the .msi installs for everyone. A new app icon. Pushing a version tag (`v0.2.0`) builds both on GitHub Actions and attaches them to a draft release, which stays private until published by hand.

## Writing AI

- Done (M8): an optional second model writes plain English names for topics and themes ("Pasta recipes" instead of "pasta · rezept · sauce") and a one-sentence summary of a bookmark when its details are opened on the map. English was chosen for one consistent map; pages in other languages are translated.
- The model is Qwen3-1.7B (Apache 2.0) with 4-bit numbers (Q4_K_M, 1.1 GB), run on the processor by candle (pure Rust, no CMake or other tools). It is downloaded only on the user's click, pinned to one revision and checked against its SHA-256 hash; Settings can remove it again, which brings the keyword names back.
- Small models follow worked examples better than instructions: each request has fixed instructions and examples (including German pages), whose state is computed once and reused, so each further topic costs only its own words. A second tiny step makes sure the name is English. About 4 seconds per topic on this computer, so 130 topics take 8 to 9 minutes in the background after a grouping; a summary takes a few seconds.
- Names are kept by what they were made from (model, prompt, keywords and the titles nearest the topic's middle), so a regrouping that finds the same topic again reuses its name. The keyword name stays as a fallback and is still shown under the topic.
- The model takes about 1.5 GB of memory while writing and is let go after three idle minutes.

## Updates

- Done (M10): the Tauri updater. Each GitHub release gets `latest.json`, which names the newest version and its installer with a signature. Installed copies read it from `releases/latest/download/latest.json`, which only points at published releases, so a draft release stays invisible until it is published by hand.
- Updates are signed with a private key that only the maintainer has (a password-protected file, and two GitHub secrets for the release workflow: `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`). Its public half is in `tauri.conf.json`; the app refuses an installer that isn't signed with it. If the private key is lost, installed copies can't be updated any more and need a manual reinstall.
- Only the release workflow makes the signed update files (`tauri.release.conf.json`), so local builds and the normal CI build need no key.
- The app checks quietly a minute after it starts and once a day while it runs (a setting, on by default; never in development builds). A newer version is offered in a notice and in Settings with its release notes; nothing is installed until the user clicks "Install and restart". On Windows the per-user installer then runs with a small progress window and starts the new version.
- The first release with the updater (v0.1.0) has to be installed by hand; later versions arrive by themselves.

## Background rechecks

- Done (M9): while BookmarkMap runs, it checks 40 due links every 10 minutes, 4 at a time, so the library stays current without a long check (about 240 links an hour; a library of 5,000 links rechecked every 30 days needs about 170 a day). New links come first, so the AI can read them soon, then those checked longest ago. The first round waits two minutes after the app starts.
- A link that worked and fails now is checked again in the next round, and only a second failure is saved, so a site that is down for a few minutes isn't reported. When a working link breaks, the time is saved (`link_checks.broke_at`, schema v12) and cleared when it works again; a manual check saves it at once.
- The app says how many links stopped working since the user last looked ("Show them" filters the list to "Stopped working"); the details panel says when. A manual check stops the current round, and rounds wait while it runs.
- Optional (off by default): closing the window keeps BookmarkMap running in the notification area, where the icon's tooltip shows how many links stopped working. Starting the app again shows the running one (single instance).
- Rounds only run while the app runs; it can start with Windows (below).

## Starting with Windows

- Done (M12): a setting, off by default. When the user signs in, Windows starts BookmarkMap without a window (`--background`): only the icon in the notification area, from where it watches the browsers and rechecks links. It needs "Keep running when the window is closed", so switching it on switches that on too, and switching that off ends both.
- It is an entry named `BookmarkMap` in the user's `Run` registry key, with no copy in the database, so switching it off in Windows' own settings or the Task Manager shows in the app too. If the app is installed again in another folder, its next start corrects the entry.
- The .exe uninstaller removes the entry (Tauri's template does so for an entry with the product's name). The .msi doesn't: a leftover entry points to a program that is gone, and Windows skips it.
- The updater starts the new version with the old one's arguments. The app therefore notes before an update that the next start should show the window.
- Development builds can't be started this way, because they need the development server.

## Browser extension (removed)

M7 added a browser extension that saved the open page and showed whether it was bookmarked already; M11 prepared it for the add-on stores. It was taken out again before it was published. New bookmarks still arrive without it, because BookmarkMap reads every browser's bookmarks by itself. The last version with it is commit `ef278f6`.

- Pages saved with it stay in the library as the source "Saved pages", which can be switched off like a browser. The text read from the tab is still kept when a link check only sees a sign-in page (`pages.from_tab`).
- At every start the app removes the registry entries and files that version 0.1.0 made for the extension (`old_extension.rs`).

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
- [x] M4 Topics: UMAP + HDBSCAN, keyword names, stable incremental placement
- [x] M5 Map UI: map of topics by content, broken links, age fading, details panel, filters, time slider
- [x] M6 Polish: file watcher, settings, export of a cleaned bookmark file, installer

### Phase 2: Live and smarter
- M7 and M11 Browser extension: built, then removed again (see "Browser extension")
- [x] M8 Writing AI (optional, local): plain English names for topics and themes, one-sentence summaries of bookmarks
- [x] M9 Background rechecks: due links are checked a few at a time while the app runs; links that stopped working are reported
- [x] M12 Start with Windows (optional): quietly, as an icon in the notification area
- [x] M13 Catch up at start: bookmarks saved while the app was closed are noticed without a scan
- [x] M14 New folders: proposed by the AI, corrected by drag and drop, exported as one branch for the browser

### Phase 3: Everywhere
- macOS (with Safari) and Linux builds
- Desktop-to-mobile sync, iOS and Android apps with the Share sheet

### Before a public release

Decided in December 2026: BookmarkMap stays for personal use, so the open points here are not planned.

- Windows code-signing certificate, so users don't see SmartScreen warnings
- [x] M10 Auto-updates: installed copies find new versions on GitHub Releases and install them when the user says so
- Choose a license and decide whether the project is open source

## Development setup (Windows)

Installed: Rust (stable, via rustup), Node.js 24, pnpm, Git, WebView2, Visual Studio Build Tools 2019 with the C++ tools. See [README.md](README.md) for the build commands.
