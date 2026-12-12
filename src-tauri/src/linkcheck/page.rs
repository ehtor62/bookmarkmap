//! Reading what a page is about: its language, title, description and the
//! start of its visible text. Works on the first part of the page only,
//! which is all the link check downloads.

use encoding_rs::Encoding;

use crate::sources::html::{attribute, decode_entities};

/// Enough text to tell what a page is about; the AI model reads less anyway.
const MAX_TEXT_CHARS: usize = 1500;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PageInfo {
    /// Main language code, such as `en` or `de`.
    pub lang: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    /// The start of the visible text, without menus, headers and footers.
    pub text: String,
}

/// Turns the downloaded bytes into text, using the character set the server
/// or the page names (old pages often aren't UTF-8).
pub fn decode(bytes: &[u8], content_type: Option<&str>) -> String {
    let label_after = |s: &str| {
        let lower = s.to_ascii_lowercase();
        let start = lower.find("charset=")? + "charset=".len();
        let rest = lower[start..].trim_start_matches(['"', '\'']);
        let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).unwrap_or(rest.len());
        Encoding::for_label(rest[..end].as_bytes())
    };
    let from_header = content_type.and_then(label_after);
    let from_page = || {
        let start = &bytes[..bytes.len().min(4096)];
        label_after(&String::from_utf8_lossy(start))
    };
    let encoding = from_header.or_else(from_page).unwrap_or(encoding_rs::UTF_8);
    // `decode` also honours a byte-order mark if there is one.
    encoding.decode(bytes).0.into_owned()
}

/// Elements whose content is code or markup, never readable text.
const RAW: &[&str] = &["script", "style", "noscript", "template", "textarea", "svg", "math"];

/// Page furniture repeated on every page of a site: it says nothing about
/// this particular page.
const FURNITURE: &[&str] = &["nav", "header", "footer", "aside", "form", "button", "select", "dialog"];

/// Inline elements: no space is added around them, so `wor<b>d</b>` stays one word.
const INLINE: &[&str] = &[
    "a", "abbr", "b", "bdi", "bdo", "cite", "code", "data", "dfn", "em", "i", "kbd", "mark", "q", "s",
    "samp", "small", "span", "strong", "sub", "sup", "time", "u", "var", "wbr",
];

pub fn extract(html: &str) -> PageInfo {
    // ASCII lowercasing keeps byte positions identical to `html`.
    let lower = html.to_ascii_lowercase();
    let mut page = PageInfo::default();
    let mut og_title = None;
    let mut descriptions: [Option<String>; 3] = [None, None, None];
    let mut furniture_depth = 0usize;
    let mut text = String::new();
    let mut i = 0;

    while i < html.len() && text.len() < MAX_TEXT_CHARS * 3 {
        let lt = lower[i..].find('<').map_or(html.len(), |p| i + p);
        if furniture_depth == 0 {
            text.push_str(&decode_entities(&html[i..lt]));
        }
        if lt >= html.len() {
            break;
        }
        if lower[lt..].starts_with("<!--") {
            i = lower[lt..].find("-->").map_or(html.len(), |p| lt + p + 3);
            continue;
        }
        let Some(gt) = lower[lt..].find('>').map(|p| lt + p) else {
            break;
        };
        let inside = &html[lt + 1..gt];
        let closing = inside.starts_with('/');
        let name: String = lower[lt + 1..gt]
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect();
        i = gt + 1;

        if name.is_empty() {
            continue; // `<!DOCTYPE>`, `<?xml>`, or a stray `<`
        }
        if !closing && name == "html" {
            page.lang = attribute(inside, "lang").and_then(|l| language_code(&l));
        } else if !closing && name == "title" {
            let end = lower[i..].find("</title").map_or(html.len(), |p| i + p);
            if page.title.is_none() {
                page.title = clean(&decode_entities(&html[i..end]));
            }
            i = end;
        } else if !closing && name == "meta" {
            let key = attribute(inside, "name")
                .or_else(|| attribute(inside, "property"))
                .map(|k| k.to_ascii_lowercase());
            let content = attribute(inside, "content").and_then(|c| clean(&c));
            match key.as_deref() {
                Some("description") => descriptions[0] = descriptions[0].take().or(content),
                Some("og:description") => descriptions[1] = descriptions[1].take().or(content),
                Some("twitter:description") => descriptions[2] = descriptions[2].take().or(content),
                Some("og:title") => og_title = og_title.or(content),
                _ => {}
            }
        } else if !closing && RAW.contains(&name.as_str()) && !inside.ends_with('/') {
            let close = format!("</{name}");
            i = lower[i..].find(&close).map_or(html.len(), |p| i + p);
        } else if FURNITURE.contains(&name.as_str()) {
            if closing {
                furniture_depth = furniture_depth.saturating_sub(1);
            } else if !inside.ends_with('/') {
                furniture_depth += 1;
            }
        } else if !INLINE.contains(&name.as_str()) {
            text.push(' ');
        }
    }

    page.title = page.title.or(og_title);
    page.description = descriptions.into_iter().flatten().next();
    page.text = shorten(&collapse(&text), MAX_TEXT_CHARS);
    page
}

/// Plain text, e.g. a `text/plain` page.
pub fn from_plain_text(text: &str) -> PageInfo {
    PageInfo {
        text: shorten(&collapse(text), MAX_TEXT_CHARS),
        ..PageInfo::default()
    }
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clean(s: &str) -> Option<String> {
    let c = collapse(s);
    (!c.is_empty()).then_some(shorten(&c, 500))
}

/// Cuts after `max` characters, at the end of a word.
pub(crate) fn shorten(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        None => s.to_string(),
        Some((cut, _)) => {
            let head = &s[..cut];
            let head = head.rfind(' ').map_or(head, |space| &head[..space]);
            format!("{}…", head.trim_end_matches([',', ';', ':', '-', ' ']))
        }
    }
}

/// `en-US` → `en`.
fn language_code(raw: &str) -> Option<String> {
    let code = raw.trim().split(['-', '_']).next()?.to_ascii_lowercase();
    ((2..=3).contains(&code.len()) && code.chars().all(|c| c.is_ascii_alphabetic())).then_some(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<!DOCTYPE html>
<html lang="de-DE"><head>
<meta charset="utf-8">
<title> Pasta &amp; Sauce
  – Rezepte </title>
<meta property="og:title" content="Ignored, the title wins">
<meta name="description" content="Frische Pasta selbst machen.">
<meta property="og:description" content="Second choice">
<style>body { color: red } </style>
<script>if (a < b) { document.write("<p>not text</p>") }</script>
</head><body>
<header><nav><a href="/">Home</a> <a href="/about">About</a></nav></header>
<!-- a comment <p>hidden</p> -->
<main><h1>Pasta</h1><p>Mehl und Eier mi<b>sch</b>en.</p><ul><li>200 g Mehl</li><li>2 Eier</li></ul>
<form><button>Subscribe</button></form><p>Ruhen lassen.</p></main>
<footer>© 2024 Example</footer>
</body></html>"#;

    #[test]
    fn reads_title_description_language_and_text() {
        let page = extract(PAGE);
        assert_eq!(page.lang.as_deref(), Some("de"));
        assert_eq!(page.title.as_deref(), Some("Pasta & Sauce – Rezepte"));
        assert_eq!(page.description.as_deref(), Some("Frische Pasta selbst machen."));
        assert_eq!(page.text, "Pasta Mehl und Eier mischen. 200 g Mehl 2 Eier Ruhen lassen.");
    }

    #[test]
    fn falls_back_to_open_graph() {
        let page = extract(r#"<meta property="og:title" content="OG title"><meta name="twitter:description" content="Tweet text">"#);
        assert_eq!(page.title.as_deref(), Some("OG title"));
        assert_eq!(page.description.as_deref(), Some("Tweet text"));
        assert_eq!(extract("<html><body><script>x()</script></body></html>"), PageInfo::default());
    }

    #[test]
    fn copes_with_cut_off_and_broken_pages() {
        let page = extract("<html><body><p>Start of a long page that was cut <b");
        assert_eq!(page.text, "Start of a long page that was cut");
        let page = extract("<p>unclosed <script>never ends");
        assert_eq!(page.text, "unclosed");
        let page = extract("a < b and c > d");
        assert!(page.text.starts_with('a'));
    }

    #[test]
    fn long_text_is_cut_at_a_word() {
        let long = "word ".repeat(1000);
        let page = from_plain_text(&long);
        assert!(page.text.chars().count() <= MAX_TEXT_CHARS + 1);
        assert!(page.text.ends_with("word…"));
    }

    #[test]
    fn decodes_old_character_sets() {
        // "Größe" in Windows-1252
        let bytes = b"<meta charset=\"windows-1252\"><title>Gr\xf6\xdfe</title>";
        assert_eq!(extract(&decode(bytes, None)).title.as_deref(), Some("Größe"));
        let bytes = b"<title>Gr\xf6\xdfe</title>";
        assert_eq!(
            extract(&decode(bytes, Some("text/html; charset=ISO-8859-1"))).title.as_deref(),
            Some("Größe")
        );
        assert_eq!(decode("Größe".as_bytes(), Some("text/html")), "Größe");
    }
}
