//! Which addresses are of one site, so a login saved for `google.com` can be offered
//! on `accounts.google.com`.
//!
//! A site is the part of a host someone registered: one label under a suffix of the
//! public suffix list (`example.co.uk`, and `josh.github.io`, whose neighbours are
//! other people's). A host with no known suffix (an IP address, `pi.local`) is
//! only ever itself.

/// The host in a normalised origin, without its port.
fn host(origin: &str) -> &str {
    let rest = origin.split_once("://").map_or(origin, |(_, r)| r);
    if rest.starts_with('[') {
        return rest;
    }
    rest.split_once(':').map_or(rest, |(h, _)| h)
}

/// The registered domain `origin` is under, if it is under one.
fn registered(origin: &str) -> Option<&str> {
    let host = host(origin);
    let domain = psl::domain(host.as_bytes())?;
    if !domain.suffix().is_known() {
        return None;
    }
    std::str::from_utf8(domain.as_bytes()).ok()
}

/// Whether a login saved for `saved` may be offered on a page of `page`, once the
/// person agrees: both of one site, and the page https. (Both normalised origins.)
pub fn related(saved: &str, page: &str) -> bool {
    page.starts_with("https://") && registered(page).is_some_and(|site| registered(saved) == Some(site))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_of_one_site_are_related() {
        for (saved, page) in [
            ("https://google.com", "https://accounts.google.com"),
            ("https://www.bbc.co.uk", "https://account.bbc.co.uk"),
            ("https://login.example.com", "https://example.com"),
            // Old logins were often saved from the http page.
            ("http://example.com", "https://example.com"),
            ("https://example.com:8443", "https://example.com"),
        ] {
            assert!(related(saved, page), "{saved} on {page}");
        }
    }

    #[test]
    fn other_sites_are_not() {
        for (saved, page) in [
            ("https://google.com", "https://google.com.evil.example"),
            ("https://google.com", "https://notgoogle.com"),
            ("https://bbc.co.uk", "https://evil.co.uk"),
            // Anyone can have a page under these.
            ("https://josh.github.io", "https://evil.github.io"),
            ("https://github.io", "https://evil.github.io"),
            // The same last numbers, or a made-up suffix, make no site.
            ("https://192.168.86.51", "https://10.0.86.51"),
            ("https://nas.local", "https://evil.local"),
            ("https://a.lan", "https://b.a.lan"),
            ("http://localhost:8080", "https://localhost"),
            ("https://[::1]:8080", "https://[::1]"),
            // A page anyone on the way can read.
            ("https://example.com", "http://www.example.com"),
        ] {
            assert!(!related(saved, page), "{saved} on {page}");
        }
    }
}
