//! Deciding what a website's answer means. Pure functions, no network.
//!
//! The guiding rule: only call a link dead when we are sure. Anything that
//! might be temporary or caused by the check itself (timeouts, bot
//! protection, server errors) is "couldn't check", never "dead".

use std::net::IpAddr;

use serde::Serialize;
use url::Url;

use crate::normalize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkStatus {
    /// The page loads.
    Ok,
    /// The page moved to a new address, which works.
    Redirected,
    /// The site answers, but the page is gone (error page, or sends you to the home page).
    SoftDead,
    /// The domain is parked or for sale.
    Parked,
    /// The page or the whole website no longer exists.
    Dead,
    /// We could not tell (timeout, blocked, server error, local address).
    Unknown,
}

impl LinkStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            LinkStatus::Ok => "ok",
            LinkStatus::Redirected => "redirected",
            LinkStatus::SoftDead => "soft_dead",
            LinkStatus::Parked => "parked",
            LinkStatus::Dead => "dead",
            LinkStatus::Unknown => "unknown",
        }
    }

    /// Worth trying a shorter link or an archived copy.
    pub fn is_gone(self) -> bool {
        matches!(self, LinkStatus::SoftDead | LinkStatus::Parked | LinkStatus::Dead)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    pub status: LinkStatus,
    pub reason: Option<String>,
}

/// The reason given when a page works but shows a sign-in form instead of
/// its content.
pub const SIGN_IN: &str = "The page exists but needs a sign-in.";

fn verdict(status: LinkStatus, reason: &str) -> Verdict {
    Verdict {
        status,
        reason: (!reason.is_empty()).then(|| reason.to_string()),
    }
}

/// What a website answered.
pub struct Answer<'a> {
    pub original_url: &'a str,
    /// Address after following redirects.
    pub final_url: &'a str,
    pub http_status: u16,
    /// The start of the page (enough for the title and a parking notice).
    pub body_head: &'a str,
}

/// Why a request failed before the website answered.
#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// The domain name does not exist any more.
    DomainNotFound,
    ConnectionRefused,
    Timeout,
    Certificate,
    RedirectLoop,
    Other(String),
}

pub fn classify_failure(failure: &Failure) -> Verdict {
    match failure {
        Failure::DomainNotFound => verdict(
            LinkStatus::Dead,
            "The website no longer exists: its domain name was not found.",
        ),
        Failure::ConnectionRefused => {
            verdict(LinkStatus::Dead, "The website's server refuses all connections.")
        }
        Failure::Timeout => verdict(LinkStatus::Unknown, "The website did not answer in time."),
        Failure::Certificate => verdict(
            LinkStatus::Unknown,
            "The website's security certificate is invalid or expired.",
        ),
        Failure::RedirectLoop => {
            verdict(LinkStatus::Unknown, "The website keeps redirecting in a loop.")
        }
        Failure::Other(message) => Verdict {
            status: LinkStatus::Unknown,
            reason: Some(format!("Could not connect: {message}")),
        },
    }
}

pub fn classify_answer(a: &Answer) -> Verdict {
    match a.http_status {
        200..=299 => classify_page(a),
        401 => verdict(LinkStatus::Ok, SIGN_IN),
        404 => verdict(
            LinkStatus::Dead,
            "The page was not found (error 404). If it is private and needs a sign-in, it may still work in your browser.",
        ),
        410 => verdict(LinkStatus::Dead, "The page was removed (error 410)."),
        403 | 429 | 503 | 999 => Verdict {
            status: LinkStatus::Unknown,
            reason: Some(format!(
                "The website blocked the automatic check (error {}). It probably still works in your browser.",
                a.http_status
            )),
        },
        500..=599 => Verdict {
            status: LinkStatus::Unknown,
            reason: Some(format!("The website has a server problem (error {}).", a.http_status)),
        },
        code => Verdict {
            status: LinkStatus::Unknown,
            reason: Some(format!("The website answered with error {code}.")),
        },
    }
}

fn classify_page(a: &Answer) -> Verdict {
    if is_parking_host(a.final_url) || mentions_parking(a.body_head) {
        return verdict(LinkStatus::Parked, "The domain is parked or for sale.");
    }
    if title_says_not_found(a.body_head) {
        return verdict(LinkStatus::SoftDead, "The page says it was not found.");
    }
    if normalize::key(a.original_url) == normalize::key(a.final_url) {
        return verdict(LinkStatus::Ok, "");
    }
    if same_page_in_other_language(a.original_url, a.final_url) {
        return verdict(LinkStatus::Ok, "");
    }
    if looks_like_sign_in(a.final_url) {
        return verdict(LinkStatus::Ok, SIGN_IN);
    }
    if path_depth(a.original_url) > 0 && path_depth(a.final_url) == 0 {
        if is_opened_shop(a) {
            return verdict(LinkStatus::Ok, "Leads to the shop's home page: the shop has opened since you saved it.");
        }
        return verdict(
            LinkStatus::SoftDead,
            "Sends you to the website's home page: the page was probably removed.",
        );
    }
    verdict(LinkStatus::Redirected, "The page moved to a new address.")
}

/// Shopify shops show `/password` ("opening soon") until they open; after that
/// it sends you to the home page, which is what the link was for.
fn is_opened_shop(a: &Answer) -> bool {
    Url::parse(a.original_url).is_ok_and(|u| u.path().trim_end_matches('/') == "/password")
        && a.body_head.contains("cdn.shopify.com")
}

const LANGUAGES: &[&str] = &[
    "en", "de", "fr", "it", "es", "pt", "nl", "sv", "da", "no", "nb", "fi", "pl", "cs", "sk", "hu",
    "ro", "bg", "el", "tr", "ru", "uk", "ja", "ko", "zh", "ar", "he", "hi", "th", "vi",
];

/// `de`, `en-us`, `en_GB`, `zh-Hans`, ...
fn is_language_segment(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    let (base, region) = match lower.split_once(['-', '_']) {
        Some((b, r)) => (b, Some(r)),
        None => (lower.as_str(), None),
    };
    LANGUAGES.contains(&base)
        && region.is_none_or(|r| (2..=4).contains(&r.len()) && r.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// The same address apart from a language folder added or swapped
/// (`/page` → `/de/page`) or a different `?query`: the same page, just
/// served the way the site prefers. Not a real move.
fn same_page_in_other_language(original: &str, final_url: &str) -> bool {
    let (Ok(a), Ok(b)) = (Url::parse(original), Url::parse(final_url)) else {
        return false;
    };
    let host = |u: &Url| u.host_str().unwrap_or("").trim_start_matches("www.").to_ascii_lowercase();
    if host(&a) != host(&b) {
        return false;
    }
    let segments = |u: &Url| {
        let mut s: Vec<String> = u.path().split('/').filter(|s| !s.is_empty()).map(str::to_string).collect();
        if s.first().is_some_and(|f| is_language_segment(f)) {
            s.remove(0);
        }
        s
    };
    segments(&a) == segments(&b)
}

/// Number of non-empty path segments (`/a/b` → 2).
fn path_depth(raw: &str) -> usize {
    Url::parse(raw)
        .map(|u| u.path().split('/').filter(|s| !s.is_empty()).count())
        .unwrap_or(0)
}

fn looks_like_sign_in(raw: &str) -> bool {
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    if ["login.", "signin.", "accounts.", "auth.", "sso.", "id."]
        .iter()
        .any(|p| host.starts_with(p))
    {
        return true;
    }
    url.path().split('/').any(|segment| {
        let s = segment.to_ascii_lowercase();
        let s = s.trim_end_matches(".php").trim_end_matches(".html").trim_end_matches(".aspx");
        matches!(
            s,
            "login" | "log-in" | "signin" | "sign-in" | "sign_in" | "auth" | "sso" | "oauth" | "authorize"
        )
    })
}

const PARKING_HOSTS: &[&str] = &[
    "sedo.com",
    "sedoparking.com",
    "dan.com",
    "afternic.com",
    "hugedomains.com",
    "parkingcrew.net",
    "bodis.com",
    "above.com",
    "undeveloped.com",
    "buydomains.com",
    "domainmarket.com",
    "perfectdomain.com",
    "parklogic.com",
];

fn is_parking_host(raw: &str) -> bool {
    let Some(host) = Url::parse(raw).ok().and_then(|u| u.host_str().map(str::to_ascii_lowercase))
    else {
        return false;
    };
    PARKING_HOSTS
        .iter()
        .any(|p| host == *p || host.ends_with(&format!(".{p}")))
}

const PARKING_PHRASES: &[&str] = &[
    "this domain is for sale",
    "this domain may be for sale",
    "the domain name is for sale",
    "domain name is for sale",
    "buy this domain",
    "this domain has expired",
    "domain is parked",
    "parked free, courtesy of",
    "sedoparking",
    "parkingcrew",
    "diese domain steht zum verkauf",
    "diese domain kaufen",
    "ce domaine est à vendre",
    "este dominio está a la venta",
];

fn mentions_parking(body: &str) -> bool {
    let lower = body.to_lowercase();
    PARKING_PHRASES.iter().any(|p| lower.contains(p))
}

/// The page's `<title>`, lowercased.
pub fn page_title(body: &str) -> Option<String> {
    let lower = body.to_lowercase();
    let start = lower.find("<title")?;
    let open_end = start + lower[start..].find('>')? + 1;
    let close = open_end + lower[open_end..].find("</title")?;
    let title = lower[open_end..close].split_whitespace().collect::<Vec<_>>().join(" ");
    (!title.is_empty()).then_some(title)
}

fn title_says_not_found(body: &str) -> bool {
    let Some(title) = page_title(body) else {
        return false;
    };
    let phrases = [
        "page not found",
        "seite nicht gefunden",
        "page introuvable",
        "página no encontrada",
        "pagina non trovata",
        "pagina niet gevonden",
    ];
    if phrases.iter().any(|p| title.contains(p)) {
        return true;
    }
    let has_404 = title.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "404");
    let error_words = ["not found", "error", "nicht gefunden", "fehler", "introuvable", "no encontrad", "oops"];
    title == "404" || (has_404 && error_words.iter().any(|w| title.contains(w)))
}

/// Addresses on a home or company network can't be checked from here
/// meaningfully (they only work on that network).
pub fn is_local_address(raw: &str) -> bool {
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    if host == "localhost"
        || [".local", ".localhost", ".lan", ".home", ".internal", ".intranet", ".corp"]
            .iter()
            .any(|s| host.ends_with(s))
        || !host.contains('.') && !host.contains(':')
    {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        Ok(IpAddr::V6(ip)) => ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00,
        Err(_) => false,
    }
}

/// Shorter versions of a link to try when it is dead, from longest to the
/// site's home page: `/blog/2015/post?id=1` → `/blog/2015/post`,
/// `/blog/2015`, `/blog`, `/`.
pub fn shorter_urls(raw: &str) -> Vec<String> {
    let Ok(mut url) = Url::parse(raw) else {
        return Vec::new();
    };
    url.set_fragment(None);
    let mut out = Vec::new();
    if url.query().is_some() {
        url.set_query(None);
        out.push(url.to_string());
    }
    let mut segments: Vec<String> = url
        .path()
        .split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    while !segments.is_empty() {
        segments.pop();
        url.set_path(&format!("/{}", segments.join("/")));
        out.push(url.to_string());
    }
    let original = normalize::key(raw);
    let mut seen = Vec::new();
    out.retain(|u| {
        let key = normalize::key(u);
        let keep = key != original && !seen.contains(&key);
        seen.push(key);
        keep
    });
    out
}

/// Parent folders tried for a broken link, besides the home page.
const NEARBY_TRIES: usize = 3;

/// Shorter links worth trying for a broken one, best first: up to three
/// nearby ones (without the `?query`, then parent folders), and always the
/// website's home page last, however deep the link was. If the link names a
/// language (`/kmu/de/...`), the home page in that language comes first.
pub fn rescue_candidates(raw: &str) -> Vec<String> {
    let (home, nearby): (Vec<String>, Vec<String>) =
        shorter_urls(raw).into_iter().partition(|u| path_depth(u) == 0);
    let mut out: Vec<String> = nearby.into_iter().take(NEARBY_TRIES).collect();
    if let (Some(root), Ok(url)) = (home.first(), Url::parse(raw)) {
        let language = url.path().split('/').find(|s| is_language_segment(s)).map(str::to_string);
        if let Some(language) = language {
            let localised = format!("{root}{language}");
            if !out.iter().any(|u| normalize::key(u) == normalize::key(&localised)) {
                out.push(localised);
            }
        }
    }
    out.extend(home);
    out
}

/// Whether a link is a website's home page (`/`, or just a language folder like `/de`).
pub fn is_home_page(raw: &str) -> bool {
    Url::parse(raw).is_ok_and(|u| {
        let segments: Vec<&str> = u.path().split('/').filter(|s| !s.is_empty()).collect();
        match segments.as_slice() {
            [] => true,
            [only] => is_language_segment(only) || matches!(*only, "index.html" | "index.htm" | "index.php" | "home.html"),
            _ => false,
        }
    })
}

/// The reason shown for a broken page whose website still works.
pub fn reason_with_working_site(http_status: Option<u16>, reason: Option<String>) -> Option<String> {
    match http_status {
        Some(404) => Some(
            "The page was not found (error 404), but the website itself still works. \
             If the page is private and needs a sign-in, it may still work in your browser."
                .into(),
        ),
        Some(410) => Some("The page was removed (error 410), but the website itself still works.".into()),
        _ => reason,
    }
}

/// Reads the Wayback Machine's "available" answer and returns the closest
/// snapshot's address.
pub fn parse_wayback(json: &str) -> Option<String> {
    let doc: serde_json::Value = serde_json::from_str(json).ok()?;
    let closest = doc.pointer("/archived_snapshots/closest")?;
    if closest.get("available").and_then(|v| v.as_bool()) != Some(true) {
        return None;
    }
    let url = closest.get("url")?.as_str()?;
    Some(url.replacen("http://", "https://", 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(original: &str, final_url: &str, status: u16, body: &str) -> LinkStatus {
        classify_answer(&Answer {
            original_url: original,
            final_url,
            http_status: status,
            body_head: body,
        })
        .status
    }

    #[test]
    fn plain_answers() {
        let page = "https://example.com/page";
        assert_eq!(answer(page, page, 200, "<title>Hello</title>"), LinkStatus::Ok);
        assert_eq!(answer(page, page, 404, ""), LinkStatus::Dead);
        assert_eq!(answer(page, page, 410, ""), LinkStatus::Dead);
        assert_eq!(answer(page, page, 403, ""), LinkStatus::Unknown);
        assert_eq!(answer(page, page, 500, ""), LinkStatus::Unknown);
        assert_eq!(answer(page, page, 401, ""), LinkStatus::Ok);
    }

    #[test]
    fn redirects() {
        // http → https and www are not a real move.
        assert_eq!(answer("http://example.com/a", "https://www.example.com/a/", 200, ""), LinkStatus::Ok);
        assert_eq!(
            answer("https://example.com/a", "https://example.com/b", 200, ""),
            LinkStatus::Redirected
        );
        assert_eq!(
            answer("https://example.com/old/page", "https://example.com/", 200, ""),
            LinkStatus::SoftDead
        );
        assert_eq!(
            answer("https://example.com/", "https://example.org/", 200, ""),
            LinkStatus::Redirected,
            "a home page moving to another home page is a move"
        );
        assert_eq!(
            answer("https://example.com/doc", "https://accounts.example.com/login?next=x", 200, ""),
            LinkStatus::Ok
        );
        assert_eq!(
            answer("https://example.com/staff", "https://example.com/professors/", 200, ""),
            LinkStatus::Redirected,
            "not mistaken for a sign-in page"
        );
        // The same page in another language, or with a different query, works.
        assert_eq!(answer("https://example.com/", "https://example.com/de/", 200, ""), LinkStatus::Ok);
        assert_eq!(
            answer("https://example.com/all", "https://example.com/zh-Hans/all", 200, ""),
            LinkStatus::Ok
        );
        assert_eq!(
            answer("https://example.com/de/shop/item", "https://example.com/en-ch/shop/item", 200, ""),
            LinkStatus::Ok
        );
        assert_eq!(
            answer("https://example.com/page", "https://example.com/page?session=1", 200, ""),
            LinkStatus::Ok
        );
        assert_eq!(
            answer("https://example.com/go/item", "https://example.com/item", 200, ""),
            LinkStatus::Redirected,
            "'go' is not a language"
        );
    }

    #[test]
    fn opened_shopify_shops() {
        let (link, home) = ("https://shop.example/password", "https://shop.example/");
        let shop = r#"<link rel="preconnect" href="https://cdn.shopify.com"><title>Shop</title>"#;
        assert_eq!(answer(link, home, 200, shop), LinkStatus::Ok);
        assert_eq!(answer(link, home, 200, "<title>Shop</title>"), LinkStatus::SoftDead, "not a Shopify shop");
        assert_eq!(answer("https://shop.example/products/x", home, 200, shop), LinkStatus::SoftDead);
    }

    #[test]
    fn soft_dead_and_parked_pages() {
        let page = "https://example.com/page";
        assert_eq!(
            answer(page, page, 200, "<html><TITLE>Page Not Found | Example</TITLE>"),
            LinkStatus::SoftDead
        );
        assert_eq!(answer(page, page, 200, "<title>404 - Seite nicht gefunden</title>"), LinkStatus::SoftDead);
        assert_eq!(answer(page, page, 200, "<title>404 Media</title>"), LinkStatus::Ok, "a site named 404");
        assert_eq!(
            answer(page, page, 200, "<p>This domain is for sale!</p>"),
            LinkStatus::Parked
        );
        assert_eq!(
            answer(page, "https://www.hugedomains.com/domain_profile.cfm?d=example", 200, ""),
            LinkStatus::Parked
        );
    }

    #[test]
    fn failures() {
        assert_eq!(classify_failure(&Failure::DomainNotFound).status, LinkStatus::Dead);
        assert_eq!(classify_failure(&Failure::Timeout).status, LinkStatus::Unknown);
        assert_eq!(classify_failure(&Failure::Certificate).status, LinkStatus::Unknown);
    }

    #[test]
    fn local_addresses() {
        assert!(is_local_address("http://localhost:3000/"));
        assert!(is_local_address("http://192.168.1.1/admin"));
        assert!(is_local_address("http://10.0.0.5/"));
        assert!(is_local_address("http://nas.local/"));
        assert!(is_local_address("http://router/"));
        assert!(is_local_address("http://[::1]:8080/"));
        assert!(!is_local_address("https://example.com/"));
        assert!(!is_local_address("http://8.8.8.8/"));
    }

    #[test]
    fn shorter_links() {
        assert_eq!(
            shorter_urls("https://example.com/blog/2015/post?id=1#top"),
            vec![
                "https://example.com/blog/2015/post",
                "https://example.com/blog/2015",
                "https://example.com/blog",
                "https://example.com/",
            ]
        );
        assert_eq!(shorter_urls("https://example.com/"), Vec::<String>::new());
        assert_eq!(shorter_urls("https://example.com/a/"), vec!["https://example.com/"]);
    }

    #[test]
    fn deep_links_always_try_the_home_page() {
        let deep = "https://www.example.ch/kmu/de/home/wissen/nachfolge/ende/aufloesung/schritte.html?x=1";
        assert_eq!(
            rescue_candidates(deep),
            vec![
                "https://www.example.ch/kmu/de/home/wissen/nachfolge/ende/aufloesung/schritte.html",
                "https://www.example.ch/kmu/de/home/wissen/nachfolge/ende/aufloesung",
                "https://www.example.ch/kmu/de/home/wissen/nachfolge/ende",
                "https://www.example.ch/de",
                "https://www.example.ch/",
            ]
        );
        assert_eq!(
            rescue_candidates("https://example.com/blog/post"),
            vec!["https://example.com/blog", "https://example.com/"]
        );
        assert!(rescue_candidates("https://example.com/").is_empty());
    }

    #[test]
    fn home_pages() {
        assert!(is_home_page("https://www.kmu.admin.ch/de"));
        assert!(is_home_page("https://example.com/"));
        assert!(is_home_page("https://example.com/en-us/"));
        assert!(is_home_page("https://example.com/index.html"));
        assert!(!is_home_page("https://example.com/blog"));
        assert!(!is_home_page("https://example.com/de/blog"));
    }

    #[test]
    fn wayback_answers() {
        let found = r#"{"archived_snapshots":{"closest":{"available":true,"url":"http://web.archive.org/web/2015/http://old.example/","timestamp":"2015","status":"200"}}}"#;
        assert_eq!(
            parse_wayback(found).as_deref(),
            Some("https://web.archive.org/web/2015/http://old.example/")
        );
        assert_eq!(parse_wayback(r#"{"archived_snapshots":{}}"#), None);
    }
}
