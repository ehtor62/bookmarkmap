//! Naming topics by their most telling words (c-TF-IDF): words that many
//! bookmarks of a topic share, but that are rare in the other topics.
//! For example "python · django · tutorial". Instant, and no extra download.

use std::collections::{HashMap, HashSet};

use url::Url;

use crate::linkcheck::page::strip_clutter;
use crate::understand::text::Material;

/// Words shown in a topic's name.
pub const NAME_WORDS: usize = 3;
/// Words kept per topic (for searching and for the map later).
pub const KEYWORDS: usize = 8;
pub const SEPARATOR: &str = " · ";

/// The distinct words of one bookmark, lowercased, with the spelling used.
pub type Words = HashMap<String, String>;

/// How much of the page text is used for names: its start says most.
const PAGE_TEXT_CHARS: usize = 300;

/// The words that say what a bookmark is about: its titles, description and
/// the start of its page text. Folder names are left out (they are often
/// wrong), and so are website names: "youtube" says nothing about content.
pub fn words(m: &Material) -> Words {
    let mut out = Words::new();
    let mut add = |text: &str| {
        for word in split(text) {
            out.entry(word.to_lowercase()).or_insert(word);
        }
    };
    if !m.title.starts_with("http://") && !m.title.starts_with("https://") {
        add(&m.title);
    }
    add(m.page_title.as_deref().unwrap_or(""));
    add(&strip_clutter(m.description.as_deref().unwrap_or("")));
    let start: String = strip_clutter(&m.page_text).chars().take(PAGE_TEXT_CHARS).collect();
    add(&start);
    if let Some(host) = site_name(&m.url) {
        out.remove(&host);
    }
    out
}

/// Splits text into words worth naming a topic by.
fn split(text: &str) -> Vec<String> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '+' || c == '#'))
        .map(|w| {
            // Keep "c++" and "c#", but not a stray "+" around other words.
            if SHORT_WORDS.contains(&w.to_lowercase().as_str()) { w } else { w.trim_matches(['+', '#']) }
        })
        .filter(|w| {
            let lower = w.to_lowercase();
            let letters = w.chars().filter(|c| c.is_alphabetic()).count();
            (letters >= 3 || SHORT_WORDS.contains(&lower.as_str()))
                && !is_stop_word(&lower)
                && !w.chars().all(|c| c.is_ascii_digit())
        })
        .map(str::to_string)
        .collect()
}

/// The main part of a website's name: "github" for www.github.com.
fn site_name(raw: &str) -> Option<String> {
    let host = Url::parse(raw).ok()?.host_str()?.to_lowercase();
    let labels: Vec<&str> = host.split('.').filter(|l| !["www", "m", "en", "de", "app"].contains(l)).collect();
    let name = match labels.len() {
        0 => return None,
        1 => labels[0],
        // "bbc.co.uk" → "bbc", "docs.python.org" → "python"
        len if len >= 3 && ["co", "com", "org", "net", "gov", "ac"].contains(&labels[len - 2]) => labels[len - 3],
        len => labels[len - 2],
    };
    Some(name.to_string())
}

/// Words that best set each group apart. `groups` lists the bookmarks
/// (indexes into `words`) of each group. Returns up to [`KEYWORDS`] words
/// per group, best first, in their most common spelling.
pub fn keywords(words: &[Words], groups: &[Vec<usize>]) -> Vec<Vec<String>> {
    // How many bookmarks use each word, overall and per group.
    let mut overall: HashMap<&str, f64> = HashMap::new();
    for w in words {
        for key in w.keys() {
            *overall.entry(key).or_default() += 1.0;
        }
    }
    let average_size = groups.iter().map(Vec::len).sum::<usize>() as f64 / groups.len().max(1) as f64;
    groups
        .iter()
        .map(|members| {
            let mut count: HashMap<&str, f64> = HashMap::new();
            let mut spelling: HashMap<&str, HashMap<&str, usize>> = HashMap::new();
            for &i in members {
                for (key, spelt) in &words[i] {
                    *count.entry(key).or_default() += 1.0;
                    *spelling.entry(key).or_default().entry(spelt).or_default() += 1;
                }
            }
            // A word must be shared by a few bookmarks to describe a group. If
            // no word is, two bookmarks sharing it is enough.
            let mut needed = (members.len() as f64 * 0.1).clamp(2.0, 5.0).min(members.len() as f64);
            if !count.values().any(|c| *c >= needed) {
                needed = 2.0_f64.min(members.len() as f64);
            }
            let mut scored: Vec<(&str, f64)> = count
                .iter()
                .filter(|(_, c)| **c >= needed)
                .map(|(w, c)| (*w, c / members.len() as f64 * (1.0 + average_size / overall[w]).ln()))
                .collect();
            scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
            let mut chosen: Vec<&str> = Vec::new();
            for (w, _) in scored {
                if !chosen.iter().any(|c| same_word(c, w)) {
                    chosen.push(w);
                }
                if chosen.len() == KEYWORDS {
                    break;
                }
            }
            chosen.into_iter().map(|w| display(w, &spelling[w])).collect()
        })
        .collect()
}

/// "recipe" and "recipes", or "python" and "python3", count as one word.
fn same_word(a: &str, b: &str) -> bool {
    let (short, long) = if a.chars().count() <= b.chars().count() { (a, b) } else { (b, a) };
    long.starts_with(short) && short.chars().count() >= 4 && long.chars().count() - short.chars().count() <= 3
}

/// The most common spelling (lowercase on a tie, as a "Fresh" at the start
/// of a title says nothing), unless it is all capitals (shouting titles).
fn display(lower: &str, spellings: &HashMap<&str, usize>) -> String {
    let capitals = |s: &str| s.chars().filter(|c| c.is_uppercase()).count();
    let best = spellings
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then(capitals(b.0).cmp(&capitals(a.0))).then(b.0.cmp(a.0)))
        .map_or(lower, |(s, _)| *s);
    let shouting = best.chars().count() > 4 && best.chars().all(|c| !c.is_lowercase());
    if shouting { lower.to_string() } else { best.to_string() }
}

/// A website with at least this many bookmarks...
const BRANDING_MIN_PAGES: usize = 3;
/// ...whose titles share a word this often has that word as its branding.
const BRANDING_SHARE: f64 = 0.6;

/// Removes words that most titles from one website share, like "YouTube"
/// in "… - YouTube": they name the website, not what the page is about.
pub fn drop_site_branding(words: &mut [Words], hosts: &[String]) {
    let mut pages: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, host) in hosts.iter().enumerate() {
        pages.entry(host.as_str()).or_default().push(i);
    }
    for list in pages.values().filter(|l| l.len() >= BRANDING_MIN_PAGES) {
        let mut uses: HashMap<String, usize> = HashMap::new();
        for &i in list {
            for key in words[i].keys() {
                *uses.entry(key.clone()).or_default() += 1;
            }
        }
        let branding: Vec<String> = uses
            .into_iter()
            .filter(|(_, n)| *n as f64 >= list.len() as f64 * BRANDING_SHARE)
            .map(|(w, _)| w)
            .collect();
        for &i in list {
            for w in &branding {
                words[i].remove(w);
            }
        }
    }
}

/// A name from the best few keywords.
pub fn name(keywords: &[String]) -> String {
    keywords.iter().take(NAME_WORDS).cloned().collect::<Vec<_>>().join(SEPARATOR)
}

/// Two-letter words that still say something.
const SHORT_WORDS: &[&str] = &["ai", "ui", "ux", "js", "ml", "vr", "ar", "tv", "3d", "eu", "uk", "c#", "c++", "go", "os", "pc", "db"];

fn is_stop_word(word: &str) -> bool {
    use std::sync::OnceLock;
    static WORDS: OnceLock<HashSet<&'static str>> = OnceLock::new();
    WORDS.get_or_init(|| STOP_WORDS.split_whitespace().collect()).contains(word)
}

/// Common words in the languages most bookmarks are in, plus words that
/// appear on every kind of web page.
const STOP_WORDS: &str = "
the and for with from that this these those your you our are was were will would can could should has have had
not but all any its it's into onto about over under after before between more most less very just also than then
there their they them what when where which who whom why how here out off one two new get got use using used via
only own same such some each other both few many much now per may might must shall upon while within without
yes see make made like via etc ever every first last next best top free online official home page site website
web welcome login log sign signin account index html htm php aspx www http https com org net info blog post posts
article articles news read more view watch video videos click download page pages section default untitled
folder folders ordner neuer dossier nouveau carpeta nueva cartella nuova misc unsorted imported importiert toolbar
der die das und oder mit von für auf aus bei ist sind war wird werden wurde ein eine einer eines einem einen
dem den des im in zu zum zur als auch an am nicht noch nur so wie was wer wo hier dort sich sie er es wir ihr
ihre ihren ihrem unser unsere dein deine ihr bis durch gegen ohne über unter vor nach seit beim vom mehr alle
alles kann können muss müssen soll sollen hat haben hatte gibt gib neue neuen neues startseite willkommen seite
les des une un et ou avec pour par sur dans aux du au est sont été être pas plus tout tous toute toutes nous
vous ils elles leur leurs notre votre accueil bienvenue qui que quoi dont comme mais ses son sa ces cette cet
los las una unos unas el y o con para por sobre en del al es son ser fue no más todo todos nuestra nuestro su sus
inicio bienvenido bienvenida que como pero este esta estos estas
gli il lo la le uno una e o con per su nel nella nei delle della dello degli dei è sono non più tutto tutti
benvenuti questo questa
het een en of met voor van op aan bij uit naar dat dit die zijn wordt worden niet ook meer alle onze jullie
uma um os as e ou com para por em no na nos nas do da dos das é são não mais todos nosso nossa início
";

#[cfg(test)]
mod tests {
    use super::*;

    fn material(url: &str, title: &str) -> Material {
        Material { id: 0, url: url.into(), title: title.into(), ..Default::default() }
    }

    #[test]
    fn words_skip_noise_and_the_site_name() {
        let w = words(&Material {
            page_text: "Rust helps you write fast software.".into(),
            ..material("https://www.github.com/rust-lang/rust", "The Rust Programming Language – Official Home Page 2024 | GitHub")
        });
        let mut keys: Vec<&str> = w.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, vec!["fast", "helps", "language", "programming", "rust", "software", "write"]);
        assert_eq!(w["rust"], "Rust");
    }

    #[test]
    fn site_names() {
        assert_eq!(site_name("https://www.github.com/x").as_deref(), Some("github"));
        assert_eq!(site_name("https://docs.python.org/3/").as_deref(), Some("python"));
        assert_eq!(site_name("https://www.bbc.co.uk/news").as_deref(), Some("bbc"));
        assert_eq!(site_name("https://localhost:8080/").as_deref(), Some("localhost"));
        assert_eq!(site_name("not a link"), None);
    }

    #[test]
    fn names_say_what_sets_a_group_apart() {
        let items = [
            material("https://a.example/1", "Fresh pasta recipe"),
            material("https://b.example/2", "Pasta recipes for beginners"),
            material("https://c.example/3", "Lasagne recipe with fresh pasta"),
            material("https://d.example/4", "Rust tutorial for beginners"),
            material("https://e.example/5", "Learn Rust: ownership tutorial"),
            material("https://f.example/6", "Rust async tutorial"),
        ];
        let all: Vec<Words> = items.iter().map(words).collect();
        let k = keywords(&all, &[vec![0, 1, 2], vec![3, 4, 5]]);
        assert_eq!(name(&k[0]), "pasta · fresh · recipe");
        assert_eq!(name(&k[1]), "Rust · tutorial");
        assert!(!k.concat().iter().any(|w| w == "beginners"), "shared by both groups, so not telling");
        assert!(!k[0].iter().any(|w| w == "recipes"), "same word as recipe");
    }

    #[test]
    fn site_branding_is_dropped() {
        let titles = ["Pasta recipe - VideoSite", "Bike repair - VideoSite", "Alps hiking - VideoSite", "Pasta at home"];
        let hosts: Vec<String> = ["videos.example", "videos.example", "videos.example", "food.example"].map(String::from).to_vec();
        let mut all: Vec<Words> = titles.iter().map(|t| words(&material("https://x.example/", t))).collect();
        drop_site_branding(&mut all, &hosts);
        assert!(!all[0].contains_key("videosite"));
        assert!(all[0].contains_key("pasta") && all[3].contains_key("pasta"));
    }

    #[test]
    fn plural_forms_count_once() {
        assert!(same_word("recipe", "recipes"));
        assert!(same_word("python3", "python"));
        assert!(!same_word("art", "article"));
        assert!(!same_word("java", "javascript"));
    }
}
