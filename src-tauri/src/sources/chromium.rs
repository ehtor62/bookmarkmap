//! Chromium-based browsers (Edge, Chrome, Brave, Opera, Vivaldi, ...).
//!
//! Each profile folder holds a JSON file called `Bookmarks`. Times are
//! microseconds since 1601-01-01 (the Windows epoch), stored as strings.

use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;

use super::{join_folder, subdirs, DiscoveredSource, RawBookmark};

/// Milliseconds between 1601-01-01 and 1970-01-01.
const WINDOWS_EPOCH_OFFSET_MS: i64 = 11_644_473_600_000;

pub fn read(path: &Path) -> Result<Vec<RawBookmark>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("Could not read the bookmarks file: {e}"))?;
    parse(&text)
}

pub fn parse(json: &str) -> Result<Vec<RawBookmark>, String> {
    let doc: Value = serde_json::from_str(json)
        .map_err(|e| format!("The bookmarks file is damaged or in an unknown format: {e}"))?;
    let roots = doc
        .get("roots")
        .and_then(Value::as_object)
        .ok_or("The bookmarks file has no bookmark folders.")?;

    // The well-known top folders first, then anything newer browsers add.
    let mut keys: Vec<&String> = roots.keys().collect();
    keys.sort_by_key(|k| match k.as_str() {
        "bookmark_bar" => 0,
        "other" => 1,
        "synced" => 2,
        _ => 3,
    });

    let mut out = Vec::new();
    for key in keys {
        let node = &roots[key.as_str()];
        if node.is_object() {
            let name = node_name(node).unwrap_or_else(|| default_root_name(key));
            walk(node, &name, &mut out);
        }
    }
    Ok(out)
}

fn walk(folder: &Value, path: &str, out: &mut Vec<RawBookmark>) {
    let Some(children) = folder.get("children").and_then(Value::as_array) else {
        return;
    };
    for child in children {
        match child.get("type").and_then(Value::as_str) {
            Some("url") => {
                if let Some(url) = child.get("url").and_then(Value::as_str) {
                    out.push(RawBookmark {
                        url: url.to_string(),
                        title: node_name(child).unwrap_or_default(),
                        folder_path: path.to_string(),
                        added_at: child
                            .get("date_added")
                            .and_then(Value::as_str)
                            .and_then(chrome_time),
                    });
                }
            }
            Some("folder") => {
                let name = node_name(child).unwrap_or_else(|| "Untitled folder".into());
                walk(child, &join_folder(path, &name), out);
            }
            _ => {}
        }
    }
}

fn node_name(node: &Value) -> Option<String> {
    node.get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn default_root_name(key: &str) -> String {
    match key {
        "bookmark_bar" => "Bookmarks bar".into(),
        "other" => "Other bookmarks".into(),
        "synced" => "Mobile bookmarks".into(),
        other => other.to_string(),
    }
}

/// Converts a Chromium timestamp to unix milliseconds.
pub fn chrome_time(raw: &str) -> Option<i64> {
    let micros: i64 = raw.trim().parse().ok()?;
    let ms = micros / 1000 - WINDOWS_EPOCH_OFFSET_MS;
    (micros > 0 && ms > 0).then_some(ms)
}

/// Adds every profile with a `Bookmarks` file under a browser's "User Data"
/// folder. Opera keeps its single profile directly in that folder.
pub fn discover_profiles(browser: &'static str, user_data: &Path, out: &mut Vec<DiscoveredSource>) {
    if !user_data.is_dir() {
        return;
    }
    if user_data.join("Bookmarks").is_file() {
        out.push(DiscoveredSource {
            browser,
            profile: "Default".into(),
            path: user_data.join("Bookmarks"),
        });
    }
    let names = profile_names(user_data);
    for dir in subdirs(user_data) {
        let folder = dir.file_name().unwrap_or_default().to_string_lossy().to_string();
        if folder == "System Profile" || folder == "Guest Profile" {
            continue;
        }
        let file = dir.join("Bookmarks");
        if file.is_file() {
            out.push(DiscoveredSource {
                browser,
                profile: names.get(&folder).cloned().unwrap_or(folder),
                path: file,
            });
        }
    }
}

/// The names users gave their profiles, from the browser's `Local State` file.
fn profile_names(user_data: &Path) -> HashMap<String, String> {
    let Ok(text) = std::fs::read_to_string(user_data.join("Local State")) else {
        return HashMap::new();
    };
    let Ok(doc) = serde_json::from_str::<Value>(&text) else {
        return HashMap::new();
    };
    doc.pointer("/profile/info_cache")
        .and_then(Value::as_object)
        .map(|cache| {
            cache
                .iter()
                .filter_map(|(dir, info)| {
                    let name = info.get("name")?.as_str()?.trim();
                    (!name.is_empty()).then(|| (dir.clone(), name.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "checksum": "x",
      "roots": {
        "bookmark_bar": {
          "name": "Favorites bar", "type": "folder",
          "children": [
            { "type": "url", "name": "Rust", "url": "https://www.rust-lang.org/",
              "date_added": "13300000000000000" },
            { "type": "folder", "name": "Recipes", "children": [
              { "type": "url", "name": "Pasta", "url": "https://pasta.example/", "date_added": "0" }
            ]}
          ]
        },
        "other": { "name": "", "type": "folder", "children": [
          { "type": "url", "name": "Old", "url": "https://old.example/" }
        ]},
        "synced": { "name": "Mobile bookmarks", "type": "folder", "children": [] }
      },
      "version": 1
    }"#;

    #[test]
    fn reads_folders_titles_and_dates() {
        let items = parse(SAMPLE).unwrap();
        assert_eq!(items.len(), 3);

        assert_eq!(items[0].title, "Rust");
        assert_eq!(items[0].folder_path, "Favorites bar");
        // 13300000000000000 µs since 1601 = unix 1655526400000 ms (June 2022)
        assert_eq!(items[0].added_at, Some(1_655_526_400_000));

        assert_eq!(items[1].folder_path, "Favorites bar/Recipes");
        assert_eq!(items[1].added_at, None);

        assert_eq!(items[2].folder_path, "Other bookmarks");
    }

    #[test]
    fn rejects_broken_files() {
        assert!(parse("not json").is_err());
        assert!(parse("{}").is_err());
    }
}
