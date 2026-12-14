//! The AI model: which files, where they come from, and downloading them.
//!
//! The model is `multilingual-e5-small` (about 100 languages) in the ONNX
//! format, stored with 16-bit numbers. It is widened to 32-bit numbers when
//! loaded, which runs about three times faster than the even smaller
//! 8-bit version. The download is pinned to one exact version of the files
//! and checked against their SHA-256 hashes, so a changed or damaged file is
//! never used.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};

/// Stored with each embedding, so a future model change recomputes them.
pub const MODEL_ID: &str = "multilingual-e5-small-fp16/761b726";

/// A model file to download: pinned to one exact version and checked
/// against its SHA-256 hash.
pub struct ModelFile {
    /// File name on this computer.
    pub local: &'static str,
    /// Where it is downloaded from (a fixed revision, never "main").
    pub url: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

pub const FILES: [ModelFile; 2] = [
    ModelFile {
        local: "model.onnx",
        url: "https://huggingface.co/Xenova/multilingual-e5-small/resolve/761b726dd34fb83930e26aab4e9ac3899aa1fa78/onnx/model_fp16.onnx",
        size: 235_336_732,
        sha256: "0e0fe349c99ea21c6f3aa273af21f7fb753c1e1174ef1647032029c2be3251c3",
    },
    ModelFile {
        local: "tokenizer.json",
        url: "https://huggingface.co/Xenova/multilingual-e5-small/resolve/761b726dd34fb83930e26aab4e9ac3899aa1fa78/tokenizer.json",
        size: 17_082_730,
        sha256: "0b44a9d7b51c3c62626640cda0e2c2f70fdacdc25bbbd68038369d14ebdf4c39",
    },
];

pub fn download_size() -> u64 {
    FILES.iter().map(|f| f.size).sum()
}

pub fn is_installed(dir: &Path) -> bool {
    files_installed(dir, &FILES)
}

/// Downloads this model's missing files.
pub async fn download(dir: &Path, cancel: &AtomicBool, progress: impl Fn(u64, u64)) -> Result<(), DownloadError> {
    download_files(dir, &FILES, cancel, progress).await
}

/// Where the model lives inside the app's data folder.
pub fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("models").join("multilingual-e5-small")
}

fn is_complete(dir: &Path, file: &ModelFile) -> bool {
    fs::metadata(dir.join(file.local)).is_ok_and(|m| m.len() == file.size)
}

/// Whether all of `files` are there, complete.
pub fn files_installed(dir: &Path, files: &[ModelFile]) -> bool {
    files.iter().all(|f| is_complete(dir, f))
}

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("the download was stopped")]
    Cancelled,
    #[error("could not download the AI model: {0}")]
    Failed(String),
}

fn failed(e: impl std::fmt::Display) -> DownloadError {
    DownloadError::Failed(e.to_string())
}

/// Downloads those of `files` that are missing. `progress` gets the bytes
/// done and the total, counting files already there as done.
pub async fn download_files(
    dir: &Path,
    files: &[ModelFile],
    cancel: &AtomicBool,
    progress: impl Fn(u64, u64),
) -> Result<(), DownloadError> {
    fs::create_dir_all(dir).map_err(failed)?;
    let client = reqwest::Client::builder()
        .user_agent(concat!("BookmarkMap/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(failed)?;

    let total: u64 = files.iter().map(|f| f.size).sum();
    let mut done: u64 = files.iter().filter(|f| is_complete(dir, f)).map(|f| f.size).sum();
    progress(done, total);

    for file in files.iter().filter(|f| !is_complete(dir, f)) {
        let part = dir.join(format!("{}.part", file.local));
        let result = fetch(&client, file.url, &part, file, cancel, |n| progress(done + n, total)).await;
        if let Err(e) = result {
            let _ = fs::remove_file(&part);
            return Err(e);
        }
        fs::rename(&part, dir.join(file.local)).map_err(failed)?;
        done += file.size;
    }
    Ok(())
}

async fn fetch(
    client: &reqwest::Client,
    url: &str,
    part: &Path,
    file: &ModelFile,
    cancel: &AtomicBool,
    progress: impl Fn(u64),
) -> Result<(), DownloadError> {
    let mut response = client.get(url).send().await.map_err(failed)?;
    if !response.status().is_success() {
        return Err(failed(format!("the server answered with error {}", response.status().as_u16())));
    }
    let mut out = File::create(part).map_err(failed)?;
    let mut hasher = Sha256::new();
    let mut received: u64 = 0;
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        if cancel.load(Ordering::Relaxed) {
            return Err(DownloadError::Cancelled);
        }
        received += chunk.len() as u64;
        if received > file.size {
            return Err(failed("the file is larger than expected"));
        }
        hasher.update(&chunk);
        out.write_all(&chunk).map_err(failed)?;
        progress(received);
    }
    out.sync_all().map_err(failed)?;
    let hash: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if received != file.size || hash != file.sha256 {
        return Err(failed("the downloaded file is damaged or not the expected version"));
    }
    Ok(())
}
