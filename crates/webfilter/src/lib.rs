//! Which of a web page's requests are for adverts or trackers. Web
//! (browser-host) and Web Lite (weblited) don't make those: the scripts and
//! frames they bring are most of what a news page takes in memory
//! (docs/pi4-web-memory.md).
//!
//! It goes by domain alone, from a list built in (`domains.txt`). So an advert
//! a site serves itself still shows, and a site's own address always works.

use std::collections::HashSet;
use std::sync::LazyLock;

/// The `Setting` that turns blocking off (`false`); without one it's on.
pub const SETTING: &str = "web.block_ads";

static DOMAINS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| listed().collect());

fn listed() -> impl Iterator<Item = &'static str> {
    include_str!("domains.txt").lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'))
}

/// Whether a page on `page` (its host, if it has one) shouldn't ask `host` for
/// anything. Not for the page itself: an address someone opens is always
/// fetched, listed or not, and so is what such a page asks its own domain for.
pub fn blocks(host: &str, page: Option<&str>) -> bool {
    match entry(host) {
        Some(domain) => page.and_then(entry) != Some(domain),
        None => false,
    }
}

/// As [`blocks`], of whole addresses.
pub fn blocks_url(url: &str, page: &str) -> bool {
    host(url).is_some_and(|h| blocks(h, host(page)))
}

/// The host in an `http:` or `https:` address.
fn host(url: &str) -> Option<&str> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    let authority = rest.split(['/', '?', '#', '\\']).next()?;
    let host = authority.rsplit('@').next()?;
    host.split(':').next().filter(|h| !h.is_empty())
}

/// The listed domain that `host` is, or is under.
fn entry(host: &str) -> Option<&'static str> {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let mut rest = host.as_str();
    loop {
        if let Some(domain) = DOMAINS.get(rest) {
            return Some(domain);
        }
        rest = rest.split_once('.')?.1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listed_domain_and_all_under_it_are_blocked() {
        let news = Some("www.theverge.com");
        assert!(blocks("doubleclick.net", news));
        assert!(blocks("securepubads.g.doubleclick.net", news));
        assert!(blocks("AD.DoubleClick.net.", news));
        assert!(!blocks("notdoubleclick.net", news));
        assert!(!blocks("doubleclick.net.example.com", news));
        assert!(!blocks("net", news));
        assert!(!blocks("", news));
    }

    #[test]
    fn a_host_is_listed_without_the_rest_of_its_domain() {
        assert!(blocks("px.ads.linkedin.com", None));
        assert!(!blocks("www.linkedin.com", None));
    }

    #[test]
    fn a_listed_sites_own_page_works() {
        assert!(!blocks("static.criteo.com", Some("www.criteo.com")));
        assert!(blocks("static.criteo.com", Some("www.taboola.com")));
    }

    #[test]
    fn addresses_go_by_their_host() {
        let page = "https://arstechnica.com/";
        assert!(blocks_url("https://ad.doubleclick.net:443/x?u=https://arstechnica.com/", page));
        assert!(blocks_url("HTTP://user@doubleclick.net?x", page));
        assert!(!blocks_url("https://arstechnica.com/doubleclick.net/", page));
        assert!(!blocks_url("https://arstechnica.com?https://doubleclick.net/", page));
        assert!(!blocks_url("data:image/png;base64,//doubleclick.net/", page));
        assert!(!blocks_url("https://static.criteo.com/a.js", "https://www.criteo.com/"));
    }

    /// What the must-work sites and page parts that break without them use.
    #[test]
    fn what_pages_need_is_not_listed() {
        for host in [
            "upload.wikimedia.org",
            "i.guim.co.uk",
            "github.githubassets.com",
            "duckduckgo.com",
            "docs.google.com",
            "accounts.google.com",
            "play.google.com",
            "fonts.googleapis.com",
            "www.gstatic.com",
            "cdn.jsdelivr.net",
            "challenges.cloudflare.com",
            "cdn.cookielaw.org",
            "js.stripe.com",
            "www.youtube.com",
            "imasdk.googleapis.com",
        ] {
            assert!(!blocks(host, None), "{host}");
        }
    }

    #[test]
    fn the_list_is_tidy() {
        let all: Vec<_> = listed().collect();
        assert!(all.len() > 200);
        for pair in all.windows(2) {
            assert!(pair[0] < pair[1], "{} comes before {}", pair[1], pair[0]);
        }
        for domain in all {
            let fine = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || ".-".contains(c);
            assert!(domain.contains('.') && domain.chars().all(fine), "{domain:?} isn't a domain");
            let above = domain.split_once('.').unwrap().1;
            assert_eq!(entry(above), None, "{domain} is under a listed domain already");
        }
    }
}
