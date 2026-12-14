//! The optional writing AI: a small chat model that runs on this computer and
//! writes readable English names for topics and themes ("Pasta recipes"
//! instead of "pasta · rezept · sauce") and one-sentence summaries of
//! bookmarks. Nothing is sent anywhere; the model is only downloaded when the
//! user asks for it.
//!
//! Topics are named in the background after each grouping (about two seconds
//! each); a regrouping that finds the same topic again reuses its name.
//! Summaries are written when a bookmark's details are opened, and kept.

pub mod engine;
pub mod model;
pub mod prompts;
pub mod store;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::db::Db;
use crate::topics::{Updated, UPDATED_EVENT};
use crate::understand::model::{download_files, DownloadError};
use crate::{now_ms, with_db};
use engine::{Engine, Prompt};

pub const PROGRESS_EVENT: &str = "writer-progress";
pub const FINISHED_EVENT: &str = "writer-finished";

const PROGRESS_EVERY: Duration = Duration::from_millis(250);
/// The loaded model holds about 1.2 GB of memory: let it go when idle.
const KEEP_LOADED: Duration = Duration::from_secs(3 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Downloading the model (bytes).
    Download,
    /// Naming topics and themes (names).
    Naming,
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
    pub cancelled: bool,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub model_installed: bool,
    pub download_bytes: u64,
    pub running: bool,
    /// Topics with an AI name, of all topics.
    pub named: i64,
    pub topics: i64,
}

pub struct WriterState {
    pub model_dir: PathBuf,
    running: AtomicBool,
    cancel: Arc<AtomicBool>,
    engine: Mutex<Option<(Engine, Instant)>>,
}

impl WriterState {
    pub fn new(model_dir: PathBuf) -> Self {
        Self { model_dir, running: AtomicBool::new(false), cancel: Arc::new(AtomicBool::new(false)), engine: Mutex::new(None) }
    }

    pub fn installed(&self) -> bool {
        model::is_installed(&self.model_dir)
    }

    pub fn status(&self, conn: &Connection) -> rusqlite::Result<Status> {
        let (named, topics) = store::named_count(conn)?;
        Ok(Status {
            model_installed: self.installed(),
            download_bytes: model::download_size(),
            running: self.running.load(Ordering::SeqCst),
            named,
            topics,
        })
    }

    /// Asks the model, loading it first if needed. Holds the model only for
    /// this one answer, so a summary never waits long behind the naming.
    fn answer(&self, prompt: &Prompt, question: &str, max_tokens: usize) -> Result<String, String> {
        let mut slot = self.engine.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            if !self.installed() {
                return Err("The writing AI is not downloaded.".into());
            }
            *slot = Some((Engine::load(&self.model_dir)?, Instant::now()));
        }
        let (engine, used) = slot.as_mut().expect("loaded above");
        *used = Instant::now();
        engine.answer(prompt, question, max_tokens)
    }

    pub fn unload_if_idle(&self) {
        if self.running.load(Ordering::SeqCst) {
            return;
        }
        if let Ok(mut slot) = self.engine.try_lock() {
            if slot.as_ref().is_some_and(|(_, used)| used.elapsed() > KEEP_LOADED) {
                *slot = None;
            }
        }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

/// Downloads the model (only if `download`) and names the topics and themes
/// that have no AI name yet, in the background.
pub fn start(app: &AppHandle, download: bool) -> Result<(), String> {
    let state = app.state::<WriterState>();
    if !download && !state.installed() {
        return Ok(());
    }
    if state.running.swap(true, Ordering::SeqCst) {
        return if download { Err("The writing AI is busy already.".into()) } else { Ok(()) };
    }
    state.cancel.store(false, Ordering::SeqCst);
    let cancel = state.cancel.clone();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let finished = run(&app, &cancel).await;
        app.state::<WriterState>().running.store(false, Ordering::SeqCst);
        let _ = app.emit(FINISHED_EVENT, finished);
    });
    Ok(())
}

async fn run(app: &AppHandle, cancel: &Arc<AtomicBool>) -> Finished {
    let model_dir = app.state::<WriterState>().model_dir.clone();
    if !model::is_installed(&model_dir) {
        let last = Mutex::new(Instant::now() - PROGRESS_EVERY);
        let report = |done: u64, total: u64| {
            let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
            if last.elapsed() >= PROGRESS_EVERY || done == total {
                *last = Instant::now();
                let _ = app.emit(PROGRESS_EVENT, Progress { phase: Phase::Download, done, total });
            }
        };
        let finished = |cancelled, error| Finished { phase: Phase::Download, cancelled, error };
        match download_files(&model_dir, &model::FILES, cancel, report).await {
            Ok(()) => {}
            Err(DownloadError::Cancelled) => return finished(true, None),
            Err(e) => return finished(false, Some(e.to_string().replace("the AI model", "the writing AI"))),
        }
    }
    let worker = app.clone();
    let cancel = cancel.clone();
    tauri::async_runtime::spawn_blocking(move || name_all(&worker, &cancel)).await.unwrap_or_else(|e| Finished {
        phase: Phase::Naming,
        cancelled: false,
        error: Some(format!("The writing AI stopped unexpectedly: {e}")),
    })
}

/// A name for `question`: kept from before, or written now. `None` if the
/// model's answer didn't look like a name.
fn name(state: &WriterState, db: &Db, prompt: &Prompt, kind: &str, question: &str) -> Result<Option<String>, String> {
    let key = prompts::key(kind, question);
    if let Some(name) = with_db(db, |conn| store::cached_name(conn, &key))? {
        return Ok(Some(name));
    }
    let Some(name) = prompts::write_name(|p, q, n| state.answer(p, q, n), prompt, question)? else {
        return Ok(None);
    };
    with_db(db, |conn| store::remember_name(conn, &key, &name, now_ms()))?;
    Ok(Some(name))
}

fn name_all(app: &AppHandle, cancel: &AtomicBool) -> Finished {
    let state = app.state::<WriterState>();
    let db = app.state::<Db>();
    let mut finished = Finished { phase: Phase::Naming, cancelled: false, error: None };
    let result = (|| -> Result<bool, String> {
        let topics = with_db(&db, |conn| store::topics_to_name(conn, prompts::TITLES_PER_TOPIC))?;
        let themes_left = with_db(&db, |conn| store::themes_to_name(conn))?.len();
        let total = (topics.len() + themes_left) as u64;
        if total == 0 {
            return Ok(false);
        }
        let progress = |done: usize| {
            let _ = app.emit(PROGRESS_EVENT, Progress { phase: Phase::Naming, done: done as u64, total });
        };
        progress(0);
        for (i, topic) in topics.iter().enumerate() {
            if cancel.load(Ordering::SeqCst) {
                return Ok(true);
            }
            let question = prompts::topic_question(&topic.keywords, &topic.titles);
            // An answer that isn't a name keeps the keyword name (marked as done).
            let name = name(&state, &db, &prompts::TOPIC, "topic", &question)?;
            with_db(&db, |conn| match &name {
                Some(n) => store::set_topic_name(conn, topic.id, n),
                None => conn
                    .execute("UPDATE topics SET ai_name = name WHERE id = ?1", [topic.id])
                    .map(|_| ()),
            })?;
            progress(i + 1);
        }
        // Themes are named from their topics' new names.
        let themes = with_db(&db, |conn| store::themes_to_name(conn))?;
        for (i, (id, topic_names)) in themes.iter().enumerate() {
            if cancel.load(Ordering::SeqCst) {
                return Ok(true);
            }
            let question = prompts::theme_question(topic_names);
            let name = name(&state, &db, &prompts::THEME, "theme", &question)?;
            with_db(&db, |conn| match &name {
                Some(n) => store::set_theme_name(conn, *id, n),
                None => conn.execute("UPDATE themes SET ai_name = name WHERE id = ?1", [id]).map(|_| ()),
            })?;
            progress(topics.len() + i + 1);
        }
        Ok(false)
    })();
    match result {
        Ok(cancelled) => finished.cancelled = cancelled,
        Err(e) => finished.error = Some(e),
    }
    // Show the names written so far, even after a stop or an error.
    let _ = app.emit(UPDATED_EVENT, Updated { what: "named", error: None });
    finished
}

/// A one-sentence summary of a bookmark: kept from before, or written now
/// (a few seconds). `None` when the page gave too little text.
pub fn summary(app: &AppHandle, id: i64) -> Result<Option<String>, String> {
    let state = app.state::<WriterState>();
    let db = app.state::<Db>();
    let Some((title, description, text)) = with_db(&db, |conn| store::summary_input(conn, id))? else {
        return Ok(None);
    };
    let Some(question) = prompts::summary_question(&title, description.as_deref(), &text) else {
        return Ok(None);
    };
    let key = prompts::key("summary", &question);
    if let Some(text) = with_db(&db, |conn| store::cached_summary(conn, id, &key))? {
        return Ok(Some(text));
    }
    let answer = state.answer(&prompts::SUMMARY, &question, prompts::SUMMARY_TOKENS)?;
    let Some(text) = prompts::clean_summary(&answer) else { return Ok(None) };
    with_db(&db, |conn| store::save_summary(conn, id, &key, &text, now_ms()))?;
    Ok(Some(text))
}

/// Deletes the model and goes back to the keyword names.
pub fn remove(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<WriterState>();
    if state.running.load(Ordering::SeqCst) {
        return Err("The writing AI is busy. Stop it first.".into());
    }
    *state.engine.lock().unwrap_or_else(|e| e.into_inner()) = None;
    if state.model_dir.exists() {
        std::fs::remove_dir_all(&state.model_dir).map_err(|e| format!("Could not delete the writing AI: {e}"))?;
    }
    with_db(&app.state::<Db>(), |conn| store::forget_all(conn))?;
    let _ = app.emit(UPDATED_EVENT, Updated { what: "named", error: None });
    Ok(())
}
