//! The writing AI's files: Qwen3-1.7B (Apache 2.0), a small chat model that
//! reads many languages and writes good English. 4-bit numbers (Q4_K_M,
//! quantised by Unsloth) keep it at 1.1 GB. The tokenizer comes from Qwen's
//! own repository. Both are pinned to one revision and checked against their
//! SHA-256 hashes.

use std::path::{Path, PathBuf};

use crate::understand::model::{files_installed, ModelFile};

/// Part of every cache key, so a model change writes names afresh.
pub const MODEL_ID: &str = "qwen3-1.7b-q4km/d7f544e";

pub const FILES: [ModelFile; 2] = [
    ModelFile {
        local: "model.gguf",
        url: "https://huggingface.co/unsloth/Qwen3-1.7B-GGUF/resolve/d7f544eead698dbd1f15126ef60b45a1e1933222/Qwen3-1.7B-Q4_K_M.gguf",
        size: 1_107_409_472,
        sha256: "b139949c5bd74937ad8ed8c8cf3d9ffb1e99c866c823204dc42c0d91fa181897",
    },
    ModelFile {
        local: "tokenizer.json",
        url: "https://huggingface.co/Qwen/Qwen3-1.7B/resolve/70d244cc86ccca08cf5af4e1e306ecf908b1ad5e/tokenizer.json",
        size: 11_422_654,
        sha256: "aeb13307a71acd8fe81861d94ad54ab689df773318809eed3cbe794b4492dae4",
    },
];

pub fn download_size() -> u64 {
    FILES.iter().map(|f| f.size).sum()
}

/// Where the model lives inside the app's data folder.
pub fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("models").join("qwen3-1.7b")
}

pub fn is_installed(dir: &Path) -> bool {
    files_installed(dir, &FILES)
}
