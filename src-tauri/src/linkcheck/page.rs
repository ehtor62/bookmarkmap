//! Reading what a page is about: its language, title, description and the
//! start of its visible text. Works on the first part of the page only,
//! which is all the link check downloads.

use encoding_rs::Encoding;

use crate::sources::html::{attribute, decode_entities};

/// Enough text to tell what a page is about; the AI model reads less anyway.
pub(crate) const MAX_TEXT_CHARS: usize = 1500;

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


/// Elements that never have content or a closing tag.
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr",
];

/// Elements around the whole page: never treated as clutter, even when a
/// class says something like "cookie-banner-shown".
const OUTER: &[&str] = &["html", "body", "main", "article"];

/// Roles of page furniture.
const FURNITURE_ROLES: &[&str] = &["navigation", "banner", "contentinfo", "dialog", "alertdialog", "search", "menu", "menubar"];

/// Class or id words of page clutter: cookie banners, "skip to content"
/// links and text meant only for screen readers.
const CLUTTER_NAMES: &[&str] = &[
    "cookie", "consent", "gdpr", "skip-link", "skiplink", "skip-to", "skip_link", "sr-only", "visually-hidden",
    "visuallyhidden", "screen-reader", "screenreader",
];

/// Whether an element (given the inside of its opening tag) is page clutter:
/// hidden, a menu or banner by its role, or a cookie notice or skip link by
/// its class or id.
fn is_clutter(inside: &str) -> bool {
    let hidden = inside
        .split_ascii_whitespace()
        .skip(1)
        .any(|w| w.trim_end_matches('/').eq_ignore_ascii_case("hidden") || w.to_ascii_lowercase().starts_with("hidden="));
    let aria_hidden = attribute(inside, "aria-hidden").is_some_and(|v| v.eq_ignore_ascii_case("true"));
    let role = attribute(inside, "role").is_some_and(|r| FURNITURE_ROLES.contains(&r.to_ascii_lowercase().as_str()));
    let named = ["class", "id"].iter().filter_map(|a| attribute(inside, a)).any(|v| {
        let v = v.to_ascii_lowercase();
        CLUTTER_NAMES.iter().any(|c| v.contains(c))
    });
    hidden || aria_hidden || role || named
}

/// Phrases of "skip to content" links, which sit at the top of most pages.
const SKIP_PHRASES: &[&str] = &[
    "skip to main content",
    "skip to the main content",
    "skip to content",
    "skip to navigation",
    "skip to main navigation",
    "skip to search",
    "skip to footer",
    "skip to main",
    "skip navigation",
    "skip to primary navigation",
    "jump to content",
    "jump to navigation",
    "zum hauptinhalt springen",
    "zum inhalt springen",
    "direkt zum inhalt",
    "zur navigation springen",
    "zur hauptnavigation springen",
    "aller au contenu",
    "passer au contenu",
    "saltar al contenido",
    "vai al contenuto",
    "naar inhoud springen",
];

/// Words of sentences that are about the website, not about the page:
/// cookie notices and "please enable JavaScript".
const CLUTTER_WORDS: &[&str] = &["cookie", "consent", "javascript", "accept all", "alle akzeptieren", "tout accepter"];

/// Removes "skip to content" links, cookie notices and the like from page
/// text. Used on text read from now on and on text already saved.
pub fn strip_clutter(text: &str) -> String {
    let mut out = text.to_string();
    for phrase in SKIP_PHRASES {
        // ASCII lowercasing keeps byte positions, so cuts line up with `out`.
        while let Some(at) = out.to_ascii_lowercase().find(phrase) {
            out.replace_range(at..at + phrase.len(), " ");
        }
    }
    let mut kept = String::new();
    for sentence in out.split_inclusive(['.', '!', '?', '。', '！', '？']) {
        let lower = sentence.to_lowercase();
        if !CLUTTER_WORDS.iter().any(|w| lower.contains(w)) {
            kept.push_str(sentence);
        }
    }
    collapse(&kept)
}

pub fn extract(html: &str) -> PageInfo {
    // ASCII lowercasing keeps byte positions identical to `html`.
    let lower = html.to_ascii_lowercase();
    let mut page = PageInfo::default();
    let mut og_title = None;
    let mut descriptions: [Option<String>; 3] = [None, None, None];
    let mut furniture_depth = 0usize;
    // Inside a clutter element: its tag name and how deep in elements of that name.
    let mut clutter: Option<(String, usize)> = None;
    let mut text = String::new();
    let mut i = 0;

    while i < html.len() && text.len() < MAX_TEXT_CHARS * 3 {
        let lt = lower[i..].find('<').map_or(html.len(), |p| i + p);
        if furniture_depth == 0 && clutter.is_none() {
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
        let opens = !closing && !inside.ends_with('/') && !VOID.contains(&name.as_str());
        if let Some((tag, depth)) = &mut clutter {
            if *tag == name {
                if closing {
                    *depth -= 1;
                } else if opens {
                    *depth += 1;
                }
                if *depth == 0 {
                    clutter = None;
                }
            }
        } else if opens && !OUTER.contains(&name.as_str()) && !RAW.contains(&name.as_str()) && is_clutter(inside) {
            clutter = Some((name.clone(), 1));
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
    page.text = shorten(&strip_clutter(&text), MAX_TEXT_CHARS);
    page
}

/// Plain text, e.g. a `text/plain` page.
pub fn from_plain_text(text: &str) -> PageInfo {
    PageInfo {
        text: shorten(&strip_clutter(text), MAX_TEXT_CHARS),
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
pub(crate) fn language_code(raw: &str) -> Option<String> {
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
    fn leaves_out_skip_links_cookie_banners_and_hidden_text() {
        let page = extract(
            r##"<body class="cookie-banner-shown"><a class="skip-link" href="#main">Skip to content</a>
            <div id="cookie-notice"><p>We use cookies to improve your experience.</p><div><button>OK</button></div></div>
            <span class="sr-only">Menu</span><div hidden>Old text</div><div aria-hidden="true">Icon</div>
            <div role="navigation">Home About</div><img src="a.png"><main><h1>Fresh pasta</h1><p>Mix flour and eggs.</p></main></body>"##,
        );
        assert_eq!(page.text, "Fresh pasta Mix flour and eggs.");
    }

    #[test]
    fn strips_clutter_from_saved_text() {
        assert_eq!(strip_clutter("Skip to main content Fresh pasta. We use cookies on this site. Mix flour."), "Fresh pasta. Mix flour.");
        assert_eq!(strip_clutter("Zum Inhalt springen Frische Pasta"), "Frische Pasta");
        assert_eq!(strip_clutter("Please enable JavaScript to view this page."), "");
        assert_eq!(strip_clutter("Skipping stones on a lake"), "Skipping stones on a lake");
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
