# Privacy policy

*Last updated: 15 December 2026.*

BookmarkMap has no servers and no user accounts. Nothing you bookmark, save or read is sent to the makers of BookmarkMap or to anyone else. There are no analytics, no tracking and no advertising.

## What BookmarkMap reads, and where it goes

The app reads the bookmark files of the browsers on your computer and keeps its data in a database in your user folder (`%APPDATA%\app.bookmarkmap.desktop` on Windows). It never changes your browsers' bookmarks.

The app connects to the internet only for these things:

- **Link checks**: it opens the address of each bookmark, as your browser would, to see whether the page still works, and reads the page's text to sort it into topics. The websites see a normal visit from your computer. When a link fails, it may first check that wikipedia.org or cloudflare.com answers, to tell a dead link apart from a computer that is offline.
- **Web archive** (only if you turn it on in Settings): for links that no longer work, it asks the Internet Archive (archive.org) whether it has a copy of that address.
- **AI models**: when you click to download one, it fetches the model files from Hugging Face. The models then run on your computer; your bookmarks are never sent to an AI service.
- **Updates** (can be turned off in Settings): once a day it asks GitHub whether a newer version of BookmarkMap is available. This request contains no information about you or your bookmarks.

For a dead link, "search the web" opens a DuckDuckGo search in your own browser, only when you click it.

These services see your computer's IP address, as with any visit, and their own privacy policies apply.

## Deleting your data

Uninstalling the app and deleting the folder named above removes everything BookmarkMap stored.

## Questions and changes

Ask questions or report problems at https://github.com/ehtor62/bookmarkmap/issues. Changes to this policy are made in this file; its history shows what changed and when.
