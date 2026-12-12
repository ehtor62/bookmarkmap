//! Running the AI model: text in, "meaning fingerprint" (embedding) out.
//!
//! Two texts about the same topic get fingerprints that point in a similar
//! direction, whatever their language or wording. The similarity of two
//! fingerprints is their dot product (1 = same meaning).
//!
//! The model runs with tract, an inference engine written in Rust: no extra
//! libraries to install or ship, and it works the same on every platform.

use std::fmt::Display;
use std::path::Path;
use std::sync::{Arc, Once};

use tokenizers::{PaddingParams, PaddingStrategy, Tokenizer, TruncationParams};
use tract_linalg::multithread::{set_default_executor, Executor};
use tract_onnx::prelude::*;
use tract_onnx::tract_core::floats::FloatPrecisionTranslator;

use super::model::FILES;

/// Words (tokens) read per text. The model could read 512, but the start
/// of a page says enough and this is more than twice as fast.
const MAX_TOKENS: usize = 256;

pub const DIMENSIONS: usize = 384;

pub struct Embedder {
    model: Arc<TypedRunnableModel>,
    /// The model's inputs by name, in its order.
    inputs: Vec<String>,
    tokenizer: Tokenizer,
}

fn err(e: impl Display) -> String {
    format!("The AI model could not run: {e}")
}

/// Use all cores but one, so the computer stays responsive.
fn use_several_cores() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
        let threads = cores.saturating_sub(1).max(1);
        if threads > 1 {
            set_default_executor(Executor::multithread(threads));
        }
    });
}

impl Embedder {
    /// Takes about two seconds.
    pub fn load(dir: &Path) -> Result<Self, String> {
        use_several_cores();
        let mut model = tract_onnx::onnx().model_for_path(dir.join(FILES[0].local)).map_err(err)?;
        // The model names its two variable sizes; reuse those names.
        let batch = model.symbols.sym("batch_size");
        let length = model.symbols.sym("sequence_length");
        let inputs: Vec<String> = model
            .input_outlets()
            .map_err(err)?
            .iter()
            .map(|o| model.node(o.node).name.clone())
            .collect();
        for i in 0..inputs.len() {
            model
                .set_input_fact(i, i64::fact([batch.to_dim(), length.to_dim()]).into())
                .map_err(err)?;
        }
        let mut model = model.into_typed().map_err(err)?.into_decluttered().map_err(err)?;
        // 16-bit numbers are compact on disk but slow to compute with on most
        // processors. Widen everything except the large vocabulary table, of
        // which each text only uses a few rows.
        let widen = FloatPrecisionTranslator::with_filter(f16::datum_type(), f32::datum_type(), |node| {
            !node.name.contains("word_embeddings")
        });
        model.transform(&widen).map_err(err)?;
        let model = model.into_optimized().map_err(err)?.into_runnable().map_err(err)?;

        let mut tokenizer = Tokenizer::from_file(dir.join(FILES[1].local)).map_err(err)?;
        let pad_id = tokenizer.token_to_id("<pad>").unwrap_or(1);
        tokenizer
            .with_truncation(Some(TruncationParams {
                max_length: MAX_TOKENS,
                ..TruncationParams::default()
            }))
            .map_err(err)?;
        tokenizer.with_padding(Some(PaddingParams {
            strategy: PaddingStrategy::BatchLongest,
            pad_id,
            pad_token: "<pad>".into(),
            ..PaddingParams::default()
        }));
        Ok(Self { model, inputs, tokenizer })
    }

    /// One normalised fingerprint per text, in the same order.
    pub fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        // The model was trained with this prefix; "query" suits comparing
        // texts with each other (grouping, similarity).
        let prefixed: Vec<String> = texts.iter().map(|t| format!("query: {t}")).collect();
        let encodings = self.tokenizer.encode_batch(prefixed, true).map_err(err)?;
        let batch = encodings.len();
        let len = encodings[0].get_ids().len();

        let mut ids = Vec::with_capacity(batch * len);
        let mut mask = Vec::with_capacity(batch * len);
        for e in &encodings {
            ids.extend(e.get_ids().iter().map(|&v| i64::from(v)));
            mask.extend(e.get_attention_mask().iter().map(|&v| i64::from(v)));
        }
        let tensor = |values: Vec<i64>| -> Result<TValue, String> {
            Ok(tract_ndarray::Array2::from_shape_vec((batch, len), values)
                .map_err(err)?
                .into_tensor()
                .into_tvalue())
        };
        let inputs = self
            .inputs
            .iter()
            .map(|name| match name.as_str() {
                "input_ids" => tensor(ids.clone()),
                "attention_mask" => tensor(mask.clone()),
                _ => tensor(vec![0; batch * len]), // token_type_ids: all one sentence
            })
            .collect::<Result<TVec<_>, _>>()?;

        let outputs = self.model.run(inputs).map_err(err)?;
        let hidden = outputs[0].to_plain_array_view::<f32>().map_err(err)?;
        if hidden.shape() != [batch, len, DIMENSIONS] {
            return Err(err(format!("unexpected output shape {:?}", hidden.shape())));
        }
        let hidden = hidden.as_slice().ok_or_else(|| err("output is not contiguous"))?;
        Ok((0..batch).map(|b| mean_pool(hidden, &mask, b, len)).collect())
    }
}

/// Averages the token vectors of one text (ignoring padding) and scales
/// the result to length 1. Scaling to length 1 makes dividing by the
/// number of tokens unnecessary, so only the sum is needed.
fn mean_pool(hidden: &[f32], mask: &[i64], b: usize, len: usize) -> Vec<f32> {
    let mut sum = vec![0f32; DIMENSIONS];
    for t in (0..len).filter(|&t| mask[b * len + t] != 0) {
        let start = (b * len + t) * DIMENSIONS;
        for (s, v) in sum.iter_mut().zip(&hidden[start..start + DIMENSIONS]) {
            *s += v;
        }
    }
    let norm = sum.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-12);
    sum.iter().map(|v| v / norm).collect()
}

pub fn similarity(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pooling_ignores_padding_and_normalises() {
        // Two tokens of one text, plus one padding token that must not count.
        let mut hidden = vec![0f32; 3 * DIMENSIONS];
        hidden[0] = 3.0; // token 1
        hidden[DIMENSIONS] = 1.0; // token 2
        hidden[2 * DIMENSIONS + 1] = 100.0; // padding
        let v = mean_pool(&hidden, &[1, 1, 0], 0, 3);
        assert!((v[0] - 1.0).abs() < 1e-6);
        assert_eq!(v[1], 0.0);
        assert!((similarity(&v, &v) - 1.0).abs() < 1e-6);
    }

    /// Needs the downloaded model; set BOOKMARKMAP_MODEL_DIR to its folder. Run with:
    /// `cargo test model_groups_by_meaning -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn model_groups_by_meaning_across_languages() {
        let dir = std::env::var("BOOKMARKMAP_MODEL_DIR").expect("set BOOKMARKMAP_MODEL_DIR");
        let embedder = Embedder::load(Path::new(&dir)).unwrap();
        let texts: Vec<String> = [
            "How to make fresh pasta at home",
            "Rezept für hausgemachte Nudeln",
            "Rust programming language tutorial",
            "Learn Rust: ownership and borrowing explained",
            "Cheap flights to Barcelona",
            "Günstige Flüge nach Spanien",
        ]
        .map(String::from)
        .to_vec();
        let v = embedder.embed(&texts).unwrap();
        let s = |a: usize, b: usize| similarity(&v[a], &v[b]);
        for (i, t) in texts.iter().enumerate() {
            let row: Vec<String> = (0..texts.len()).map(|j| format!("{:.3}", s(i, j))).collect();
            println!("{t:<46} {}", row.join(" "));
        }
        // Each text is closest to its partner on the same topic, even in another language.
        for (a, b) in [(0, 1), (2, 3), (4, 5)] {
            for other in (0..texts.len()).filter(|&o| o != a && o != b) {
                assert!(s(a, b) > s(a, other), "{a}-{b} vs {a}-{other}");
                assert!(s(a, b) > s(b, other), "{a}-{b} vs {b}-{other}");
            }
        }
    }
}
