//! Exported bookmark files in the "Netscape bookmark" HTML format, which every
//! browser can export and import:
//!
//! ```html
//! <DL><p>
//!   <DT><H3 ADD_DATE="1600000000">Recipes</H3>
//!   <DL><p>
//!     <DT><A HREF="https://pasta.example/" ADD_DATE="1600000000">Pasta</A>
//!   </DL><p>
//! </DL><p>
//! ```
//!
//! The format is not valid HTML (tags are never closed), so instead of a full
//! HTML parser this reads the few tags that matter, in order.

use std::path::Path;

use super::RawBookmark;

pub fn read(path: &Path) -> Result<Vec<RawBookmark>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Could not read the file: {e}"))?;
    let text = String::from_utf8_lossy(&bytes);
    let items = parse(&text);
    if items.is_empty() && !text.to_ascii_lowercase().contains("<a ") {
        return Err("This file contains no bookmarks. Export bookmarks from your browser as an HTML file and choose that file.".into());
    }
    Ok(items)
}

pub fn parse(text: &str) -> Vec<RawBookmark> {
    // ASCII lowercasing keeps byte positions, so indexes work in both strings.
    let lower = text.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut folders: Vec<Option<String>> = Vec::new();
    let mut pending_folder: Option<String> = None;
    let mut pos = 0;

    while let Some(offset) = lower[pos..].find('<') {
        let start = pos + offset;
        let Some(tag_end) = lower[start..].find('>').map(|i| start + i) else {
            break;
        };
        let tag = &lower[start + 1..tag_end];
        let name: String = tag
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '/')
            .collect();
        pos = tag_end + 1;

        match name.as_str() {
            "h3" => {
                let (inner, next) = inner_text(text, &lower, pos, "</h3");
                pending_folder = Some(inner);
                pos = next;
            }
            "dl" => folders.push(pending_folder.take()),
            "/dl" => {
                folders.pop();
            }
            "a" => {
                let attrs = &text[start + 1..tag_end];
                let (title, next) = inner_text(text, &lower, pos, "</a");
                pos = next;
                if let Some(url) = attribute(attrs, "href") {
                    let folder_path = folders
                        .iter()
                        .flatten()
                        .filter(|f| !f.is_empty())
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("/");
                    out.push(RawBookmark {
                        url,
                        title,
                        folder_path,
                        added_at: attribute(attrs, "add_date").and_then(|d| parse_date(&d)),
                    });
                }
            }
            _ => {}
        }
    }
    out
}

/// The decoded text between `from` and the closing tag, and the position after it.
fn inner_text(text: &str, lower: &str, from: usize, close: &str) -> (String, usize) {
    let end = lower[from..].find(close).map_or(text.len(), |i| from + i);
    let raw = &text[from..end];
    // Drop any tags nested in the title, then decode entities.
    let mut plain = String::with_capacity(raw.len());
    let mut in_tag = false;
    for c in raw.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => plain.push(c),
            _ => {}
        }
    }
    let next = lower[end..].find('>').map_or(text.len(), |i| end + i + 1);
    (decode_entities(plain.trim()), next)
}

/// Reads one attribute (case-insensitive name) from a tag's inside.
pub(crate) fn attribute(tag: &str, wanted: &str) -> Option<String> {
    let bytes = tag.as_bytes();
    let mut i = 0;
    // Skip the tag name.
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        let name = &tag[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = None;
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let quote = bytes[i];
                let value_start = i + 1;
                i = value_start;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                value = Some(&tag[value_start..i.min(tag.len())]);
                i += 1;
            } else {
                let value_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                value = Some(&tag[value_start..i]);
            }
        }
        if name.eq_ignore_ascii_case(wanted) {
            return value.map(decode_entities);
        }
    }
    None
}

/// `ADD_DATE` is usually seconds since 1970, but some tools write
/// milliseconds or microseconds.
fn parse_date(raw: &str) -> Option<i64> {
    let n: i64 = raw.trim().parse().ok()?;
    let ms = match n {
        n if n <= 0 => return None,
        n if n > 100_000_000_000_000 => n / 1000, // microseconds
        n if n > 100_000_000_000 => n,            // milliseconds
        n => n * 1000,                            // seconds
    };
    Some(ms)
}

pub(crate) fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let decoded = rest.find(';').filter(|&semi| semi <= 10).and_then(|semi| {
            let entity = &rest[1..semi];
            let ch = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                e if e.starts_with("#x") || e.starts_with("#X") => {
                    u32::from_str_radix(&e[2..], 16).ok().and_then(char::from_u32)
                }
                e if e.starts_with('#') => e[1..].parse().ok().and_then(char::from_u32),
                _ => None,
            };
            ch.map(|c| (c, semi + 1))
        });
        match decoded {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1>
<META HTTP-EQUIV="Content-Type" CONTENT="text/html; charset=UTF-8">
<TITLE>Bookmarks</TITLE>
<H1>Bookmarks</H1>
<DL><p>
    <DT><H3 ADD_DATE="1600000000" PERSONAL_TOOLBAR_FOLDER="true">Bookmarks bar</H3>
    <DL><p>
        <DT><A HREF="https://www.rust-lang.org/" ADD_DATE="1600000000" ICON="data:image/png;base64,AAA">Rust &amp; friends</A>
        <DT><H3>Recipes</H3>
        <DL><p>
            <DT><A href='https://pasta.example/?a=1&amp;b=2' add_date="1600000000000">Pasta &#8211; fresh</A>
        </DL><p>
    </DL><p>
    <DT><A HREF="https://top.example/">Top level</A>
</DL><p>"#;

    #[test]
    fn reads_nested_folders() {
        let items = parse(SAMPLE);
        assert_eq!(items.len(), 3);

        assert_eq!(items[0].url, "https://www.rust-lang.org/");
        assert_eq!(items[0].title, "Rust & friends");
        assert_eq!(items[0].folder_path, "Bookmarks bar");
        assert_eq!(items[0].added_at, Some(1_600_000_000_000));

        assert_eq!(items[1].url, "https://pasta.example/?a=1&b=2");
        assert_eq!(items[1].title, "Pasta \u{2013} fresh");
        assert_eq!(items[1].folder_path, "Bookmarks bar/Recipes");
        assert_eq!(items[1].added_at, Some(1_600_000_000_000), "milliseconds detected");

        assert_eq!(items[2].folder_path, "");
        assert_eq!(items[2].added_at, None);
    }

    #[test]
    fn decodes_entities() {
        assert_eq!(decode_entities("a &amp; b &lt;c&gt; &#65;&#x42; & d"), "a & b <c> AB & d");
    }
}
