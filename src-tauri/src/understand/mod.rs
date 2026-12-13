//! Working out what each bookmark is about, with an AI model that runs on
//! this computer. Nothing is sent anywhere: the only network use is the
//! one-time download of the model itself.
//!
//! Each bookmark gets an embedding: a list of 384 numbers that captures
//! its meaning. Bookmarks about the same topic get similar embeddings,
//! which is what grouping into topics (and searching by meaning) builds on.

pub mod embed;
pub mod model;
pub mod store;
pub mod text;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::db::Db;
use crate::{now_ms, with_db};
use embed::Embedder;
use model::{DownloadError, MODEL_ID};

pub const PROGRESS_EVENT: &str = "understand-progress";
pub const FINISHED_EVENT: &str = "understand-finished";

/// Texts given to the model at once. Texts of similar length are batched
/// together, so little time is spent on padding.
const BATCH_SIZE: usize = 32;
const PROGRESS_EVERY: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Downloading the AI model (bytes).
    Download,
    /// Computing embeddings (bookmarks).
    Understand,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub phase: Phase,
    pub done: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finished {
    pub phase: Phase,
    pub done: u64,
    pub total: u64,
    pub cancelled: bool,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub model_installed: bool,
    /// Size of the one-time model download.
    pub download_bytes: u64,
    /// Bookmarks with an up-to-date embedding.
    pub understood: usize,
    /// Bookmarks that are new or changed since.
    pub pending: usize,
    pub running: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Match {
    pub id: i64,
    /// 1 = same meaning; unrelated texts are usually below 0.75 with this model.
    pub score: f32,
}

pub struct UnderstandState {
    pub model_dir: PathBuf,
    pub running: AtomicBool,
    pub cancel: Arc<AtomicBool>,
    /// Loaded on first use (takes about two seconds) and let go after a few
    /// idle minutes, since it holds a few hundred MB of memory.
    embedder: Mutex<Option<(Embedder, Instant)>>,
}

/// How long the loaded model is kept after its last use.
const KEEP_LOADED: Duration = Duration::from_secs(5 * 60);

impl UnderstandState {
    pub fn new(model_dir: PathBuf) -> Self {
        Self {
            model_dir,
            running: AtomicBool::new(false),
            cancel: Arc::new(AtomicBool::new(false)),
            embedder: Mutex::new(None),
        }
    }

    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        let mut slot = self.embedder.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            if !model::is_installed(&self.model_dir) {
                return Err("The AI model is not downloaded yet.".into());
            }
            *slot = Some((Embedder::load(&self.model_dir)?, Instant::now()));
        }
        let (embedder, last_used) = slot.as_mut().expect("loaded above");
        *last_used = Instant::now();
        embedder.embed(texts)
    }

    /// Frees the model's memory if it hasn't been used for a while.
    pub fn unload_if_idle(&self) {
        if self.running.load(Ordering::SeqCst) {
            return;
        }
        if let Ok(mut slot) = self.embedder.try_lock() {
            if slot.as_ref().is_some_and(|(_, used)| used.elapsed() > KEEP_LOADED) {
                *slot = None;
            }
        }
    }

    pub fn status(&self, conn: &Connection) -> rusqlite::Result<Status> {
        let (todo, understood) = store::pending(conn, MODEL_ID)?;
        Ok(Status {
            model_installed: model::is_installed(&self.model_dir),
            download_bytes: model::download_size(),
            understood,
            pending: todo.len(),
            running: self.running.load(Ordering::SeqCst),
        })
    }

    /// The bookmarks closest in meaning to `query`, best first.
    pub fn search(&self, db: &Db, query: &str, limit: usize) -> Result<Vec<Match>, String> {
        let query = self.embed(&[query.trim().to_string()])?.remove(0);
        let vectors = with_db(db, |conn| store::vectors(conn, MODEL_ID))?;
        let mut matches: Vec<Match> = vectors
            .iter()
            .map(|(id, v)| Match { id: *id, score: embed::similarity(&query, v) })
            .collect();
        matches.sort_by(|a, b| b.score.total_cmp(&a.score));
        matches.truncate(limit);
        Ok(matches)
    }
}

/// Downloads the model if needed, then computes the embeddings of all new
/// or changed bookmarks.
pub async fn run(app: AppHandle, cancel: Arc<AtomicBool>) -> Finished {
    let model_dir = app.state::<UnderstandState>().model_dir.clone();
    if !model::is_installed(&model_dir) {
        let last = Mutex::new(Instant::now() - PROGRESS_EVERY);
        let total = model::download_size();
        let report = |done: u64, total: u64| {
            let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
            if last.elapsed() >= PROGRESS_EVERY || done == total {
                *last = Instant::now();
                let _ = app.emit(PROGRESS_EVENT, Progress { phase: Phase::Download, done, total });
            }
        };
        let finished = |cancelled, error| Finished { phase: Phase::Download, done: 0, total, cancelled, error };
        match model::download(&model_dir, &cancel, report).await {
            Ok(()) => {}
            Err(DownloadError::Cancelled) => return finished(true, None),
            Err(e) => return finished(false, Some(capitalise(&e.to_string()))),
        }
    }

    let worker = app.clone();
    tauri::async_runtime::spawn_blocking(move || understand_pending(&worker, &cancel))
        .await
        .unwrap_or_else(|e| Finished {
            phase: Phase::Understand,
            done: 0,
            total: 0,
            cancelled: false,
            error: Some(format!("The AI step stopped unexpectedly: {e}")),
        })
}

fn understand_pending(app: &AppHandle, cancel: &AtomicBool) -> Finished {
    let state = app.state::<UnderstandState>();
    let db = app.state::<Db>();
    let mut finished = Finished { phase: Phase::Understand, done: 0, total: 0, cancelled: false, error: None };

    let mut todo = match with_db(&db, |conn| store::pending(conn, MODEL_ID)) {
        Ok((todo, _)) => todo,
        Err(e) => {
            finished.error = Some(e);
            return finished;
        }
    };
    todo.sort_by_key(|p| p.text.len());
    finished.total = todo.len() as u64;
    let mut last_report = Instant::now() - PROGRESS_EVERY;

    for batch in todo.chunks(BATCH_SIZE) {
        if cancel.load(Ordering::SeqCst) {
            finished.cancelled = true;
            break;
        }
        let texts: Vec<String> = batch.iter().map(|p| p.text.clone()).collect();
        let saved = state.embed(&texts).and_then(|vectors| {
            let results: Vec<_> = batch.iter().zip(vectors).collect();
            with_db(&db, |conn| store::save(conn, MODEL_ID, &results, now_ms()))
        });
        if let Err(e) = saved {
            finished.error = Some(e);
            break;
        }
        finished.done += batch.len() as u64;
        if last_report.elapsed() >= PROGRESS_EVERY {
            last_report = Instant::now();
            let progress = Progress { phase: Phase::Understand, done: finished.done, total: finished.total };
            let _ = app.emit(PROGRESS_EVENT, progress);
        }
    }
    finished
}

fn capitalise(s: &str) -> String {
    let mut chars = s.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Times the AI on an evenly spread sample of this computer's real
    /// bookmarks (titles, folders and addresses; page texts come from a link
    /// check) and prints counts and timings only. Needs the downloaded model:
    /// `$env:BOOKMARKMAP_MODEL_DIR="<folder>"; cargo test understand_sample_of_this_computer -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn understand_sample_of_this_computer() {
        let model_dir = std::env::var("BOOKMARKMAP_MODEL_DIR").expect("set BOOKMARKMAP_MODEL_DIR");
        let dir = tempfile::tempdir().unwrap();
        let mut conn = crate::db::open(&dir.path().join("t.db")).unwrap();
        crate::library::scan(&mut conn, 1).unwrap();
        let (todo, _) = store::pending(&conn, MODEL_ID).unwrap();
        let step = (todo.len() / 320).max(1);
        let mut sample: Vec<&store::Pending> = todo.iter().step_by(step).take(320).collect();
        sample.sort_by_key(|p| p.text.len());
        let chars: usize = sample.iter().map(|p| p.text.chars().count()).sum();

        let started = Instant::now();
        let embedder = Embedder::load(std::path::Path::new(&model_dir)).unwrap();
        println!("model loaded in {:?}", started.elapsed());
        let started = Instant::now();
        for batch in sample.chunks(BATCH_SIZE) {
            let texts: Vec<String> = batch.iter().map(|p| p.text.clone()).collect();
            embedder.embed(&texts).unwrap();
        }
        let per = started.elapsed() / sample.len() as u32;
        println!(
            "{} bookmarks in all; sample of {} with {} characters on average: {:?} each, about {:.1} minutes for all",
            todo.len(),
            sample.len(),
            chars / sample.len(),
            per,
            per.as_secs_f64() * todo.len() as f64 / 60.0
        );
    }

    /// Scans this computer into the database at BOOKMARKMAP_EVAL_DB and computes
    /// every fingerprint, to try out topic grouping on real data. Prints counts only.
    #[test]
    #[ignore]
    fn build_eval_database() {
        let model_dir = std::env::var("BOOKMARKMAP_MODEL_DIR").expect("set BOOKMARKMAP_MODEL_DIR");
        let path = std::env::var("BOOKMARKMAP_EVAL_DB").expect("set BOOKMARKMAP_EVAL_DB");
        let mut conn = crate::db::open(std::path::Path::new(&path)).unwrap();
        crate::library::scan(&mut conn, crate::now_ms()).unwrap();
        update_fingerprints(&model_dir, &mut conn);
    }

    /// Brings the fingerprints in the database at BOOKMARKMAP_EVAL_DB up to
    /// date without scanning (for a copy of the app's database). Prints counts only.
    #[test]
    #[ignore]
    fn update_eval_fingerprints() {
        let model_dir = std::env::var("BOOKMARKMAP_MODEL_DIR").expect("set BOOKMARKMAP_MODEL_DIR");
        let path = std::env::var("BOOKMARKMAP_EVAL_DB").expect("set BOOKMARKMAP_EVAL_DB");
        let mut conn = crate::db::open(std::path::Path::new(&path)).unwrap();
        update_fingerprints(&model_dir, &mut conn);
    }

    fn update_fingerprints(model_dir: &str, conn: &mut rusqlite::Connection) {
        let (mut todo, done) = store::pending(conn, MODEL_ID).unwrap();
        todo.sort_by_key(|p| p.text.len());
        let embedder = Embedder::load(std::path::Path::new(model_dir)).unwrap();
        let started = Instant::now();
        for batch in todo.chunks(BATCH_SIZE) {
            let texts: Vec<String> = batch.iter().map(|p| p.text.clone()).collect();
            let vectors = embedder.embed(&texts).unwrap();
            let results: Vec<_> = batch.iter().zip(vectors).collect();
            store::save(conn, MODEL_ID, &results, crate::now_ms()).unwrap();
        }
        println!("{} new fingerprints in {:?} ({done} were up to date)", todo.len(), started.elapsed());
    }
}
