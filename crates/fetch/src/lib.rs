//! Fetching one web resource safely, for a service that reads untrusted URLs
//! (feedd, and Mail's and Feeds' pictures from the web). [`get`] follows the rules every
//! fetch must keep, whatever the page says:
//!
//! - **HTTPS only**, to port 443, with certificates checked against Mozilla's
//!   roots. No cookies, no `Referer`, nothing about the user is sent.
//! - **Public addresses only.** The host is resolved here, every address it
//!   resolves to must be public unicast ([`addr::is_public`]), and the
//!   connection goes to a checked address, so DNS can't be rebound between the
//!   check and the connection. A name that resolves to any private address is
//!   refused outright.
//! - **Every redirect is a new fetch**, checked again from the start, at most
//!   [`Policy::redirects`] of them.
//! - **Bounded**: one deadline for the whole fetch (a server that drips a byte
//!   at a time runs into it), a cap on the headers, on the body as sent, and on
//!   the body once gzip is undone (a gzip bomb stops at the cap).
//! - **Sending is a form's values only** ([`Request::post`]): at most
//!   [`MAX_POST`] bytes, as `application/x-www-form-urlencoded`, with
//!   nothing else about the user, and never passed on to another host by a
//!   redirect.
//! - **Conditional**: an `ETag` and `Last-Modified` from the last fetch are
//!   sent, and a 304 comes back as [`Fetched::NotModified`].
//!
//! The `net-fetch` program runs this sandboxed, one fetch per process; a
//! service runs net-fetch with [`helper::NetFetch`].

pub mod addr;
pub mod helper;
mod http;

use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// The most a URL may be.
pub const MAX_URL: usize = 4096;

/// Turns a host and port into addresses.
pub type Resolve = Arc<dyn Fn(&str, u16) -> std::io::Result<Vec<IpAddr>> + Send + Sync>;

/// What may be fetched, and how much.
#[derive(Clone)]
pub struct Policy {
    /// The whole fetch, redirects included.
    pub deadline: Duration,
    /// Redirects followed, at most.
    pub redirects: u32,
    /// The response's status line and headers, in bytes.
    pub max_headers: usize,
    /// The body, in bytes, both as sent and once gzip is undone.
    pub max_body: usize,
    /// What `User-Agent` says.
    pub user_agent: String,
    /// Certificates trusted. Mozilla's roots, normally.
    pub roots: Arc<rustls::RootCertStore>,
    /// Which port URLs may name: 443, normally (`None` for any, in tests).
    pub port: Option<u16>,
    /// Which addresses may be connected to: [`addr::is_public`], normally.
    pub allow: fn(IpAddr) -> bool,
    /// How names become addresses: the system's resolver, normally.
    pub resolve: Resolve,
}

impl Default for Policy {
    fn default() -> Policy {
        let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        Policy {
            deadline: Duration::from_secs(30),
            redirects: 5,
            max_headers: 64 * 1024,
            max_body: MAX_BODY,
            user_agent: "IdealOS-Feeds/0.1".into(),
            roots: Arc::new(roots),
            port: Some(443),
            allow: addr::is_public,
            resolve: Arc::new(system_resolve),
        }
    }
}

fn system_resolve(host: &str, port: u16) -> std::io::Result<Vec<IpAddr>> {
    Ok((host, port).to_socket_addrs()?.map(|a| a.ip()).collect())
}

/// One fetch, as a service asks for it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub url: String,
    /// The `ETag` the last fetch gave, sent as `If-None-Match`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    /// The `Last-Modified` the last fetch gave, sent as `If-Modified-Since`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
    /// What `Accept` says, if not `*/*`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accept: Option<String>,
    /// A bigger body than the policy's is wanted: at most this many bytes,
    /// up to [`MAX_ASKED_BODY`] (a picture the user asked for). Such a fetch
    /// gets [`BIG_DEADLINE`] rather than the policy's deadline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_body: Option<usize>,
    /// What `User-Agent` says, if not what the policy does: which app asks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    /// Tell how the body's coming as it comes: net-fetch writes a
    /// `{"progress": …}` line every so often before its answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub progress: bool,
    /// Send this instead of only asking: a form's values, as a browser
    /// writes them (`a=1&b=two+words`), in a `POST`, at most [`MAX_POST`]
    /// bytes. For a form the user chose to send (Web Lite); nothing else
    /// about them goes with it. See [`get`] for what a redirect does to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post: Option<String>,
}

/// How much of a body has come: bytes so far, and of how many, if the server
/// said. The same [`protocol::progress::Progress`] every service tells.
pub use protocol::progress::Progress;

/// The most a [`Request`] may send in its `post`, in bytes.
pub const MAX_POST: usize = 32 * 1024;
/// The most body a fetch takes, normally.
pub const MAX_BODY: usize = 8 * 1024 * 1024;
/// The most body a [`Request`] may ask for.
pub const MAX_ASKED_BODY: usize = 64 * 1024 * 1024;
/// How long a fetch that asked for a bigger body may take.
pub const BIG_DEADLINE: Duration = Duration::from_secs(120);

impl Policy {
    /// This policy as `req` asks to bend it: a bigger body, and longer for it,
    /// and another `User-Agent`.
    pub fn for_request(&self, req: &Request) -> Policy {
        let mut p = self.clone();
        if let Some(max) = req.max_body.filter(|&m| m > p.max_body) {
            p.max_body = max.min(MAX_ASKED_BODY);
            p.deadline = p.deadline.max(BIG_DEADLINE);
        }
        if let Some(agent) = &req.user_agent {
            p.user_agent = agent.clone();
        }
        p
    }
}

/// What a fetch got.
#[derive(Debug, Clone, PartialEq)]
pub enum Fetched {
    /// The resource, gzip undone.
    Ok(Response),
    /// It hasn't changed since the `etag` or `last_modified` sent (304).
    NotModified,
}

/// A resource as fetched.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Response {
    /// The final status: 200, or another the server sent (a 404, a 429).
    pub status: u16,
    /// Where it came from, after redirects.
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
    /// `Retry-After`, as the server wrote it (seconds or a date).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after: Option<String>,
    /// Whether a redirect said the move is for good (301 or 308), so the
    /// subscription should change to `url`.
    #[serde(default)]
    pub moved: bool,
    #[serde(skip)]
    pub body: Vec<u8>,
}

/// Why a fetch failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum Error {
    /// Not an `https:` URL this may fetch (another scheme, a port, user info).
    BadUrl(String),
    /// The name didn't resolve.
    Dns(String),
    /// It resolves to, or names, an address that isn't public.
    Forbidden(String),
    /// Couldn't connect, or TLS failed (a bad certificate included).
    Connect(String),
    /// The fetch took longer than the deadline.
    Timeout,
    /// The headers or the body were bigger than allowed.
    TooBig,
    /// More redirects than allowed, or one without a usable `Location`.
    Redirects(String),
    /// The server's answer wasn't HTTP this understands.
    Protocol(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::BadUrl(why) => write!(f, "not an address that can be fetched: {why}"),
            Error::Dns(why) => write!(f, "couldn't find the server: {why}"),
            Error::Forbidden(why) => write!(f, "not a public address: {why}"),
            Error::Connect(why) => write!(f, "couldn't connect: {why}"),
            Error::Timeout => f.write_str("it took too long"),
            Error::TooBig => f.write_str("it's too big"),
            Error::Redirects(why) => write!(f, "too many redirects: {why}"),
            Error::Protocol(why) => write!(f, "the server's answer didn't make sense: {why}"),
        }
    }
}

impl std::error::Error for Error {}

/// An `https:` URL split up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url {
    /// Lower case, without brackets for IPv6.
    pub host: String,
    pub port: u16,
    /// The path and query, starting with `/`.
    pub target: String,
}

impl Url {
    /// `url` if it's an `https:` URL `policy` allows: no user info, a host,
    /// the allowed port. The fragment is dropped.
    pub fn parse(url: &str, policy: &Policy) -> Result<Url, Error> {
        let bad = |why: &str| Err(Error::BadUrl(why.into()));
        let url = url.trim();
        if url.len() > MAX_URL {
            return bad("too long");
        }
        if url.chars().any(|c| c.is_control() || c == ' ' || c == '\\') {
            return bad("spaces or control characters");
        }
        let Some((scheme, rest)) = url.split_once("://") else { return bad("no scheme") };
        if !scheme.eq_ignore_ascii_case("https") {
            return bad("only https: is fetched");
        }
        let rest = rest.split('#').next().unwrap_or("");
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(end);
        if authority.contains('@') {
            return bad("user info");
        }
        let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
            let Some((h, after)) = v6.split_once(']') else { return bad("an unclosed IPv6 address") };
            (h, after.strip_prefix(':'))
        } else {
            match authority.rsplit_once(':') {
                Some((h, p)) => (h, Some(p)),
                None => (authority, None),
            }
        };
        if host.is_empty() {
            return bad("no host");
        }
        if !host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '_')) {
            return bad("a host that isn't plain ASCII");
        }
        let port = match port {
            None | Some("") => 443,
            Some(p) => p.parse::<u16>().map_err(|_| Error::BadUrl("a bad port".into()))?,
        };
        if policy.port.is_some_and(|only| only != port) {
            return bad("only port 443 is fetched");
        }
        let target = if tail.is_empty() {
            "/".to_string()
        } else if tail.starts_with('?') {
            format!("/{tail}")
        } else {
            tail.to_string()
        };
        Ok(Url { host: host.to_ascii_lowercase(), port, target })
    }

    fn origin(&self) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        if self.port == 443 { format!("https://{host}") } else { format!("https://{host}:{}", self.port) }
    }

    /// The URL as text.
    pub fn as_string(&self) -> String {
        format!("{}{}", self.origin(), self.target)
    }

    /// Redirect target `location`, resolved against this URL.
    fn join(&self, location: &str) -> String {
        let l = location.trim();
        if l.contains("://") && l.find("://") < l.find(['/', '?']) {
            l.to_string()
        } else if let Some(net) = l.strip_prefix("//") {
            format!("https://{net}")
        } else if l.starts_with('/') {
            format!("{}{l}", self.origin())
        } else {
            let path = self.target.split('?').next().unwrap_or("/");
            let dir = &path[..path.rfind('/').map_or(0, |i| i + 1)];
            format!("{}{dir}{l}", self.origin())
        }
    }
}

/// Fetch `req` under `policy`.
///
/// A request with a `post` sends it, and no `ETag` or date with it. Where the
/// answer redirects, what a browser does: after 301, 302 or 303 the new
/// address is only asked for, the values not sent again; after 307 or 308
/// they are sent again, but only to the same host: a server can't hand what
/// the user typed to another one.
pub fn get(req: &Request, policy: &Policy) -> Result<Fetched, Error> {
    get_with(req, policy, &mut |_| {})
}

/// [`get`], telling `progress` how much of the body has come as it comes.
pub fn get_with(
    req: &Request,
    policy: &Policy,
    progress: &mut dyn FnMut(Progress),
) -> Result<Fetched, Error> {
    let started = Instant::now();
    let mut url = Url::parse(&req.url, policy)?;
    let mut post = req.post.as_deref();
    if post.is_some_and(|p| p.len() > MAX_POST) {
        return Err(Error::TooBig);
    }
    let mut moved = true;
    for hop in 0..=policy.redirects {
        let left = policy.deadline.checked_sub(started.elapsed()).ok_or(Error::Timeout)?;
        let addrs = addresses(&url, policy)?;
        let conditional = hop == 0 && req.post.is_none();
        let r = http::get(&url, &addrs, req, post, conditional, policy, Instant::now() + left, progress)?;
        match r.status {
            301 | 302 | 303 | 307 | 308 => {
                let location = r.header("location").ok_or_else(|| Error::Redirects("no Location".into()))?;
                moved &= matches!(r.status, 301 | 308);
                let next = Url::parse(&url.join(location), policy)?;
                if post.is_some() {
                    if !matches!(r.status, 307 | 308) {
                        post = None;
                    } else if (&next.host, next.port) != (&url.host, url.port) {
                        return Err(Error::Redirects("a form's values sent on to another site".into()));
                    }
                }
                url = next;
            }
            304 if conditional => return Ok(Fetched::NotModified),
            status => {
                return Ok(Fetched::Ok(Response {
                    status,
                    url: url.as_string(),
                    content_type: r.header("content-type").map(str::to_owned),
                    etag: r.header("etag").map(str::to_owned),
                    last_modified: r.header("last-modified").map(str::to_owned),
                    retry_after: r.header("retry-after").map(str::to_owned),
                    moved: moved && hop > 0,
                    body: r.body,
                }));
            }
        }
    }
    Err(Error::Redirects(format!("more than {}", policy.redirects)))
}

/// Where `url`'s host may be reached: every address it resolves to, if all
/// are allowed.
fn addresses(url: &Url, policy: &Policy) -> Result<Vec<SocketAddr>, Error> {
    let ips = match url.host.parse::<IpAddr>() {
        Ok(ip) => vec![ip],
        Err(_) => {
            (policy.resolve)(&url.host, url.port).map_err(|e| Error::Dns(format!("{}: {e}", url.host)))?
        }
    };
    if ips.is_empty() {
        return Err(Error::Dns(format!("{}: no addresses", url.host)));
    }
    if let Some(bad) = ips.iter().find(|ip| !(policy.allow)(**ip)) {
        return Err(Error::Forbidden(format!("{} is {bad}", url.host)));
    }
    Ok(ips.into_iter().map(|ip| SocketAddr::new(ip, url.port)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_may_ask_for_a_bigger_body_within_bounds() {
        let p = Policy::default();
        let plain = p.for_request(&Request::default());
        assert_eq!((plain.max_body, plain.deadline), (MAX_BODY, p.deadline));
        let small = p.for_request(&Request { max_body: Some(1024), ..Request::default() });
        assert_eq!(small.max_body, MAX_BODY, "never less than the policy's");
        let big = p.for_request(&Request { max_body: Some(20 << 20), ..Request::default() });
        assert_eq!((big.max_body, big.deadline), (20 << 20, BIG_DEADLINE));
        let huge = p.for_request(&Request { max_body: Some(usize::MAX), ..Request::default() });
        assert_eq!(huge.max_body, MAX_ASKED_BODY);
        assert_eq!(plain.user_agent, p.user_agent);
        let named = p.for_request(&Request { user_agent: Some("Other/1".into()), ..Request::default() });
        assert_eq!(named.user_agent, "Other/1");
    }

    #[test]
    fn only_https_urls_to_port_443_parse() {
        let p = Policy::default();
        let u = Url::parse("HTTPS://Blog.Example.com/feed.xml?x=1#top", &p).unwrap();
        assert_eq!(u, Url { host: "blog.example.com".into(), port: 443, target: "/feed.xml?x=1".into() });
        assert_eq!(Url::parse("https://example.com", &p).unwrap().target, "/");
        assert_eq!(Url::parse("https://example.com?q", &p).unwrap().target, "/?q");
        assert_eq!(Url::parse("https://[2606:4700::1]/x", &p).unwrap().host, "2606:4700::1");
        assert_eq!(Url::parse("https://example.com:443/", &p).unwrap().port, 443);
        for bad in [
            "http://example.com/",
            "ftp://example.com/",
            "file:///etc/passwd",
            "https://user:pw@example.com/",
            "https://example.com:8443/",
            "https://example.com:x/",
            "https:///path",
            "https://exa mple.com/",
            "https://exämple.com/",
            "example.com/feed",
            "javascript:alert(1)",
        ] {
            assert!(matches!(Url::parse(bad, &p), Err(Error::BadUrl(_))), "{bad}");
        }
    }

    #[test]
    fn redirect_targets_resolve_against_the_url() {
        let u = Url::parse("https://a.example/blog/feed.xml?x", &Policy::default()).unwrap();
        assert_eq!(u.join("https://b.example/x"), "https://b.example/x");
        assert_eq!(u.join("//c.example/y"), "https://c.example/y");
        assert_eq!(u.join("/rss"), "https://a.example/rss");
        assert_eq!(u.join("atom.xml"), "https://a.example/blog/atom.xml");
        // Another scheme parses as one, and is refused when parsed.
        assert_eq!(u.join("http://a.example/"), "http://a.example/");
    }

    #[test]
    fn names_resolving_to_any_private_address_are_refused() {
        let p = Policy {
            resolve: Arc::new(|host, _| {
                Ok(match host {
                    "mixed.test" => vec!["93.184.215.14".parse().unwrap(), "10.0.0.1".parse().unwrap()],
                    "inside.test" => vec!["192.168.1.1".parse().unwrap()],
                    _ => vec!["93.184.215.14".parse().unwrap()],
                })
            }),
            ..Policy::default()
        };
        let at = |u: &str| addresses(&Url::parse(u, &p).unwrap(), &p);
        assert!(matches!(at("https://mixed.test/"), Err(Error::Forbidden(_))));
        assert!(matches!(at("https://inside.test/"), Err(Error::Forbidden(_))));
        assert!(matches!(at("https://127.0.0.1/"), Err(Error::Forbidden(_))));
        assert!(matches!(at("https://[::1]/"), Err(Error::Forbidden(_))));
        assert_eq!(at("https://public.test/").unwrap(), ["93.184.215.14:443".parse().unwrap()]);
    }
}
