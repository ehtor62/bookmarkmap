//! URL normalization: decides when two bookmarks point to the same page.
//!
//! The key ignores differences that almost never change the page:
//! http vs https, a leading `www.`, a trailing slash, tracking parameters
//! (`utm_*`, `fbclid`, ...) and in-page anchors (`#section`). Anchors that
//! look like app routes (`#/inbox`, `#!/page`) are kept, because single-page
//! apps use them to show different pages.

use url::Url;

/// Query parameters that only track where a click came from.
const TRACKING_PARAMS: &[&str] = &[
    "fbclid", "gclid", "dclid", "gbraid", "wbraid", "msclkid", "yclid", "igshid", "mc_cid",
    "mc_eid", "_hsenc", "_hsmkt", "mkt_tok",
];

fn is_tracking_param(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("utm_") || TRACKING_PARAMS.contains(&name.as_str())
}

/// Returns the duplicate-merging key for a bookmarked URL, or `None` for
/// things that are not web pages (bookmarklets, browser-internal pages, ...).
pub fn key(raw: &str) -> Option<String> {
    let url = Url::parse(raw.trim()).ok()?;
    let scheme = url.scheme();
    let scheme_prefix = match scheme {
        "http" | "https" => String::new(),
        "ftp" | "file" => format!("{scheme}://"),
        _ => return None,
    };

    let host = url.host_str().unwrap_or("");
    let host = host.strip_prefix("www.").unwrap_or(host);
    let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();

    let mut path = url.path().trim_end_matches('/').to_string();
    if path == "/" {
        path.clear();
    }

    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(name, _)| !is_tracking_param(name))
        .map(|(n, v)| (n.into_owned(), v.into_owned()))
        .collect();
    let query = if kept.is_empty() {
        String::new()
    } else {
        let mut ser = url::form_urlencoded::Serializer::new(String::from("?"));
        for (n, v) in &kept {
            ser.append_pair(n, v);
        }
        ser.finish()
    };

    let fragment = match url.fragment() {
        Some(f) if f.starts_with('/') || f.starts_with('!') => format!("#{f}"),
        _ => String::new(),
    };

    Some(format!("{scheme_prefix}{host}{port}{path}{query}{fragment}"))
}

/// The site name shown in the UI, e.g. `example.com`.
pub fn display_host(raw: &str) -> String {
    match Url::parse(raw.trim()) {
        Ok(url) => match url.host_str() {
            Some(h) => h.strip_prefix("www.").unwrap_or(h).to_string(),
            None => url.scheme().to_string(),
        },
        Err(_) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(a: &str, b: &str) {
        assert_eq!(key(a), key(b), "{a} vs {b}");
    }

    #[test]
    fn merges_trivial_differences() {
        same("https://www.Example.com/", "http://example.com");
        same("https://example.com/docs/", "https://example.com/docs");
        same("https://example.com/a?utm_source=x&id=5&fbclid=y", "https://example.com/a?id=5");
        same("https://example.com/page#section-2", "https://example.com/page");
        same("https://example.com:443/x", "https://example.com/x");
    }

    #[test]
    fn keeps_real_differences() {
        assert_ne!(key("https://example.com/a"), key("https://example.com/b"));
        assert_ne!(key("https://example.com/?id=1"), key("https://example.com/?id=2"));
        assert_ne!(key("https://app.example.com/#/inbox"), key("https://app.example.com/#/sent"));
        assert_ne!(key("https://example.com:8080/"), key("https://example.com/"));
        assert_ne!(key("https://blog.example.com/"), key("https://example.com/"));
    }

    #[test]
    fn skips_non_pages() {
        assert_eq!(key("javascript:alert(1)"), None);
        assert_eq!(key("edge://settings"), None);
        assert_eq!(key("place:sort=8&maxResults=10"), None);
        assert_eq!(key("not a url"), None);
        assert!(key("file:///C:/Users/me/notes.html").is_some());
    }

    #[test]
    fn shows_site_name() {
        assert_eq!(display_host("https://www.example.com/path"), "example.com");
        assert_eq!(display_host("file:///C:/notes.html"), "file");
    }
}
