# Store listing: what to paste where

Texts and answers for the Chrome Web Store, Microsoft Edge Add-ons and Firefox Add-ons (AMO). The packages come from `pnpm extension:build` (folder `dist-extension`), the images from `store/images/out` (`node store/images/render.cjs` draws them again). The steps are in README.md, "Publishing the extension".

## Same in all three stores

**Name:** BookmarkMap

**Summary** (the `description` in the manifest; Chrome shows it as is, at most 132 characters):

> Save pages to BookmarkMap with one click, and see whether you saved a page before.

**Description:**

> BookmarkMap shows all your bookmarks, from every browser on your computer, as a map of topics. It finds links that stopped working and helps you rescue them. This extension connects your browser to it.
>
> Open the extension on any page to see at once whether you have it already: in which browsers and folders, since when, which topic it belongs to, and whether the link still worked at the last check.
>
> Save the page with one click, with Alt+Shift+B, or from the right-click menu. Right-click a link to save it without opening it. BookmarkMap keeps the text the page showed, sorts the page into a topic with your other bookmarks, and checks the link from time to time.
>
> Saved pages stay in BookmarkMap. Your browsers' bookmarks are not changed, and BookmarkMap can export a cleaned bookmark file whenever you want one.
>
> Needs the free BookmarkMap app for Windows: https://github.com/ehtor62/bookmarkmap/releases/latest
>
> Private by design: the extension talks only to the BookmarkMap app on your own computer. Nothing is sent to a server, there is no account, and there are no analytics. BookmarkMap's AI runs on your computer too.

**Privacy policy URL:** https://github.com/ehtor62/bookmarkmap/blob/main/PRIVACY.md

**Homepage:** https://github.com/ehtor62/bookmarkmap

**Support:** https://github.com/ehtor62/bookmarkmap/issues

**Images** (`store/images/out`):

| File | Size | Chrome Web Store | Edge Add-ons | Firefox Add-ons |
|---|---|---|---|---|
| `screenshot-1.png`, `-2`, `-3` | 1280 × 800 | Screenshots | Screenshots | Screenshots |
| `tile-small.png` | 440 × 280 | Small promo tile | Small promotional tile | |
| `tile-large.png` | 1400 × 560 | Marquee promo tile | Large promotional tile | |
| `logo-300.png` | 300 × 300 | | Extension logo | |

The store icon for Chrome and Firefox comes from the package (`icons/128.png`).

**Notes for the reviewer** (all three stores have a field for this):

> This extension is the companion of the BookmarkMap desktop app and talks to it only through native messaging (host "app.bookmarkmap.host"); without the app, the popup explains how to get it. To test: install the app on Windows from https://github.com/ehtor62/bookmarkmap/releases/latest and open it once (it registers the native messaging host for the current user). Then open any web page and click the toolbar button: it says whether the page is in BookmarkMap; "Save to BookmarkMap" saves it, and it then appears in the app's list. The right-click menu ("Save page/link to BookmarkMap") and Alt+Shift+B do the same without the popup. The code is plain JavaScript without a build step or minification; the source is public at https://github.com/ehtor62/bookmarkmap/tree/main/extension.

## Chrome Web Store

**Category:** Productivity › Tools. **Language:** English.

**Single purpose:**

> Saves the open page or a link to the user's BookmarkMap app on the same computer, and shows whether that page is already among the user's bookmarks.

**Permission justifications:**

- *nativeMessaging:* The extension has no server. It sends the page the user wants to save, and the address it looks up, to the BookmarkMap desktop app on the same computer through native messaging, and shows the app's answer.
- *activeTab:* Reads the address and title of the tab the user is on when they open the popup, click the right-click menu item or press the shortcut. No other tabs and no browsing history are read.
- *scripting:* When the user saves a page, a script runs once in that tab to read its title, description and visible text, so BookmarkMap can sort the page into a topic and find it by meaning. It only runs on that user action, with the activeTab grant.
- *contextMenus:* Adds "Save page to BookmarkMap" and "Save link to BookmarkMap" to the right-click menu.

**Host permissions:** none. **Remote code:** No, I am not using remote code.

**Data usage**, tick:

- *Web history*: the address of the open tab is sent to the BookmarkMap app on the user's computer to look it up.
- *Website content*: the text of a page the user saves is sent to that app.

Tick all three certifications (no selling or transfer to third parties, no use unrelated to the single purpose, no use for creditworthiness or lending). Everything stays on the user's computer.

**Visibility:** Public. **Distribution:** all regions.

## Microsoft Edge Add-ons (Partner Center)

**Category:** Productivity. **Language:** English.

**Privacy:** "Does this extension access, collect or transmit personal information?" Yes, with the privacy policy URL above. It reads page content the user chooses to save and the address of the open tab, and sends them only to the app on the same computer.

The remaining fields (description, images, reviewer notes, support URL) are those under "Same in all three stores".

## Firefox Add-ons (AMO)

Submit `bookmarkmap-firefox-<version>.zip` as **"On this site"** (listed).

**Categories:** Bookmarks; Other. **Support site:** the support link above.

**Source code:** not needed. The package is the plain files from the `extension` folder, not built or minified.

**License:** AMO asks for one. Pick "All Rights Reserved" until the project has chosen its license (PLAN.md, "Before a public release"), then change it.

**Data collection:** declared in the manifest (`data_collection_permissions`: website content and browsing activity, both required). Firefox shows this when installing. It covers what is sent to the app on the user's computer; nothing goes anywhere else.

**Firefox for Android:** not offered, because Android has no native messaging.
