//! Rechecking links quietly while the app runs.
//!
//! Every few minutes a small batch of due links is checked, a few at a time,
//! so the whole library stays current without a long check. New links come
//! first (so the AI can read them soon), then those checked longest ago.
//!
//! A link that worked before and fails now is not believed at once: sites
//! are sometimes down for a few minutes. It is checked again in the next
//! round, and only a second failure is saved (and counts as broken).
//!
//! A check the user starts stops the current round; rounds wait while it runs.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::task::JoinSet;

use super::classify::LinkStatus;
use super::run::LinkCheckState;
use super::{CheckResult, Checker, Offline};
use crate::db::Db;
use crate::with_db;
use crate::library::{self, DueLink};

pub const FINISHED_EVENT: &str = "background-check-finished";

/// The first round waits until the app has settled after starting.
const FIRST_ROUND_AFTER: Duration = Duration::from_secs(2 * 60);
const ROUND_EVERY: Duration = Duration::from_secs(10 * 60);
/// About 240 links an hour: a library of 5,000 links rechecked every 30 days
/// needs about 170 a day.
const LINKS_PER_ROUND: usize = 40;
/// Links checked at the same time (a manual check uses 16).
const PARALLEL: usize = 4;

#[derive(Default)]
pub struct BackgroundState {
    running: AtomicBool,
    cancel: Arc<AtomicBool>,
    /// Links that worked and failed once; checked again before believing it.
    suspects: Mutex<HashSet<i64>>,
    last_round_at: Mutex<Option<i64>>,
}

impl BackgroundState {
    /// Stops the current round (a check the user started takes over).
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub enabled: bool,
    pub running: bool,
    /// Links due to be checked.
    pub due: usize,
    /// Links that stopped working since the user last looked.
    pub newly_broken: usize,
    pub last_round_at: Option<i64>,
}

/// What a round did; sent as [`FINISHED_EVENT`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Round {
    pub checked: usize,
    pub newly_broken: usize,
}

pub fn status(app: &AppHandle) -> Result<Status, String> {
    let state = app.state::<BackgroundState>();
    let (enabled, due, newly_broken) = with_db(&app.state::<Db>(), |conn| -> Result<_, library::LibraryError> {
        Ok((
            library::settings(conn)?.background_checks,
            library::due_count(conn, crate::now_ms())?,
            library::newly_broken(conn)?,
        ))
    })?;
    Ok(Status {
        enabled,
        running: state.running.load(Ordering::SeqCst),
        due,
        newly_broken,
        last_round_at: *state.last_round_at.lock().unwrap_or_else(|e| e.into_inner()),
    })
}

/// Runs rounds for as long as the app runs.
pub fn spawn(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_ROUND_AFTER).await;
        loop {
            let enabled = with_db(&app.state::<Db>(), |conn| library::settings(conn))
                .map(|s| s.background_checks)
                .unwrap_or(false);
            if enabled {
                if let Some(round) = round(&app).await {
                    if round.checked > 0 {
                        crate::tray::show_broken(&app, round.newly_broken);
                        let _ = app.emit(FINISHED_EVENT, &round);
                    }
                }
            }
            tokio::time::sleep(ROUND_EVERY).await;
        }
    });
}

/// What to do with a result in the background.
#[derive(Debug, PartialEq)]
enum Next {
    Save,
    /// It worked before and fails now: check again next round.
    CheckAgain,
}

fn next_step(status: LinkStatus, was_working: bool, failed_before: bool) -> Next {
    if status.is_gone() && was_working && !failed_before {
        Next::CheckAgain
    } else {
        Next::Save
    }
}

/// One round. `None` if it didn't run (a check the user started is running,
/// or this computer is offline).
async fn round(app: &AppHandle) -> Option<Round> {
    let state = app.state::<BackgroundState>();
    // Reset before looking at the manual check, so a check that starts in
    // between still stops this round.
    state.cancel.store(false, Ordering::SeqCst);
    if app.state::<LinkCheckState>().running.load(Ordering::SeqCst) || state.running.swap(true, Ordering::SeqCst) {
        return None;
    }
    let result = run_round(app, &state).await;
    state.running.store(false, Ordering::SeqCst);
    if result.is_some() {
        *state.last_round_at.lock().unwrap_or_else(|e| e.into_inner()) = Some(crate::now_ms());
    }
    result
}

async fn run_round(app: &AppHandle, state: &BackgroundState) -> Option<Round> {
    let suspects: Vec<i64> = state.suspects.lock().unwrap_or_else(|e| e.into_inner()).iter().copied().collect();
    let (links, archive) = with_db(&app.state::<Db>(), |conn| -> Result<_, library::LibraryError> {
        // Links to confirm first, then the due ones.
        let mut links = Vec::new();
        for id in &suspects {
            match library::web_link(conn, *id)? {
                Some(url) => links.push(DueLink {
                    id: *id,
                    url,
                    was_working: true,
                }),
                None => drop(state.suspects.lock().map(|mut s| s.remove(id))),
            }
        }
        for link in library::links_due(conn, crate::now_ms(), LINKS_PER_ROUND)? {
            if links.len() >= LINKS_PER_ROUND {
                break;
            }
            if !links.iter().any(|l| l.id == link.id) {
                links.push(link);
            }
        }
        Ok((links, library::settings(conn)?.archive_lookup))
    })
    .ok()?;
    if links.is_empty() {
        return Some(Round {
            checked: 0,
            newly_broken: 0,
        });
    }
    let checker = Arc::new(Checker::new().ok()?);
    if !checker.is_online().await {
        return None;
    }

    let mut queue = links.into_iter();
    let mut tasks = JoinSet::new();
    let mut checked = 0;
    loop {
        while tasks.len() < PARALLEL && !state.cancel.load(Ordering::SeqCst) {
            let Some(link) = queue.next() else { break };
            let checker = checker.clone();
            tasks.spawn(async move {
                let outcome = checker.check(&link.url, archive).await;
                (link, outcome)
            });
        }
        if state.cancel.load(Ordering::SeqCst) {
            tasks.abort_all();
        }
        let Some(joined) = tasks.join_next().await else { break };
        let Ok((link, outcome)) = joined else { continue }; // stopped
        match outcome {
            Ok(result) => {
                if save(app, state, &link, &result) {
                    checked += 1;
                }
            }
            Err(Offline) => {
                state.cancel.store(true, Ordering::SeqCst);
            }
        }
    }
    let newly_broken = with_db(&app.state::<Db>(), |conn| library::newly_broken(conn)).unwrap_or(0);
    Some(Round { checked, newly_broken })
}

/// Saves a result, or holds it back to check again. Returns whether it was saved.
fn save(app: &AppHandle, state: &BackgroundState, link: &DueLink, result: &CheckResult) -> bool {
    let mut suspects = state.suspects.lock().unwrap_or_else(|e| e.into_inner());
    match next_step(result.status, link.was_working, suspects.contains(&link.id)) {
        Next::CheckAgain => {
            suspects.insert(link.id);
            false
        }
        Next::Save => {
            suspects.remove(&link.id);
            drop(suspects);
            let saved = with_db(&app.state::<Db>(), |conn| {
                library::store_check(conn, link.id, result, crate::now_ms())
            });
            if let Err(e) = &saved {
                eprintln!("could not save the background check of bookmark {}: {e}", link.id);
            }
            saved.is_ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_working_link_must_fail_twice() {
        assert_eq!(next_step(LinkStatus::Dead, true, false), Next::CheckAgain);
        assert_eq!(next_step(LinkStatus::Parked, true, false), Next::CheckAgain);
        assert_eq!(next_step(LinkStatus::Dead, true, true), Next::Save, "failed again: believed");
        assert_eq!(next_step(LinkStatus::Dead, false, false), Next::Save, "was already broken or new");
        assert_eq!(next_step(LinkStatus::Ok, true, true), Next::Save, "works again");
        assert_eq!(next_step(LinkStatus::Unknown, true, false), Next::Save, "unclear: changes nothing");
    }
}
