//! Running a link check over many bookmarks in the background.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::task::JoinSet;
use url::Url;

use super::classify::LinkStatus;
use super::{CheckResult, Checker, Offline};
use crate::db::Db;
use crate::library;

/// Links checked at the same time (across all websites).
const PARALLEL_CHECKS: usize = 16;

pub const PROGRESS_EVENT: &str = "link-check-progress";
pub const FINISHED_EVENT: &str = "link-check-finished";

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tally {
    pub done: usize,
    pub total: usize,
    pub ok: usize,
    pub redirected: usize,
    /// Soft-dead or parked.
    pub gone: usize,
    pub dead: usize,
    pub unknown: usize,
    pub rescued: usize,
}

impl Tally {
    /// `corrected`: the user said this link works, so it counts as working.
    fn add(&mut self, result: &CheckResult, corrected: bool) {
        self.done += 1;
        if corrected {
            self.ok += 1;
            return;
        }
        match result.status {
            LinkStatus::Ok => self.ok += 1,
            LinkStatus::Redirected => self.redirected += 1,
            LinkStatus::SoftDead | LinkStatus::Parked => self.gone += 1,
            LinkStatus::Dead => self.dead += 1,
            LinkStatus::Unknown => self.unknown += 1,
        }
        if result.rescued_url.is_some() || result.archive_url.is_some() {
            self.rescued += 1;
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finished {
    pub tally: Tally,
    pub cancelled: bool,
    pub error: Option<String>,
}

/// Whether a check is running, and the switch to stop it.
#[derive(Default)]
pub struct LinkCheckState {
    pub running: AtomicBool,
    pub cancel: Arc<AtomicBool>,
}

/// Orders links so that neighbours are on different websites. With a
/// limit of two requests per site, this keeps all parallel slots busy.
fn interleave_by_site(items: Vec<(i64, String)>) -> Vec<(i64, String)> {
    let mut sites: BTreeMap<String, VecDeque<(i64, String)>> = BTreeMap::new();
    for (id, url) in items {
        let site = Url::parse(&url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default();
        sites.entry(site).or_default().push_back((id, url));
    }
    let mut out = Vec::new();
    while !sites.is_empty() {
        sites.retain(|_, queue| {
            if let Some(item) = queue.pop_front() {
                out.push(item);
            }
            !queue.is_empty()
        });
    }
    out
}

/// Checks `items`, saving each result as it arrives and reporting progress.
pub async fn run(
    app: AppHandle,
    items: Vec<(i64, String)>,
    look_up_archive: bool,
    cancel: Arc<AtomicBool>,
) -> Finished {
    let mut tally = Tally {
        total: items.len(),
        ..Tally::default()
    };
    let finished = |tally: Tally, error: Option<&str>| Finished {
        tally,
        cancelled: cancel.load(Ordering::SeqCst),
        error: error.map(str::to_string),
    };

    let checker = match Checker::new() {
        Ok(c) => Arc::new(c),
        Err(e) => return finished(tally, Some(&format!("Could not start the link check: {e}"))),
    };
    if !checker.is_online().await {
        return finished(
            tally,
            Some("This computer seems to be offline. Connect to the internet and try again."),
        );
    }

    let mut queue = interleave_by_site(items).into_iter();
    let mut tasks = JoinSet::new();
    let mut offline = false;
    let mut last_progress = Instant::now();

    loop {
        while tasks.len() < PARALLEL_CHECKS && !offline && !cancel.load(Ordering::SeqCst) {
            let Some((id, url)) = queue.next() else { break };
            let checker = checker.clone();
            tasks.spawn(async move { (id, checker.check(&url, look_up_archive).await) });
        }
        if cancel.load(Ordering::SeqCst) || offline {
            tasks.abort_all();
        }
        let Some(joined) = tasks.join_next().await else { break };
        let Ok((id, outcome)) = joined else { continue }; // aborted task
        match outcome {
            Ok(result) => {
                let corrected = save(&app, id, &result);
                tally.add(&result, corrected);
                if last_progress.elapsed() > Duration::from_millis(250) {
                    let _ = app.emit(PROGRESS_EVENT, &tally);
                    last_progress = Instant::now();
                }
            }
            Err(Offline) => offline = true,
        }
    }

    let _ = app.emit(PROGRESS_EVENT, &tally);
    if offline {
        finished(
            tally,
            Some("The internet connection was lost, so the check stopped. Links checked so far are saved."),
        )
    } else {
        finished(tally, None)
    }
}

/// Saves a result. Returns whether the user's "this link works" overrules it.
fn save(app: &AppHandle, id: i64, result: &CheckResult) -> bool {
    let db = app.state::<Db>();
    let conn = db.0.lock().unwrap_or_else(|e| e.into_inner());
    library::store_check(&conn, id, result, crate::now_ms()).unwrap_or_else(|e| {
        eprintln!("could not save link check for bookmark {id}: {e}");
        false
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighbours_are_on_different_sites() {
        let items = vec![
            (1, "https://a.example/1".to_string()),
            (2, "https://a.example/2".to_string()),
            (3, "https://a.example/3".to_string()),
            (4, "https://b.example/1".to_string()),
            (5, "https://c.example/1".to_string()),
        ];
        let order: Vec<i64> = interleave_by_site(items).into_iter().map(|(id, _)| id).collect();
        assert_eq!(order, vec![1, 4, 5, 2, 3]);
    }
}
