//! The text the AI model reads for each bookmark.
//!
//! Only what a bookmark is about counts: its title, what the page says about
//! itself, and words from its address. Folder names are left out on purpose:
//! they are often old, wrong or "New folder", and topics should follow the
//! content, not how things were once filed. The model only reads the first
//! few hundred words, so the most telling parts go first.

use sha2::{Digest, Sha256};
use url::Url;

use crate::linkcheck::page::{shorten, strip_clutter};
use crate::normalize;

/// Everything known about one bookmark that says what it is about.
#[derive(Debug, Clone, Default)]
pub struct Material {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub page_title: Option<String>,
    pub description: Option<String>,
    pub page_text: String,
}

/// More than the model reads (about 256 tokens), so nothing useful is cut early.
const MAX_INPUT_CHARS: usize = 1200;
/// How much of the page's own text is used. Less when the page describes
/// itself: the title and description say best what a page is about, and a
/// long body text makes very different pages look alike.
const BODY_WITH_DESCRIPTION: usize = 250;
const BODY_ALONE: usize = 600;
const MAX_PATH_WORDS: usize = 8;

pub fn input_text(m: &Material) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut add = |part: &str| {
        let part = part.trim();
        let lower = part.to_lowercase();
        // Skip empty parts and repeats (a page title that equals the bookmark title).
        if !part.is_empty() && !parts.iter().any(|p| p.to_lowercase().contains(&lower)) {
            parts.push(part.to_string());
        }
    };

    if !m.title.starts_with("http://") && !m.title.starts_with("https://") {
        add(&m.title);
    }
    add(m.page_title.as_deref().unwrap_or(""));
    let description = strip_clutter(m.description.as_deref().unwrap_or(""));
    add(&description);
    add(&site_words(&m.url));
    let body = if description.is_empty() { BODY_ALONE } else { BODY_WITH_DESCRIPTION };
    add(&shorten(&strip_clutter(&m.page_text), body));

    let text = parts.join("\n");
    match text.char_indices().nth(MAX_INPUT_CHARS) {
        Some((cut, _)) => text[..cut].to_string(),
        None => text,
    }
}

/// A short fingerprint of the input, to notice when a bookmark needs a new embedding.
pub fn input_hash(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The site's name plus readable words from the address:
/// `https://www.example.com/recipes/fresh-pasta` → `example.com recipes fresh pasta`.
fn site_words(raw: &str) -> String {
    let mut words = vec![normalize::display_host(raw)];
    if let Ok(url) = Url::parse(raw) {
        let path_words = url
            .path()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.chars().count() >= 3 && w.chars().all(char::is_alphabetic))
            .filter(|w| !["html", "htm", "php", "aspx", "index", "www"].contains(&w.to_lowercase().as_str()))
            .take(MAX_PATH_WORDS)
            .map(str::to_lowercase);
        words.extend(path_words);
    }
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn material() -> Material {
        Material {
            id: 1,
            url: "https://www.example.com/recipes/fresh-pasta-2019.html".into(),
            title: "Pasta".into(),
            page_title: Some("Fresh Pasta – Example Kitchen".into()),
            description: Some("Make pasta by hand.".into()),
            page_text: "Mix flour and eggs.".into(),
        }
    }

    #[test]
    fn puts_the_most_telling_parts_first() {
        assert_eq!(
            input_text(&material()),
            "Pasta\nFresh Pasta – Example Kitchen\nMake pasta by hand.\n\
             example.com recipes fresh pasta\nMix flour and eggs."
        );
    }

    #[test]
    fn skips_repeats_and_links_as_titles() {
        let m = Material {
            url: "https://site.example/".into(),
            title: "https://site.example/".into(),
            page_title: Some("Site".into()),
            ..Material::default()
        };
        assert_eq!(input_text(&m), "Site\nsite.example");
    }

    #[test]
    fn long_input_is_cut_and_hash_follows_the_text() {
        let m = Material {
            title: "title ".repeat(300),
            page_text: "word ".repeat(1000),
            ..material()
        };
        assert_eq!(input_text(&m).chars().count(), MAX_INPUT_CHARS);
        // The page's own text counts for less when there is a description.
        let body = |description: Option<&str>| {
            let m = Material { description: description.map(String::from), page_text: "word ".repeat(1000), ..material() };
            input_text(&m).matches("word").count()
        };
        assert!(body(Some("A page about pasta")) * 2 < body(None));
        assert_eq!(input_hash("a"), input_hash("a"));
        assert_ne!(input_hash("a"), input_hash("b"));
        assert_eq!(input_hash("a").len(), 32);
    }
}
