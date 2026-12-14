//! Checking whether bookmarked links still work.
//!
//! Each link gets one GET request (many servers answer HEAD requests wrongly).
//! Only the start of the page is downloaded, enough to spot an error page or
//! a "domain for sale" notice. At most two requests go to the same website
//! at a time, so no site is hammered.

pub mod classify;
pub mod page;
pub mod background;
pub mod run;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::{header, redirect, Client};
use serde::Serialize;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use url::Url;

use crate::normalize;
use classify::{Answer, Failure, LinkStatus, Verdict};
use page::PageInfo;

const REQUESTS_PER_SITE: usize = 2;
/// Enough for the title, description and the start of the text, even on
/// pages with large inline scripts.
const BODY_HEAD_BYTES: usize = 128 * 1024;

// A browser-like identity: many sites refuse unknown programs outright.
// "BookmarkMap" at the end says honestly who is asking.
const USER_AGENT: &str = concat!(
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) ",
    "Chrome/131.0 Safari/537.36 BookmarkMap/",
    env!("CARGO_PKG_VERSION")
);

/// Sites used to tell "this link is dead" apart from "this computer is offline".
const ONLINE_PROBES: &[&str] = &["https://www.wikipedia.org/", "https://www.cloudflare.com/"];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckResult {
    pub status: LinkStatus,
    pub http_status: Option<u16>,
    pub final_url: Option<String>,
    pub reason: Option<String>,
    /// A shorter version of the link that works.
    pub rescued_url: Option<String>,
    /// A copy of the page on the Wayback Machine (archive.org).
    pub archive_url: Option<String>,
    /// What the page says about itself. `Some` whenever the page works (empty
    /// for a sign-in page, which says nothing about the bookmark), so it is
    /// not fetched again just for its text. `None` when the link is broken:
    /// text read earlier is then kept.
    #[serde(skip)]
    pub page: Option<PageInfo>,
}

/// The internet connection dropped during the check; results would be wrong.
#[derive(Debug)]
pub struct Offline;

enum Probe {
    Answered {
        http_status: u16,
        final_url: String,
        verdict: Verdict,
        page: Option<PageInfo>,
    },
    Failed(Failure),
}

pub struct Checker {
    client: Client,
    sites: Mutex<HashMap<String, Arc<Semaphore>>>,
    archive_gate: Semaphore,
    last_online: tokio::sync::Mutex<Option<Instant>>,
    /// Tests run against a local server, which normal checks skip.
    test_mode: bool,
}

impl Checker {
    pub fn new() -> reqwest::Result<Self> {
        Self::build(false)
    }

    fn build(test_mode: bool) -> reqwest::Result<Self> {
        let mut headers = header::HeaderMap::new();
        headers.insert(
            header::ACCEPT,
            header::HeaderValue::from_static("text/html,application/xhtml+xml,*/*;q=0.8"),
        );
        headers.insert(
            header::ACCEPT_LANGUAGE,
            header::HeaderValue::from_static("en,de;q=0.8,*;q=0.5"),
        );
        let client = Client::builder()
            .user_agent(USER_AGENT)
            .default_headers(headers)
            .redirect(redirect::Policy::limited(10))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .build()?;
        Ok(Self {
            client,
            sites: Mutex::new(HashMap::new()),
            archive_gate: Semaphore::new(1),
            last_online: tokio::sync::Mutex::new(None),
            test_mode,
        })
    }

    /// Checks one link. Returns `Err(Offline)` if the connection to the
    /// internet is gone, so the caller can stop instead of marking
    /// everything dead.
    pub async fn check(&self, url: &str, look_up_archive: bool) -> Result<CheckResult, Offline> {
        if !self.test_mode && classify::is_local_address(url) {
            return Ok(CheckResult {
                status: LinkStatus::Unknown,
                http_status: None,
                final_url: None,
                reason: Some("An address on a local network: it only works there, so it was not checked.".into()),
                rescued_url: None,
                archive_url: None,
                page: None,
            });
        }

        let (verdict, http_status, final_url, failure, page) = match self.probe(url).await {
            Probe::Answered { http_status, final_url, verdict, page } => {
                (verdict, Some(http_status), Some(final_url), None, page)
            }
            Probe::Failed(failure) => {
                if !matches!(failure, Failure::Timeout | Failure::Certificate | Failure::RedirectLoop)
                    && !self.is_online().await
                {
                    return Err(Offline);
                }
                (classify::classify_failure(&failure), None, None, Some(failure), None)
            }
        };

        let page = match verdict.status {
            LinkStatus::Ok | LinkStatus::Redirected if verdict.reason.as_deref() == Some(classify::SIGN_IN) => {
                Some(PageInfo::default())
            }
            LinkStatus::Ok | LinkStatus::Redirected => Some(page.unwrap_or_default()),
            _ => None,
        };
        let mut result = CheckResult {
            status: verdict.status,
            http_status,
            final_url: final_url.filter(|f| normalize::key(f) != normalize::key(url)),
            reason: verdict.reason,
            rescued_url: None,
            archive_url: None,
            page,
        };

        // A shorter link can only help if the website itself still exists.
        let site_exists = !matches!(
            failure,
            Some(Failure::DomainNotFound | Failure::ConnectionRefused)
        );
        if matches!(result.status, LinkStatus::Dead | LinkStatus::SoftDead) && site_exists {
            result.rescued_url = self.rescue(url, result.final_url.as_deref()).await;
            if result.rescued_url.is_some() && result.status == LinkStatus::Dead {
                result.reason = classify::reason_with_working_site(result.http_status, result.reason.take());
            }
        }
        if look_up_archive && result.status.is_gone() {
            result.archive_url = self.archive_copy(url).await;
        }
        Ok(result)
    }

    /// One request, limited to a few at a time per website.
    async fn probe(&self, url: &str) -> Probe {
        let _permit = self.site_permit(url).await;
        match self.client.get(url).send().await {
            Ok(mut response) => {
                let http_status = response.status().as_u16();
                let final_url = response.url().to_string();
                let content_type = response
                    .headers()
                    .get(header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_ascii_lowercase);
                let is_plain = content_type.as_deref().is_some_and(|ct| ct.contains("text/plain"));
                let is_page = content_type
                    .as_deref()
                    .is_none_or(|ct| ct.contains("html") || ct.contains("text/plain"));
                let body_head = if response.status().is_success() && is_page {
                    page::decode(&read_head(&mut response).await, content_type.as_deref())
                } else {
                    String::new()
                };
                let verdict = classify::classify_answer(&Answer {
                    original_url: url,
                    final_url: &final_url,
                    http_status,
                    body_head: &body_head,
                });
                let page = (!body_head.is_empty()).then(|| {
                    if is_plain {
                        page::from_plain_text(&body_head)
                    } else {
                        page::extract(&body_head)
                    }
                });
                Probe::Answered { http_status, final_url, verdict, page }
            }
            Err(e) => Probe::Failed(failure_of(&e)),
        }
    }

    async fn site_permit(&self, url: &str) -> OwnedSemaphorePermit {
        let site = Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
            .unwrap_or_default();
        let gate = {
            let mut sites = self.sites.lock().unwrap_or_else(|e| e.into_inner());
            sites
                .entry(site)
                .or_insert_with(|| Arc::new(Semaphore::new(REQUESTS_PER_SITE)))
                .clone()
        };
        gate.acquire_owned().await.expect("semaphore is never closed")
    }

    /// Tries shorter versions of a dead link (a few nearby ones, then the
    /// home page) and returns the first that works. The page a broken link
    /// already sends you to is no rescue.
    async fn rescue(&self, url: &str, final_url: Option<&str>) -> Option<String> {
        let landed_on = final_url.and_then(normalize::key);
        for candidate in classify::rescue_candidates(url)
            .into_iter()
            .filter(|c| landed_on.is_none() || normalize::key(c) != landed_on)
        {
            if let Probe::Answered { verdict, final_url, .. } = self.probe(&candidate).await {
                let works = matches!(verdict.status, LinkStatus::Ok | LinkStatus::Redirected);
                if works && (landed_on.is_none() || normalize::key(&final_url) != landed_on) {
                    return Some(final_url);
                }
            }
        }
        None
    }

    /// Asks the Wayback Machine for the closest archived copy.
    async fn archive_copy(&self, url: &str) -> Option<String> {
        let _turn = self.archive_gate.acquire().await.ok()?;
        let api = Url::parse_with_params("https://archive.org/wayback/available", &[("url", url)]).ok()?;
        let body = self.client.get(api).send().await.ok()?.text().await.ok()?;
        classify::parse_wayback(&body)
    }

    /// Whether the internet is reachable. A positive answer is trusted for a minute.
    pub async fn is_online(&self) -> bool {
        if self.test_mode {
            return true;
        }
        let mut last = self.last_online.lock().await;
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
            return true;
        }
        for probe in ONLINE_PROBES {
            let request = self.client.head(*probe).timeout(Duration::from_secs(8));
            if request.send().await.is_ok() {
                *last = Some(Instant::now());
                return true;
            }
        }
        false
    }
}

async fn read_head(response: &mut reqwest::Response) -> Vec<u8> {
    let mut bytes = Vec::new();
    while bytes.len() < BODY_HEAD_BYTES {
        match response.chunk().await {
            Ok(Some(chunk)) => bytes.extend_from_slice(&chunk),
            _ => break,
        }
    }
    bytes.truncate(BODY_HEAD_BYTES);
    bytes
}

/// Turns a request error into one of the cases we treat differently.
fn failure_of(e: &reqwest::Error) -> Failure {
    if e.is_timeout() {
        return Failure::Timeout;
    }
    if e.is_redirect() {
        return Failure::RedirectLoop;
    }
    // The useful detail is deep in the error chain and worded differently
    // on each operating system.
    let mut text = e.to_string();
    let mut source = std::error::Error::source(e);
    while let Some(inner) = source {
        text.push_str(" | ");
        text.push_str(&inner.to_string());
        source = inner.source();
    }
    let lower = text.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    if any(&[
        "no such host",
        "dns error",
        "failed to lookup address",
        "name or service not known",
        "nodename nor servname",
        "no address associated",
        "os error 11001",
    ]) {
        Failure::DomainNotFound
    } else if any(&["connection refused", "actively refused", "os error 10061"]) {
        Failure::ConnectionRefused
    } else if any(&["certificate", "handshake", "ssl", "tls"]) {
        Failure::Certificate
    } else if any(&["timed out", "os error 10060"]) {
        Failure::Timeout
    } else {
        let inner = lower.rsplit(" | ").next().unwrap_or(&lower);
        Failure::Other(inner.chars().take(160).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn reply(status: &str, headers: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\n{headers}Content-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    fn route(path: &str) -> String {
        match path {
            "/ok" => reply("200 OK", "", "<title>Hello</title>"),
            "/" => reply("200 OK", "", "<title>Home</title>"),
            "/gone" => reply("404 Not Found", "", ""),
            "/old-page" => reply("301 Moved", "Location: /\r\n", ""),
            "/moved" => reply("301 Moved", "Location: /new-place\r\n", ""),
            "/new-place" => reply("200 OK", "", "<title>New</title>"),
            "/soft" => reply("200 OK", "", "<title>Oops! Page not found</title>"),
            "/parked" => reply("200 OK", "", "<h1>This domain is for sale</h1>"),
            "/blocked" => reply("403 Forbidden", "", ""),
            "/blog" => reply("200 OK", "", "<title>Blog</title>"),
            _ => reply("404 Not Found", "", ""),
        }
    }

    /// A tiny web server answering from `route`.
    async fn serve() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { break };
                tokio::spawn(async move {
                    let mut buf = vec![0; 4096];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let request = String::from_utf8_lossy(&buf[..n]);
                    let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let _ = socket.write_all(route(&path).as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        format!("http://{addr}")
    }

    async fn check(base: &str, path: &str) -> CheckResult {
        let checker = Checker::build(true).unwrap();
        checker.check(&format!("{base}{path}"), false).await.unwrap()
    }

    #[tokio::test]
    async fn classifies_real_responses() {
        let base = serve().await;

        let ok = check(&base, "/ok").await;
        assert_eq!(ok.status, LinkStatus::Ok);
        assert_eq!(ok.final_url, None);

        let moved = check(&base, "/moved").await;
        assert_eq!(moved.status, LinkStatus::Redirected);
        assert_eq!(moved.final_url, Some(format!("{base}/new-place")));

        assert_eq!(check(&base, "/old-page").await.status, LinkStatus::SoftDead);
        assert_eq!(check(&base, "/soft").await.status, LinkStatus::SoftDead);
        assert_eq!(check(&base, "/parked").await.status, LinkStatus::Parked);
        assert_eq!(check(&base, "/blocked").await.status, LinkStatus::Unknown);
    }

    #[tokio::test]
    async fn dead_links_are_rescued_with_a_shorter_link() {
        let base = serve().await;
        let dead = check(&base, "/blog/2015/post").await;
        assert_eq!(dead.status, LinkStatus::Dead);
        assert_eq!(dead.http_status, Some(404));
        assert_eq!(dead.rescued_url, Some(format!("{base}/blog")));

        let home_redirect = check(&base, "/old-page").await;
        assert_eq!(home_redirect.rescued_url, None, "the home page it lands on is no rescue");

        // However deep the link, the home page is tried last.
        let deep = check(&base, "/kmu/de/home/wissen/nachfolge/ende/aufloesung/schritte.html").await;
        assert_eq!(deep.status, LinkStatus::Dead);
        assert_eq!(deep.rescued_url, Some(format!("{base}/")));
        assert!(deep.reason.unwrap().contains("website itself still works"));
    }

    #[tokio::test]
    async fn refused_connections_are_dead() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let result = check(&format!("http://{addr}"), "/x").await;
        assert_eq!(result.status, LinkStatus::Dead);
        assert_eq!(result.rescued_url, None, "no point trying a site that refuses everything");
    }

    /// Checks an evenly spread sample of this computer's real bookmarks and
    /// prints counts, reasons and site names (no full links or titles). Run with:
    /// `cargo test check_sample_of_this_computer -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn check_sample_of_this_computer() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = crate::db::open(&dir.path().join("t.db")).unwrap();
        crate::library::scan(&mut conn, 1).unwrap();
        let all = crate::library::links_to_check(&conn, true, 2).unwrap();
        let step = (all.len() / 200).max(1);
        let sample: Vec<String> = all.into_iter().step_by(step).take(200).map(|(_, u)| u).collect();

        let checker = Arc::new(Checker::new().unwrap());
        assert!(checker.is_online().await, "needs internet");
        let started = Instant::now();
        let mut tasks = tokio::task::JoinSet::new();
        let mut results = Vec::new();
        for url in sample {
            if tasks.len() >= 16 {
                results.push(tasks.join_next().await.unwrap().unwrap());
            }
            let c = checker.clone();
            tasks.spawn(async move {
                let r = c.check(&url, false).await;
                (url, r)
            });
        }
        while let Some(r) = tasks.join_next().await {
            results.push(r.unwrap());
        }

        let mut by_status: std::collections::BTreeMap<String, usize> = Default::default();
        let mut by_reason: std::collections::BTreeMap<String, usize> = Default::default();
        for (url, r) in &results {
            let r = r.as_ref().expect("went offline");
            *by_status.entry(r.status.as_str().to_string()).or_default() += 1;
            if r.status != LinkStatus::Ok {
                let reason = r.reason.clone().unwrap_or_default();
                let reason: String = reason.chars().take(70).collect();
                *by_reason.entry(format!("{:<10} {reason}", r.status.as_str())).or_default() += 1;
            }
            if r.status == LinkStatus::Redirected {
                // Shape of the move, without the full addresses.
                let from = Url::parse(url).unwrap();
                let to = Url::parse(r.final_url.as_deref().unwrap_or(url)).unwrap();
                let segs = |u: &Url| u.path().split('/').filter(|s| !s.is_empty()).count();
                println!(
                    "  moved  same site: {:<5} depth {} -> {}  first segment: {:?} -> {:?}",
                    from.host_str().map(|h| h.trim_start_matches("www."))
                        == to.host_str().map(|h| h.trim_start_matches("www.")),
                    segs(&from),
                    segs(&to),
                    from.path().split('/').nth(1).unwrap_or("").chars().take(12).collect::<String>(),
                    to.path().split('/').nth(1).unwrap_or("").chars().take(12).collect::<String>(),
                );
            }
        }
        println!("checked {} links in {:?}", results.len(), started.elapsed());
        println!("{by_status:#?}");
        for (reason, n) in by_reason {
            println!("{n:>4}  {reason}");
        }
    }

    #[test]
    fn local_addresses_are_not_checked() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let checker = Checker::new().unwrap();
        let result = runtime.block_on(checker.check("http://192.168.1.1/", false)).unwrap();
        assert_eq!(result.status, LinkStatus::Unknown);
    }
    /// Checks one link given in BOOKMARKMAP_CHECK_URL and prints the result. Run with:
    /// `$env:BOOKMARKMAP_CHECK_URL="https://..."; cargo test check_one_link -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn check_one_link() {
        let url = std::env::var("BOOKMARKMAP_CHECK_URL").expect("set BOOKMARKMAP_CHECK_URL");
        let result = Checker::new().unwrap().check(&url, false).await.expect("went offline");
        println!("{result:#?}");
    }
}
