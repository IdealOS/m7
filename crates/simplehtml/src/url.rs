//! Resolving relative URLs against a page's base (RFC 3986, section 5), for
//! pages that come from the web, such as a feed's articles. Only `http:` and
//! `https:` bases are taken; what doesn't parse is left alone.

/// An absolute web URL, split into the parts relative references replace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Base {
    /// `http` or `https`, lower case.
    scheme: String,
    /// `host[:port]`, with any user info.
    authority: String,
    /// Starts with `/`.
    path: String,
    /// Without its `?`.
    query: Option<String>,
}

impl Base {
    /// `url` as a base, if it's an absolute `http:` or `https:` URL with a host.
    pub fn parse(url: &str) -> Option<Base> {
        let url = url.trim();
        let (scheme, rest) = url.split_once(':')?;
        let scheme = scheme.to_ascii_lowercase();
        if scheme != "http" && scheme != "https" {
            return None;
        }
        let rest = rest.strip_prefix("//")?;
        let rest = rest.split('#').next().unwrap_or("");
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        let authority = &rest[..end];
        if authority.is_empty() || authority.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return None;
        }
        let tail = &rest[end..];
        let (path, query) = match tail.split_once('?') {
            Some((p, q)) => (p, Some(q.to_string())),
            None => (tail, None),
        };
        let path = if path.is_empty() { "/".to_string() } else { path.to_string() };
        Some(Base { scheme, authority: authority.to_string(), path, query })
    }

    /// `reference` resolved against this base, or `None` when it needs no
    /// resolving: it's empty, has a scheme of its own (`https:`, `mailto:`), or
    /// is only a `#fragment` (a place on this page).
    pub fn join(&self, reference: &str) -> Option<String> {
        let r = reference.trim();
        if r.is_empty() || r.starts_with('#') || has_scheme(r) {
            return None;
        }
        let (r, fragment) = match r.split_once('#') {
            Some((a, f)) => (a, Some(f)),
            None => (r, None),
        };
        let (rpath, rquery) = match r.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (r, None),
        };
        let mut out = String::with_capacity(self.authority.len() + r.len() + 16);
        if let Some(net) = rpath.strip_prefix("//") {
            // A network-path reference: only the scheme is kept.
            out.push_str(&self.scheme);
            out.push_str("://");
            let end = net.find('/').unwrap_or(net.len());
            out.push_str(&net[..end]);
            out.push_str(&remove_dots(if end == net.len() { "/" } else { &net[end..] }));
        } else {
            out.push_str(&self.scheme);
            out.push_str("://");
            out.push_str(&self.authority);
            if rpath.is_empty() {
                out.push_str(&self.path);
                if rquery.is_none()
                    && let Some(q) = &self.query
                {
                    out.push('?');
                    out.push_str(q);
                }
            } else if rpath.starts_with('/') {
                out.push_str(&remove_dots(rpath));
            } else {
                // Merge: the base's path up to its last `/`, then the reference.
                let dir = &self.path[..self.path.rfind('/').map_or(0, |i| i + 1)];
                out.push_str(&remove_dots(&format!("{dir}{rpath}")));
            }
        }
        if let Some(q) = rquery {
            out.push('?');
            out.push_str(q);
        }
        if let Some(f) = fragment {
            out.push('#');
            out.push_str(f);
        }
        Some(out)
    }
}

/// Whether `r` starts with a scheme (`letter *(letter / digit / + / - / .) :`).
fn has_scheme(r: &str) -> bool {
    let Some(colon) = r.find(':') else { return false };
    let s = &r[..colon];
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// `path` with its `.` and `..` segments taken out (RFC 3986, 5.2.4).
fn remove_dots(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let segments: Vec<&str> = path.split('/').collect();
    let last = segments.len() - 1;
    for (i, seg) in segments.iter().enumerate() {
        match *seg {
            "." => {
                if i == last {
                    out.push("");
                }
            }
            ".." => {
                if out.len() > 1 {
                    out.pop();
                }
                if i == last {
                    out.push("");
                }
            }
            s => out.push(s),
        }
    }
    let joined = out.join("/");
    if joined.starts_with('/') { joined } else { format!("/{joined}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_resolve_as_rfc_3986_says() {
        // RFC 3986 section 5.4's examples, against its base.
        let b = Base::parse("http://a/b/c/d;p?q").unwrap();
        let cases = [
            ("g", "http://a/b/c/g"),
            ("./g", "http://a/b/c/g"),
            ("g/", "http://a/b/c/g/"),
            ("/g", "http://a/g"),
            ("//g", "http://g/"),
            ("?y", "http://a/b/c/d;p?y"),
            ("g?y", "http://a/b/c/g?y"),
            ("g#s", "http://a/b/c/g#s"),
            ("g?y#s", "http://a/b/c/g?y#s"),
            (";x", "http://a/b/c/;x"),
            ("g;x", "http://a/b/c/g;x"),
            (".", "http://a/b/c/"),
            ("./", "http://a/b/c/"),
            ("..", "http://a/b/"),
            ("../", "http://a/b/"),
            ("../g", "http://a/b/g"),
            ("../..", "http://a/"),
            ("../../g", "http://a/g"),
            ("../../../g", "http://a/g"),
            ("/./g", "http://a/g"),
            ("/../g", "http://a/g"),
            ("g.", "http://a/b/c/g."),
            ("..g", "http://a/b/c/..g"),
            ("./../g", "http://a/b/g"),
            ("g/./h", "http://a/b/c/g/h"),
            ("g/../h", "http://a/b/c/h"),
        ];
        for (r, want) in cases {
            assert_eq!(b.join(r).as_deref(), Some(want), "{r}");
        }
        // These need no resolving.
        for r in ["", "#s", "https://x.example/", "mailto:a@b.example", "  "] {
            assert_eq!(b.join(r), None, "{r:?}");
        }
    }

    #[test]
    fn only_absolute_web_urls_are_bases() {
        assert!(Base::parse("https://Example.com").is_some_and(|b| b.path == "/"));
        assert_eq!(
            Base::parse("HTTPS://example.com/blog/feed.xml").unwrap().join("post/1.html").as_deref(),
            Some("https://example.com/blog/post/1.html")
        );
        for bad in
            ["/feed.xml", "feed.xml", "file:///etc/passwd", "javascript:alert(1)", "https:///x", "ftp://x/"]
        {
            assert_eq!(Base::parse(bad), None, "{bad}");
        }
    }
}
