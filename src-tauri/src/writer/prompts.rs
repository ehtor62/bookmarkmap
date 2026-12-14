//! What the writing AI is asked, and tidying up its answers. Small models
//! follow worked examples much better than instructions alone; the examples
//! include German pages, so names come out in English.

use sha2::{Digest, Sha256};

use super::engine::Prompt;
use super::model::MODEL_ID;

/// Changing a prompt changes this, so names and summaries are written anew.
const PROMPT_VERSION: &str = "1";

pub const TOPIC: Prompt = Prompt {
    instructions: "You name groups of bookmarks. Reply with a short English name (2 to 4 words) for what the \
                   bookmarks have in common, like a good folder name. Translate if the pages are in another \
                   language. Never copy a single page title. Reply with the name only.",
    examples: &[
        (
            "Common words: python, pandas, dataframe, numpy, csv\nTitles:\n- pandas.DataFrame.merge — pandas documentation\n- Reading CSV files with NumPy\n- 10 minutes to pandas",
            "Python data analysis",
        ),
        (
            "Common words: garten, tomaten, pflanzen, beet, gießen\nTitles:\n- Tomaten pflanzen: So geht es\n- Hochbeet anlegen für Anfänger\n- Wann gießt man Gemüse?",
            "Vegetable gardening",
        ),
    ],
};

/// A second, tiny step: small models sometimes keep a German name although
/// asked for English.
pub const ENGLISH: Prompt = Prompt {
    instructions: "Translate the folder name into natural English. If it is English already, repeat it \
                   unchanged. Keep product and brand names. Reply with the name only.",
    examples: &[
        ("Steuererklärung und Finanzamt", "Tax returns"),
        ("Python data analysis", "Python data analysis"),
        ("Deutschlandticket und Bahnfahren", "Deutschlandticket and train travel"),
        ("Wanderungen in den Alpen", "Hiking in the Alps"),
    ],
};

pub const THEME: Prompt = Prompt {
    instructions: "You name a broad area that several topics belong to. Reply with a short English name \
                   (1 to 3 words) covering all of them, like a top-level folder. Reply with the name only.",
    examples: &[
        ("Topics:\n- Python data analysis\n- Rust async programming\n- Git branching\n- Web design basics", "Programming"),
        ("Topics:\n- Pasta recipes\n- Vegetable gardening\n- Baking bread", "Food and garden"),
    ],
};

pub const SUMMARY: Prompt = Prompt {
    instructions: "You describe bookmarked web pages. Reply with one short English sentence (at most 20 \
                   words) saying what the page offers, even if it is in another language. Start with the \
                   content itself, never with \"This page\". Reply with the sentence only.",
    examples: &[(
        "Title: Kuchen ohne Backen: 25 einfache Rezepte\nText: Kuchen ohne Backen sind perfekt für heiße Sommertage. Ob Käsekuchen, Schokoladentorte oder Obstkuchen – diese Rezepte gelingen ohne Ofen.",
        "25 easy no-bake cakes for hot days, from cheesecake to chocolate and fruit tarts.",
    )],
};

/// Longest answers, in tokens.
pub const NAME_TOKENS: usize = 16;
pub const SUMMARY_TOKENS: usize = 60;

/// Titles shown per topic.
pub const TITLES_PER_TOPIC: usize = 8;
const TITLE_CHARS: usize = 90;

fn cut(s: &str, max: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    match s.char_indices().nth(max) {
        None => s,
        Some((at, _)) => format!("{}…", s[..at].trim_end()),
    }
}

pub fn topic_question(keywords: &[String], titles: &[String]) -> String {
    let mut q = format!("Common words: {}\nTitles:", keywords.iter().take(6).cloned().collect::<Vec<_>>().join(", "));
    for t in titles.iter().filter(|t| !t.trim().is_empty()).take(TITLES_PER_TOPIC) {
        q += &format!("\n- {}", cut(t, TITLE_CHARS));
    }
    q
}

pub fn theme_question(topic_names: &[String]) -> String {
    let mut q = "Topics:".to_string();
    for n in topic_names.iter().take(12) {
        q += &format!("\n- {n}");
    }
    q
}

/// `None` when there is too little to go on.
pub fn summary_question(title: &str, description: Option<&str>, text: &str) -> Option<String> {
    let description = description.map(str::trim).filter(|d| !d.is_empty());
    let text = text.trim();
    if description.is_none() && text.chars().count() < 80 {
        return None;
    }
    let mut q = format!("Title: {}", cut(title, 150));
    if let Some(d) = description {
        q += &format!("\nDescription: {}", cut(d, 300));
    }
    if !text.is_empty() {
        q += &format!("\nText: {}", cut(text, 700));
    }
    Some(q)
}

/// Key under which an answer is kept: model, prompt and question.
pub fn key(kind: &str, question: &str) -> String {
    let mut h = Sha256::new();
    for part in [MODEL_ID, PROMPT_VERSION, kind, question] {
        h.update(part.as_bytes());
        h.update([0]);
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The first line, without quotes, labels or a final full stop. `None` if
/// it doesn't look like a name.
pub fn clean_name(answer: &str) -> Option<String> {
    let line = answer.lines().map(str::trim).find(|l| !l.is_empty())?;
    const LABELS: [&str; 5] = ["name", "topic", "theme", "answer", "folder"];
    let line = line
        .split_once(':')
        .filter(|(label, _)| LABELS.contains(&label.trim().to_lowercase().as_str()))
        .map_or(line, |(_, rest)| rest);
    let name = line.trim().trim_matches(|c: char| "\"'“”„*`.".contains(c)).trim();
    let words = name.split_whitespace().count();
    if name.is_empty() || words > 6 || name.chars().count() > 48 {
        return None;
    }
    let mut chars = name.chars();
    let first = chars.next()?;
    Some(first.to_uppercase().chain(chars).collect())
}

/// Writes a name with `ask` (the model), then makes sure it is English.
/// `None` if the answer didn't look like a name.
pub fn write_name(
    mut ask: impl FnMut(&Prompt, &str, usize) -> Result<String, String>,
    prompt: &Prompt,
    question: &str,
) -> Result<Option<String>, String> {
    let Some(name) = clean_name(&ask(prompt, question, NAME_TOKENS)?) else { return Ok(None) };
    let english = clean_name(&ask(&ENGLISH, &name, NAME_TOKENS)?);
    Ok(Some(english.unwrap_or(name)))
}

/// One sentence, ending with a full stop.
pub fn clean_summary(answer: &str) -> Option<String> {
    let text = answer.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = text.trim().trim_matches(|c: char| "\"“”„*".contains(c)).trim();
    if text.chars().count() < 12 {
        return None;
    }
    let text = cut(text, 220);
    Some(if text.ends_with(['.', '!', '?', '…']) { text } else { format!("{text}.") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_tidied_or_refused() {
        assert_eq!(clean_name("\"pasta recipes.\"\n").as_deref(), Some("Pasta recipes"));
        assert_eq!(clean_name("Name: Alpine hiking").as_deref(), Some("Alpine hiking"));
        assert_eq!(clean_name("\n**Tax returns**").as_deref(), Some("Tax returns"));
        assert_eq!(clean_name("Kubernetes: a practical guide").as_deref(), Some("Kubernetes: a practical guide"));
        assert_eq!(clean_name(""), None);
        assert_eq!(clean_name("This is a long sentence explaining that these bookmarks are all about many things"), None);
    }

    #[test]
    fn summaries_are_one_tidy_sentence() {
        assert_eq!(clean_summary(" 25 easy no-bake cakes\n for hot days ").as_deref(), Some("25 easy no-bake cakes for hot days."));
        assert_eq!(clean_summary("Too short"), None);
    }

    #[test]
    fn questions_hold_what_the_model_needs() {
        let q = topic_question(&["pasta".into(), "sauce".into()], &["  Carbonara  wie in Rom ".into(), "".into()]);
        assert_eq!(q, "Common words: pasta, sauce\nTitles:\n- Carbonara wie in Rom");
        assert!(summary_question("T", None, "short").is_none(), "too little to summarise");
        assert!(summary_question("T", Some("A description"), "").is_some());
        assert_ne!(key("topic", "a"), key("topic", "b"));
        assert_ne!(key("topic", "a"), key("theme", "a"));
    }
}
