//! Running the chat model on the processor (pure Rust, with candle).
//!
//! Each request is a fixed part (instructions and worked examples) and a
//! question. The fixed part is read once and its state kept, so each
//! further question only costs its own few dozen words.

use std::collections::HashMap;
use std::path::Path;

use candle_core::quantized::gguf_file;
use candle_core::{Device, Tensor};
use candle_transformers::models::quantized_qwen3::ModelWeights;
use tokenizers::Tokenizer;

use super::model::FILES;

/// A conversation: instructions, then worked examples (question, answer).
pub struct Prompt<'a> {
    pub instructions: &'a str,
    pub examples: &'a [(&'a str, &'a str)],
}

pub struct Engine {
    device: Device,
    model: ModelWeights,
    tokenizer: Tokenizer,
    stop: Vec<u32>,
    /// The model's state after each fixed part, and how many tokens it took.
    prepared: HashMap<String, (ModelWeights, usize)>,
}

fn err(e: impl std::fmt::Display) -> String {
    format!("The writing AI could not run: {e}")
}

/// Qwen3 writes its reasoning between these first; an empty pair skips it.
const NO_THINKING: &str = "<think>\n\n</think>\n\n";

fn turn(role: &str, text: &str) -> String {
    format!("<|im_start|>{role}\n{text}<|im_end|>\n")
}

impl Engine {
    /// Loads the model (about five seconds and 1.2 GB of memory).
    pub fn load(dir: &Path) -> Result<Self, String> {
        let device = Device::Cpu;
        let mut file = std::fs::File::open(dir.join(FILES[0].local)).map_err(err)?;
        let content = gguf_file::Content::read(&mut file).map_err(err)?;
        let model = ModelWeights::from_gguf(content, &mut file, &device).map_err(err)?;
        let tokenizer = Tokenizer::from_file(dir.join(FILES[1].local)).map_err(err)?;
        let stop = ["<|im_end|>", "<|endoftext|>"].iter().filter_map(|t| tokenizer.token_to_id(t)).collect();
        Ok(Self { device, model, tokenizer, stop, prepared: HashMap::new() })
    }

    fn tokens(&self, text: &str) -> Result<Vec<u32>, String> {
        Ok(self.tokenizer.encode(text, false).map_err(err)?.get_ids().to_vec())
    }

    /// Runs `tokens` through `model` starting at `offset`; the next-token scores.
    fn feed(&self, model: &mut ModelWeights, tokens: &[u32], offset: usize) -> Result<Tensor, String> {
        let input = Tensor::new(tokens, &self.device).and_then(|t| t.unsqueeze(0)).map_err(err)?;
        model.forward(&input, offset).and_then(|l| l.squeeze(0)).map_err(err)
    }

    fn best(logits: &Tensor) -> Result<u32, String> {
        logits.argmax(0).and_then(|t| t.to_scalar::<u32>()).map_err(err)
    }

    /// The model's answer to `question`, at most `max_tokens` long.
    pub fn answer(&mut self, prompt: &Prompt, question: &str, max_tokens: usize) -> Result<String, String> {
        let mut fixed = turn("system", prompt.instructions);
        for (q, a) in prompt.examples {
            fixed += &turn("user", q);
            fixed += &turn("assistant", &format!("{NO_THINKING}{a}"));
        }
        if !self.prepared.contains_key(&fixed) {
            let tokens = self.tokens(&fixed)?;
            let mut model = self.model.clone();
            self.feed(&mut model, &tokens, 0)?;
            self.prepared.insert(fixed.clone(), (model, tokens.len()));
        }
        let (base, offset) = &self.prepared[&fixed];
        let (mut model, mut offset) = (base.clone(), *offset);

        let asked = self.tokens(&format!("{}<|im_start|>assistant\n{NO_THINKING}", turn("user", question)))?;
        let mut next = Self::best(&self.feed(&mut model, &asked, offset)?)?;
        offset += asked.len();
        let mut out = Vec::new();
        while !self.stop.contains(&next) && out.len() < max_tokens {
            out.push(next);
            next = Self::best(&self.feed(&mut model, &[next], offset)?)?;
            offset += 1;
        }
        self.tokenizer.decode(&out, true).map_err(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::writer::prompts::{self, clean_summary};
    use std::time::Instant;

    /// Needs the downloaded model: set `BOOKMARKMAP_WRITER_DIR` to its folder.
    #[test]
    #[ignore]
    fn writes_names_and_summaries() {
        let dir = std::env::var("BOOKMARKMAP_WRITER_DIR").expect("set BOOKMARKMAP_WRITER_DIR");
        let t = Instant::now();
        let mut engine = Engine::load(Path::new(&dir)).unwrap();
        println!("loaded in {:.1}s", t.elapsed().as_secs_f32());

        let topics: [(&[&str], &[&str]); 4] = [
            (&["pasta", "rezept", "sauce", "tomaten", "nudeln"], &["Spaghetti alla puttanesca – Chefkoch", "Easy tomato sauce recipe", "Pasta selber machen: Nudelteig", "Carbonara wie in Rom"]),
            (&["steuer", "elster", "finanzamt", "einkommensteuer"], &["ELSTER – Ihr Online-Finanzamt", "Steuererklärung 2023: Was ist neu?", "Werbungskosten absetzen"]),
            (&["docker", "container", "compose", "kubernetes"], &["Docker Compose overview", "Kubernetes Basics", "Dockerfile best practices"]),
            (&["wandern", "alpen", "hütte", "tour"], &["Hüttentour im Karwendel", "Best hikes in the Dolomites", "Wanderung zum Schrecksee"]),
        ];
        let mut names = Vec::new();
        for (keywords, titles) in topics {
            let keywords: Vec<String> = keywords.iter().map(|s| s.to_string()).collect();
            let titles: Vec<String> = titles.iter().map(|s| s.to_string()).collect();
            let t = Instant::now();
            let question = prompts::topic_question(&keywords, &titles);
            let name = prompts::write_name(|p, q, n| engine.answer(p, q, n), &prompts::TOPIC, &question).unwrap().expect("a name");
            println!("{:.1}s  topic: {name}", t.elapsed().as_secs_f32());
            names.push(name);
        }
        let t = Instant::now();
        let theme = prompts::write_name(|p, q, n| engine.answer(p, q, n), &prompts::THEME, &prompts::theme_question(&names)).unwrap();
        println!("{:.1}s  theme: {theme:?}", t.elapsed().as_secs_f32());

        let q = prompts::summary_question(
            "Sauerteigbrot backen für Anfänger",
            Some("Schritt für Schritt zum ersten eigenen Sauerteigbrot"),
            "Ein Sauerteig braucht nur Mehl, Wasser und Zeit. In dieser Anleitung zeigen wir, wie Sie den Starter ansetzen, füttern und schließlich ein lockeres Brot mit knuspriger Kruste backen.",
        )
        .unwrap();
        let t = Instant::now();
        let summary = clean_summary(&engine.answer(&prompts::SUMMARY, &q, prompts::SUMMARY_TOKENS).unwrap()).expect("a summary");
        println!("{:.1}s  summary: {summary}", t.elapsed().as_secs_f32());
        assert!(names.iter().all(|n| n.is_ascii()), "names are English: {names:?}");
    }
}
