# Privacy policy

*BookmarkMap app and BookmarkMap browser extension. Last updated: 14 December 2026.*

BookmarkMap has no servers and no user accounts. Nothing you bookmark, save or read is sent to the makers of BookmarkMap or to anyone else. There are no analytics, no tracking and no advertising.

## The browser extension

The extension works only together with the BookmarkMap app on the same computer. It talks to the app through the browser's "native messaging", which stays on your computer and opens no network connection.

What the extension handles, and when:

- **The address of the open tab**, when you open the extension's window. It is sent to the BookmarkMap app on your computer so the app can say whether you saved or bookmarked that page before.
- **The page's title, description, language and visible text**, only when you save a page: with the Save button, the right-click menu or the keyboard shortcut. They are written into BookmarkMap's database on your computer, so the app can sort the page into a topic and find it by meaning. The text is cut to 20,000 characters.
- **The address and text of a link**, when you choose "Save link to BookmarkMap" on it.

The extension reads a page only when you ask it to (the browser's "activeTab" permission). It does not read pages in the background, keep a history, or use cookies. It stores nothing itself: everything goes to the app on your computer, and you can remove a saved page with the extension's Remove button or in the app.

## The BookmarkMap app

The app reads the bookmark files of the browsers on your computer and keeps its data in a database in your user folder (`%APPDATA%\app.bookmarkmap.desktop` on Windows). It never changes your browsers' bookmarks.

The app connects to the internet only for these things:

- **Link checks**: it opens the address of each bookmark, as your browser would, to see whether the page still works, and reads the page's text to sort it into topics. The websites see a normal visit from your computer. When a link fails, it may first check that wikipedia.org or cloudflare.com answers, to tell a dead link apart from a computer that is offline.
- **Web archive** (only if you turn it on in Settings): for links that no longer work, it asks the Internet Archive (archive.org) whether it has a copy of that address.
- **AI models**: when you click to download one, it fetches the model files from Hugging Face. The models then run on your computer; your bookmarks are never sent to an AI service.
- **Updates** (can be turned off in Settings): once a day it asks GitHub whether a newer version of BookmarkMap is available. This request contains no information about you or your bookmarks.

For a dead link, "search the web" opens a DuckDuckGo search in your own browser, only when you click it.

These services see your computer's IP address, as with any visit, and their own privacy policies apply.

## Deleting your data

Uninstalling the app and deleting the folder named above removes everything BookmarkMap stored. Removing the extension removes nothing else, because the extension keeps no data of its own.

## Questions and changes

Ask questions or report problems at https://github.com/ehtor62/bookmarkmap/issues. Changes to this policy are made in this file; its history shows what changed and when.
