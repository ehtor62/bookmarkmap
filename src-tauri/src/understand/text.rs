//! The text the AI model reads for each bookmark.
//!
//! Folder names are only hints: the user's own title and what the page says
//! about itself come first. The model only reads the first few hundred
//! words, so the most telling parts go first.

use sha2::{Digest, Sha256};
use url::Url;

use crate::normalize;

/// Everything known about one bookmark that says what it is about.
#[derive(Debug, Clone, Default)]
pub struct Material {
    pub id: i64,
    pub url: String,
    pub title: String,
    /// Folder paths like `Bookmarks bar/Recipes/Italian`.
    pub folders: Vec<String>,
    pub page_title: Option<String>,
    pub description: Option<String>,
    pub page_text: String,
}

/// More than the model reads (about 256 tokens), so nothing useful is cut early.
const MAX_INPUT_CHARS: usize = 1200;
const MAX_FOLDER_HINTS: usize = 6;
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
    add(m.description.as_deref().unwrap_or(""));
    add(&folder_hints(&m.folders).join(", "));
    add(&site_words(&m.url));
    add(&m.page_text);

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

/// Top-level containers every browser has; they say nothing about the topic.
fn is_root_container(name: &str) -> bool {
    let lower = name.to_lowercase();
    [
        "bookmark", "lesezeichen", "favorit", "favourite", "favoris", "marque-pages", "segnalibri",
        "marcadores", "speed dial", "schnellwahl",
    ]
    .iter()
    .any(|w| lower.contains(w))
}

fn folder_hints(paths: &[String]) -> Vec<String> {
    let mut hints: Vec<String> = Vec::new();
    for path in paths {
        for (i, name) in path.split('/').enumerate() {
            let name = name.trim();
            if name.is_empty() || (i == 0 && is_root_container(name)) {
                continue;
            }
            if !hints.iter().any(|h| h.eq_ignore_ascii_case(name)) {
                hints.push(name.to_string());
            }
        }
    }
    hints.truncate(MAX_FOLDER_HINTS);
    hints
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
            folders: vec!["Bookmarks bar/Cooking/Italian".into(), "Other bookmarks/Cooking".into()],
            page_title: Some("Fresh Pasta – Example Kitchen".into()),
            description: Some("Make pasta by hand.".into()),
            page_text: "Mix flour and eggs.".into(),
        }
    }

    #[test]
    fn puts_the_most_telling_parts_first() {
        assert_eq!(
            input_text(&material()),
            "Pasta\nFresh Pasta – Example Kitchen\nMake pasta by hand.\nCooking, Italian\n\
             example.com recipes fresh pasta\nMix flour and eggs."
        );
    }

    #[test]
    fn skips_repeats_links_as_titles_and_root_folders() {
        let m = Material {
            url: "https://site.example/".into(),
            title: "https://site.example/".into(),
            folders: vec!["Lesezeichenleiste".into(), "Favorites bar/Work".into()],
            page_title: Some("Site".into()),
            ..Material::default()
        };
        assert_eq!(input_text(&m), "Site\nWork\nsite.example");
    }

    #[test]
    fn long_input_is_cut_and_hash_follows_the_text() {
        let m = Material {
            page_text: "word ".repeat(1000),
            ..material()
        };
        assert_eq!(input_text(&m).chars().count(), MAX_INPUT_CHARS);
        assert_eq!(input_hash("a"), input_hash("a"));
        assert_ne!(input_hash("a"), input_hash("b"));
        assert_eq!(input_hash("a").len(), 32);
    }
}
