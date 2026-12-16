//! Exporting a cleaned bookmark file. BookmarkMap never changes the
//! browsers' own bookmarks: cleanups end up in a file in the standard
//! bookmark format (Netscape HTML), which every browser can import.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::library::{self, BookmarkItem, SourceInfo};
use crate::{plan, topics};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Arrange {
    /// The folders the bookmark was saved in, under one folder per browser.
    Folders,
    /// One folder per theme with a folder per topic inside.
    Topics,
    /// The user's own new folders, all inside one main folder.
    Plan,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportOptions {
    pub arrange: Arrange,
    /// Leave out links that are dead, probably gone or whose domain is for sale.
    pub leave_out_broken: bool,
    /// Moved links point to their new address.
    pub use_new_addresses: bool,
    /// Only these bookmarks (what the list shows); `None` for all of them.
    pub ids: Option<Vec<i64>>,
    /// The main folder's name, for `Arrange::Plan`.
    pub root: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportReport {
    pub exported: usize,
    pub left_out_broken: usize,
    pub new_addresses: usize,
}

/// A folder of the exported file: bookmarks and sub-folders, sorted by name.
#[derive(Default)]
struct Folder<'a> {
    folders: BTreeMap<String, Folder<'a>>,
    links: Vec<(&'a BookmarkItem, String)>,
}

impl<'a> Folder<'a> {
    fn at(&mut self, path: &[String]) -> &mut Folder<'a> {
        path.iter().fold(self, |f, name| f.folders.entry(name.clone()).or_default())
    }
}

pub const BROKEN: &[&str] = &["dead", "soft_dead", "parked"];

pub fn export(conn: &Connection, path: &Path, options: &ExportOptions) -> Result<ExportReport, String> {
    let bookmarks = library::list_bookmarks(conn).map_err(|e| e.to_string())?;
    let sources = library::list_sources(conn).map_err(|e| e.to_string())?;
    let themes = topics::store::themes(conn).map_err(|e| e.to_string())?;
    let plan = plan::export_paths(conn).map_err(|e| e.to_string())?;
    let (html, report) = build(&bookmarks, &sources, &themes, &plan, options);
    std::fs::write(path, html).map_err(|e| format!("Could not write the file: {e}"))?;
    if options.arrange == Arrange::Plan {
        // To find it in the browsers after the import.
        plan::remember_root(conn, &plan::root_name(options.root.as_deref())).map_err(|e| e.to_string())?;
    }
    Ok(report)
}

fn build(
    bookmarks: &[BookmarkItem],
    sources: &[SourceInfo],
    themes: &[topics::store::ThemeInfo],
    plan: &HashMap<i64, Vec<String>>,
    options: &ExportOptions,
) -> (String, ExportReport) {
    let main_folder = plan::root_name(options.root.as_deref());
    let wanted: Option<std::collections::HashSet<i64>> = options.ids.as_ref().map(|ids| ids.iter().copied().collect());
    let topic_place: std::collections::HashMap<i64, [String; 2]> = themes
        .iter()
        .flat_map(|theme| theme.topics.iter().map(move |t| (t.id, [theme.name.clone(), t.name.clone()])))
        .collect();
    let source_name = |id: i64| -> String {
        let Some(s) = sources.iter().find(|s| s.id == id) else { return "Bookmarks".into() };
        if s.is_file_import {
            return s.profile.clone();
        }
        let same_browser = sources.iter().filter(|o| o.browser == s.browser).count();
        if same_browser > 1 { format!("{} · {}", s.browser_label, s.profile) } else { s.browser_label.clone() }
    };

    let mut report = ExportReport { exported: 0, left_out_broken: 0, new_addresses: 0 };
    let mut root = Folder::default();
    for b in bookmarks {
        if wanted.as_ref().is_some_and(|w| !w.contains(&b.id)) {
            continue;
        }
        let status = b.health.as_ref().map(|h| h.status.as_str());
        if options.leave_out_broken && status.is_some_and(|s| BROKEN.contains(&s)) {
            report.left_out_broken += 1;
            continue;
        }
        let mut url = b.url.clone();
        if options.use_new_addresses && status == Some("redirected") {
            if let Some(new) = b.health.as_ref().and_then(|h| h.final_url.clone()) {
                url = new;
                report.new_addresses += 1;
            }
        }
        let path: Vec<String> = match options.arrange {
            Arrange::Topics => match b.topic_id.and_then(|t| topic_place.get(&t)) {
                Some(place) => place.to_vec(),
                None => vec!["Not in a topic".into()],
            },
            Arrange::Plan => {
                let unsorted = || vec![plan::UNSORTED.to_string()];
                std::iter::once(main_folder.clone()).chain(plan.get(&b.id).cloned().unwrap_or_else(unsorted)).collect()
            }
            Arrange::Folders => match b.locations.first() {
                Some(l) => std::iter::once(source_name(l.source_id))
                    .chain(l.folder_path.split('/').filter(|s| !s.is_empty()).map(String::from))
                    .collect(),
                None => Vec::new(),
            },
        };
        root.at(&path).links.push((b, url));
        report.exported += 1;
    }

    let mut out = String::from(
        "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n\
         <!-- Exported by BookmarkMap. Import it in your browser's bookmark manager. -->\n\
         <META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\n\
         <TITLE>Bookmarks</TITLE>\n<H1>Bookmarks</H1>\n",
    );
    write_folder(&mut out, &root, 0);
    (out, report)
}

fn write_folder(out: &mut String, folder: &Folder, depth: usize) {
    let pad = "    ".repeat(depth);
    out.push_str(&format!("{pad}<DL><p>\n"));
    for (name, sub) in &folder.folders {
        out.push_str(&format!("{pad}    <DT><H3>{}</H3>\n", escape(name)));
        write_folder(out, sub, depth + 1);
    }
    let mut links = folder.links.clone();
    links.sort_by_key(|(b, _)| (b.added_at.unwrap_or(i64::MAX), b.id));
    for (b, url) in links {
        let date = b.added_at.map(|ms| format!(" ADD_DATE=\"{}\"", ms / 1000)).unwrap_or_default();
        let title = if b.title.trim().is_empty() { url.as_str() } else { b.title.as_str() };
        out.push_str(&format!("{pad}    <DT><A HREF=\"{}\"{date}>{}</A>\n", escape(&url), escape(title)));
    }
    out.push_str(&format!("{pad}</DL><p>\n"));
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{Health, LocationItem};
    use crate::topics::store::{ThemeInfo, TopicInfo};

    fn bookmark(id: i64, url: &str, title: &str, folder: &str, status: Option<&str>) -> BookmarkItem {
        BookmarkItem {
            id,
            url: url.into(),
            title: title.into(),
            host: String::new(),
            added_at: Some(1_600_000_000_000 + id * 1000),
            first_seen_at: 0,
            locations: vec![LocationItem { source_id: 1, folder_path: folder.into() }],
            health: status.map(|s| Health {
                status: s.into(),
                http_status: None,
                final_url: (s == "redirected").then(|| format!("{url}-new")),
                reason: None,
                rescued_url: None,
                rescue_is_home: false,
                archive_url: None,
                checked_at: 0,
                broke_at: None,
                found_status: None,
            }),
            summary: None,
            topic_id: Some(if id < 3 { 10 } else { 11 }),
        }
    }

    fn sample() -> (Vec<BookmarkItem>, Vec<SourceInfo>, Vec<ThemeInfo>) {
        let bookmarks = vec![
            bookmark(1, "https://pasta.test/a", "Fresh pasta & sauce", "Bookmarks bar/Food", Some("ok")),
            bookmark(2, "https://old.test/", "Gone page", "Bookmarks bar/Food", Some("dead")),
            bookmark(3, "https://moved.test/x", "Moved page", "Other", Some("redirected")),
        ];
        let sources = vec![SourceInfo {
            id: 1,
            browser: "chrome".into(),
            browser_label: "Chrome".into(),
            profile: "Default".into(),
            path: String::new(),
            is_file_import: false,
            enabled: true,
            bookmark_count: 3,
            last_scanned_at: None,
            last_error: None,
        }];
        let topic = |id, name: &str| TopicInfo { id, name: name.into(), keywords: vec![] };
        let themes = vec![ThemeInfo {
            id: 1,
            name: "food · cooking".into(),
            keywords: vec![],
            topics: vec![topic(10, "pasta · sauce"), topic(11, "moving")],
        }];
        (bookmarks, sources, themes)
    }

    #[test]
    fn exports_a_file_browsers_can_read_back() {
        let (bookmarks, sources, themes) = sample();
        let options = ExportOptions { arrange: Arrange::Folders, leave_out_broken: true, use_new_addresses: true, ids: None, root: None };
        let (html, report) = build(&bookmarks, &sources, &themes, &HashMap::new(), &options);
        assert_eq!((report.exported, report.left_out_broken, report.new_addresses), (2, 1, 1));
        let back = crate::sources::html::parse(&html);
        let found: Vec<(&str, &str, &str)> =
            back.iter().map(|b| (b.url.as_str(), b.title.as_str(), b.folder_path.as_str())).collect();
        assert_eq!(
            found,
            [
                ("https://pasta.test/a", "Fresh pasta & sauce", "Chrome/Bookmarks bar/Food"),
                ("https://moved.test/x-new", "Moved page", "Chrome/Other"),
            ]
        );
        assert_eq!(back[0].added_at, Some(1_600_000_001_000));
    }

    #[test]
    fn arranges_by_topic_and_exports_only_the_chosen() {
        let (bookmarks, sources, themes) = sample();
        let options = ExportOptions { arrange: Arrange::Topics, leave_out_broken: false, use_new_addresses: false, ids: Some(vec![2, 3]), root: None };
        let (html, report) = build(&bookmarks, &sources, &themes, &HashMap::new(), &options);
        assert_eq!(report.exported, 2);
        let back = crate::sources::html::parse(&html);
        let found: Vec<(&str, &str)> = back.iter().map(|b| (b.url.as_str(), b.folder_path.as_str())).collect();
        // Folders are sorted by name.
        assert_eq!(found, [("https://moved.test/x", "food · cooking/moving"), ("https://old.test/", "food · cooking/pasta · sauce")]);
    }

    #[test]
    fn puts_the_new_folders_into_one_main_folder() {
        let (bookmarks, sources, themes) = sample();
        let plan = HashMap::from([(1, vec!["Food".to_string(), "Pasta & co".to_string()]), (2, vec!["Food".to_string()])]);
        let options = ExportOptions {
            arrange: Arrange::Plan,
            leave_out_broken: false,
            use_new_addresses: false,
            ids: None,
            root: Some(" My main folder ".into()),
        };
        let (html, report) = build(&bookmarks, &sources, &themes, &plan, &options);
        assert_eq!(report.exported, 3);
        let back = crate::sources::html::parse(&html);
        let mut found: Vec<(&str, &str)> = back.iter().map(|b| (b.url.as_str(), b.folder_path.as_str())).collect();
        found.sort();
        assert_eq!(
            found,
            [
                ("https://moved.test/x", "My main folder/Not sorted yet"),
                ("https://old.test/", "My main folder/Food"),
                ("https://pasta.test/a", "My main folder/Food/Pasta & co"),
            ]
        );
    }
}
