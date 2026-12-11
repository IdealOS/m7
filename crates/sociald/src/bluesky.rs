//! Bluesky over XRPC: signing in with an app password, keeping the session
//! fresh, and posting.
//!
//! A session is two tokens from `com.atproto.server.createSession`: a short
//! access token (minutes) for each request, and a long refresh token (weeks)
//! that `refreshSession` swaps for a new pair. Both are kept in secretsd as a
//! [`Session`]; the app password is not. Requests go to the account's own PDS,
//! named in the DID document the session comes with, which may not be the
//! server the user signed in through (bsky.social hands accounts out to many).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::facets;
use crate::http::{Body, Http, Request};

/// What went wrong, as sociald tells apps.
#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// Bluesky said no: a wrong password, a post it won't take. In its words.
    Refused(String),
    /// The session and its refresh are no good: sign in again.
    SignedOut,
    /// Bluesky couldn't be reached, was busy, or made no sense.
    Unavailable(String),
}

/// A signed-in account, as kept in secretsd.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub did: String,
    pub handle: String,
    /// The account's PDS, such as `https://morel.us-east.host.bsky.network`.
    pub pds: String,
    pub access: String,
    pub refresh: String,
    /// Bluesky refused the session and its refresh.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub signed_out: bool,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("did", &self.did)
            .field("handle", &self.handle)
            .field("pds", &self.pds)
            .field("signed_out", &self.signed_out)
            .finish_non_exhaustive()
    }
}

/// `server` made fit to sign in through: `https:`, no trailing slash.
pub fn server_url(server: &str) -> Result<String, String> {
    let s = server.trim().trim_end_matches('/');
    let host = s.strip_prefix("https://").ok_or("the server's address must start with https://")?;
    if host.is_empty() || host.contains(['/', '?', '#', '@', ' ']) {
        return Err(format!("{server} isn't a server's address"));
    }
    Ok(s.to_string())
}

/// Percent-encode `s` for a query.
fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The XRPC error name and message in an answer's body, if it has them.
fn xrpc_error(body: &str) -> (String, String) {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    (s("error"), s("message"))
}

/// Whether an XRPC error means the token is no good (rather than the request).
fn bad_token(status: u16, name: &str) -> bool {
    matches!(name, "ExpiredToken" | "InvalidToken") || (status == 401 && name != "AuthenticationRequired")
}

/// Call `nsid` on `base` with `query`, sending `body`. The answer's JSON,
/// or the status and the XRPC error name and message.
fn xrpc(
    http: &dyn Http,
    base: &str,
    nsid: &str,
    bearer: Option<&str>,
    query: &[(&str, &str)],
    body: Body,
) -> Result<Value, (u16, String, String)> {
    let mut url = format!("{base}/xrpc/{nsid}");
    for (i, (k, v)) in query.iter().enumerate() {
        url.push(if i == 0 { '?' } else { '&' });
        url.push_str(&format!("{k}={}", enc(v)));
    }
    let req = Request { url, bearer: bearer.map(str::to_string), body };
    let resp = http.send(&req).map_err(|e| (0, String::new(), e))?;
    if (200..300).contains(&resp.status) {
        if resp.body.trim().is_empty() {
            return Ok(Value::Null);
        }
        return serde_json::from_str(&resp.body)
            .map_err(|_| (resp.status, String::new(), "an answer that isn't JSON".into()));
    }
    let (name, message) = xrpc_error(&resp.body);
    Err((resp.status, name, message))
}

/// An XRPC failure in sociald's words.
fn failed((status, name, message): (u16, String, String), doing: &str) -> Error {
    let why = if message.is_empty() { name.clone() } else { message };
    match status {
        0 => Error::Unavailable(format!("couldn't reach Bluesky {doing}: {why}")),
        429 => Error::Unavailable(format!("Bluesky says to slow down {doing}")),
        500..=599 => Error::Unavailable(format!("Bluesky is having trouble {doing} ({status})")),
        _ if bad_token(status, &name) => Error::SignedOut,
        _ if why.is_empty() => Error::Refused(format!("Bluesky said no {doing} ({status})")),
        _ => Error::Refused(why),
    }
}

/// The PDS a DID document names, if it's an `https:` one.
fn pds_of(did_doc: &Value) -> Option<String> {
    did_doc.get("service")?.as_array()?.iter().find_map(|s| {
        let id = s.get("id")?.as_str()?;
        let endpoint = s.get("serviceEndpoint")?.as_str()?;
        (id.ends_with("#atproto_pds") && endpoint.starts_with("https://"))
            .then(|| endpoint.trim_end_matches('/').to_string())
    })
}

/// A session from an answer to `createSession` or `refreshSession`, which
/// went to `server`.
fn session_of(v: &Value, server: &str) -> Result<Session, Error> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let odd = || Error::Unavailable("Bluesky's sign-in answer was missing parts".into());
    Ok(Session {
        did: s("did").filter(|d| d.starts_with("did:")).ok_or_else(odd)?,
        handle: s("handle").ok_or_else(odd)?,
        pds: v.get("didDoc").and_then(pds_of).unwrap_or_else(|| server.to_string()),
        access: s("accessJwt").ok_or_else(odd)?,
        refresh: s("refreshJwt").ok_or_else(odd)?,
        signed_out: false,
    })
}

/// Sign in to `server` as `identifier` (a handle or email) with an app password.
pub fn sign_in(http: &dyn Http, server: &str, identifier: &str, password: &str) -> Result<Session, Error> {
    let body = json!({"identifier": identifier, "password": password});
    let v =
        xrpc(http, server, "com.atproto.server.createSession", None, &[], Body::Json(body)).map_err(|e| {
            match failed(e, "signing in") {
                // A wrong password is a 401 too: say so, not "signed out".
                Error::SignedOut => Error::Refused("Bluesky didn't take that handle and app password".into()),
                other => other,
            }
        })?;
    session_of(&v, server)
}

/// Swap `session`'s refresh token for new tokens; [`Error::SignedOut`] when
/// Bluesky won't.
pub fn refresh(http: &dyn Http, session: &Session) -> Result<Session, Error> {
    let v = xrpc(
        http,
        &session.pds,
        "com.atproto.server.refreshSession",
        Some(&session.refresh),
        &[],
        Body::Empty,
    );
    let v = match v {
        Ok(v) => v,
        Err(e) => {
            return Err(match failed(e, "signing in again") {
                Error::Refused(_) => Error::SignedOut,
                other => other,
            });
        }
    };
    let mut fresh = session_of(&v, &session.pds)?;
    // refreshSession may leave out the DID document: keep the PDS we had.
    if v.get("didDoc").is_none() {
        fresh.pds = session.pds.clone();
    }
    Ok(fresh)
}

/// End `session` at Bluesky, so its tokens are no good to anyone. Best effort.
pub fn sign_out(http: &dyn Http, session: &Session) {
    let req = Request {
        url: format!("{}/xrpc/com.atproto.server.deleteSession", session.pds),
        bearer: Some(session.refresh.clone()),
        body: Body::Empty,
    };
    if let Err(e) = http.send(&req) {
        log::info!("sociald: ending {}'s Bluesky session: {e}", session.handle);
    }
}

/// The DID of `handle`, asked of `pds`; `None` if there's no such handle.
pub fn resolve_handle(http: &dyn Http, pds: &str, handle: &str) -> Option<String> {
    let v =
        xrpc(http, pds, "com.atproto.identity.resolveHandle", None, &[("handle", handle)], Body::Get).ok()?;
    v.get("did").and_then(Value::as_str).filter(|d| d.starts_with("did:")).map(str::to_string)
}

/// A post's record: `text`, its facets, and when.
pub fn post_record(text: &str, facets: Vec<Value>, created_at: &str) -> Value {
    let mut record = json!({"$type": "app.bsky.feed.post", "text": text, "createdAt": created_at});
    if !facets.is_empty() {
        record["facets"] = Value::Array(facets);
    }
    record
}

/// The web page of the post at `uri` (`at://DID/app.bsky.feed.post/RKEY`) by `handle`.
pub fn post_url(handle: &str, uri: &str) -> String {
    let rkey = uri.rsplit('/').next().unwrap_or_default();
    format!("https://bsky.app/profile/{handle}/post/{rkey}")
}

/// The time now as Bluesky likes it: UTC, to the millisecond.
pub fn now() -> String {
    let ms = jiff::Timestamp::now().as_millisecond();
    jiff::Timestamp::from_millisecond(ms)
        .map(|t| t.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
        .unwrap_or_default()
}

/// What posting did: the post's `at://` URI, and the session if it was
/// refreshed on the way (to keep), or marked signed out.
pub struct Outcome {
    pub result: Result<String, Error>,
    pub session: Option<Session>,
}

/// Post `text` as `session`: find its links, mentions and tags, look the
/// mentions up, and create the record. An expired access token is refreshed
/// once; if that's refused too, the session comes back marked signed out.
pub fn post(http: &dyn Http, session: &Session, text: &str, created_at: &str) -> Outcome {
    let spans = facets::find(text);
    let facets = facets::facets(&spans, |h| resolve_handle(http, &session.pds, h));
    let record = post_record(text, facets, created_at);
    let body = json!({"repo": session.did, "collection": "app.bsky.feed.post", "record": record});
    let create = |s: &Session| {
        xrpc(http, &s.pds, "com.atproto.repo.createRecord", Some(&s.access), &[], Body::Json(body.clone()))
            .map_err(|e| failed(e, "posting"))
            .and_then(|v| {
                v.get("uri")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .ok_or(Error::Unavailable("Bluesky didn't say where the post went".into()))
            })
    };
    match create(session) {
        Err(Error::SignedOut) => match refresh(http, session) {
            Ok(fresh) => Outcome { result: create(&fresh), session: Some(fresh) },
            Err(Error::SignedOut) => Outcome {
                result: Err(Error::SignedOut),
                session: Some(Session { signed_out: true, ..session.clone() }),
            },
            Err(e) => Outcome { result: Err(e), session: None },
        },
        result => Outcome { result, session: None },
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::http::Response;
    use std::sync::Mutex;

    /// A pretend PDS: answers by the method's name from `answers` (in turn,
    /// the last one again once they run out), and remembers each request.
    pub struct Pretend {
        pub answers: Mutex<Vec<(&'static str, u16, String)>>,
        pub asked: Mutex<Vec<Request>>,
    }

    impl Pretend {
        pub fn new(answers: &[(&'static str, u16, Value)]) -> Pretend {
            Pretend {
                answers: Mutex::new(answers.iter().map(|(m, s, v)| (*m, *s, v.to_string())).collect()),
                asked: Mutex::new(Vec::new()),
            }
        }

        pub fn asked_for(&self, nsid: &str) -> Vec<Request> {
            self.asked.lock().unwrap().iter().filter(|r| r.url.contains(nsid)).cloned().collect()
        }
    }

    impl Http for Pretend {
        fn send(&self, req: &Request) -> Result<Response, String> {
            self.asked.lock().unwrap().push(req.clone());
            let mut answers = self.answers.lock().unwrap();
            let mine: Vec<usize> = (0..answers.len())
                .filter(|&i| req.url.contains(&format!("/xrpc/{}", answers[i].0)))
                .collect();
            let Some(&first) = mine.first() else { return Err(format!("nothing for {}", req.url)) };
            let (_, status, body) =
                if mine.len() > 1 { answers.remove(first) } else { answers[first].clone() };
            Ok(Response { status, body })
        }
    }

    pub fn json_of(r: &Request) -> &Value {
        match &r.body {
            Body::Json(v) => v,
            other => panic!("not JSON: {other:?}"),
        }
    }

    pub fn session_json(access: &str) -> Value {
        json!({
            "did": "did:plc:alice", "handle": "alice.bsky.social",
            "accessJwt": access, "refreshJwt": format!("r-{access}"),
            "didDoc": {"service": [{"id": "#atproto_pds", "type": "AtprotoPersonalDataServer",
                                    "serviceEndpoint": "https://pds.example/"}]}
        })
    }

    pub fn alice() -> Session {
        session_of(&session_json("a1"), "https://bsky.social").unwrap()
    }

    #[test]
    fn signing_in_keeps_the_pds_from_the_did_document() {
        let p = Pretend::new(&[("com.atproto.server.createSession", 200, session_json("a1"))]);
        let s = sign_in(&p, "https://bsky.social", "alice.bsky.social", "pw").unwrap();
        assert_eq!(
            (s.did.as_str(), s.pds.as_str(), s.access.as_str()),
            ("did:plc:alice", "https://pds.example", "a1")
        );
        let asked = &p.asked.lock().unwrap()[0];
        assert_eq!(asked.url, "https://bsky.social/xrpc/com.atproto.server.createSession");
        assert_eq!(json_of(asked)["password"], "pw");
        assert!(!format!("{s:?}").contains("a1"), "no tokens in logs");
    }

    #[test]
    fn a_wrong_password_is_refused_not_signed_out() {
        let no = json!({"error": "AuthenticationRequired", "message": "Invalid identifier or password"});
        let p = Pretend::new(&[("com.atproto.server.createSession", 401, no)]);
        assert!(matches!(sign_in(&p, "https://bsky.social", "a", "b"), Err(Error::Refused(_))));
        let p = Pretend::new(&[("com.atproto.server.createSession", 503, json!({}))]);
        assert!(matches!(sign_in(&p, "https://bsky.social", "a", "b"), Err(Error::Unavailable(_))));
    }

    #[test]
    fn a_post_has_facets_with_mentions_looked_up() {
        let p = Pretend::new(&[
            ("com.atproto.identity.resolveHandle", 200, json!({"did": "did:plc:bob"})),
            (
                "com.atproto.repo.createRecord",
                200,
                json!({"uri": "at://did:plc:alice/app.bsky.feed.post/3k1", "cid": "c"}),
            ),
        ]);
        let out = post(&p, &alice(), "hi @bob.example https://x.example #t", "2026-12-11T15:00:00.000Z");
        assert_eq!(out.result, Ok("at://did:plc:alice/app.bsky.feed.post/3k1".into()));
        assert!(out.session.is_none());
        let create = &p.asked_for("createRecord")[0];
        assert_eq!(create.url, "https://pds.example/xrpc/com.atproto.repo.createRecord");
        assert_eq!(create.bearer.as_deref(), Some("a1"));
        let body = json_of(create);
        assert_eq!(body["repo"], "did:plc:alice");
        assert_eq!(body["record"]["createdAt"], "2026-12-11T15:00:00.000Z");
        let facets = body["record"]["facets"].as_array().unwrap();
        assert_eq!(facets.len(), 3);
        assert_eq!(facets[0]["features"][0]["did"], "did:plc:bob");
        assert!(p.asked_for("resolveHandle")[0].url.ends_with("?handle=bob.example"));
    }

    #[test]
    fn an_expired_token_is_refreshed_once_and_kept() {
        let expired = json!({"error": "ExpiredToken", "message": "Token has expired"});
        let p = Pretend::new(&[
            ("com.atproto.repo.createRecord", 400, expired),
            (
                "com.atproto.repo.createRecord",
                200,
                json!({"uri": "at://did:plc:alice/app.bsky.feed.post/3k2"}),
            ),
            ("com.atproto.server.refreshSession", 200, session_json("a2")),
        ]);
        let out = post(&p, &alice(), "plain", "t");
        assert_eq!(out.result, Ok("at://did:plc:alice/app.bsky.feed.post/3k2".into()));
        let fresh = out.session.unwrap();
        assert_eq!(fresh.access, "a2");
        assert_eq!(p.asked_for("refreshSession")[0].bearer.as_deref(), Some("r-a1"));
        assert_eq!(p.asked_for("createRecord")[1].bearer.as_deref(), Some("a2"));
        assert!(json_of(&p.asked_for("createRecord")[0])["record"].get("facets").is_none());
        assert_eq!(p.asked_for("refreshSession")[0].body, Body::Empty);
    }

    #[test]
    fn a_refused_refresh_signs_the_account_out() {
        let expired = json!({"error": "ExpiredToken"});
        let p = Pretend::new(&[
            ("com.atproto.repo.createRecord", 400, expired.clone()),
            ("com.atproto.server.refreshSession", 400, expired),
        ]);
        let out = post(&p, &alice(), "plain", "t");
        assert_eq!(out.result, Err(Error::SignedOut));
        assert!(out.session.unwrap().signed_out);
        // A refusal of the post itself is not a sign-out.
        let p = Pretend::new(&[(
            "com.atproto.repo.createRecord",
            400,
            json!({"error": "InvalidRequest", "message": "Record/text must not be longer than 300 graphemes"}),
        )]);
        let out = post(&p, &alice(), "plain", "t");
        assert_eq!(
            out.result,
            Err(Error::Refused("Record/text must not be longer than 300 graphemes".into()))
        );
    }

    #[test]
    fn addresses_and_names() {
        assert_eq!(server_url(" https://bsky.social/ "), Ok("https://bsky.social".into()));
        assert!(server_url("http://bsky.social").is_err());
        assert!(server_url("https://").is_err());
        assert!(server_url("https://a.example/x").is_err());
        assert_eq!(
            post_url("alice.bsky.social", "at://did:plc:alice/app.bsky.feed.post/3kxyz"),
            "https://bsky.app/profile/alice.bsky.social/post/3kxyz"
        );
        assert_eq!(enc("a b/é"), "a%20b%2F%C3%A9");
        let t = now();
        assert!(t.len() == 24 && t.ends_with('Z') && t.as_bytes()[19] == b'.', "{t}");
    }
}
