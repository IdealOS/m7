//! Bluesky over XRPC: signing in with an app password, keeping the session
//! fresh, and posting.
//!
//! A session is two tokens from `com.atproto.server.createSession`: a short
//! access token (minutes) for each request, and a long refresh token (weeks)
//! that `refreshSession` swaps for a new pair. Both are kept in secretsd as a
//! [`Session`]; the app password is not. Requests go to the account's own PDS,
//! named in the DID document the session comes with, which may not be the
//! server the user signed in through (bsky.social hands accounts out to many).

use std::sync::Arc;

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
    /// The account signs in with a code Bluesky emails, and none (or a
    /// wrong one) was given.
    CodeNeeded,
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

/// Sign in to `server` as `identifier` (a handle, email or DID) with
/// `password`, and the emailed `code` if Bluesky asked for one.
pub fn sign_in(
    http: &dyn Http,
    server: &str,
    identifier: &str,
    password: &str,
    code: Option<&str>,
) -> Result<Session, Error> {
    let mut body = json!({"identifier": identifier, "password": password});
    if let Some(c) = code {
        body["authFactorToken"] = json!(c);
    }
    let v =
        xrpc(http, server, "com.atproto.server.createSession", None, &[], Body::Json(body)).map_err(|e| {
            if e.1 == "AuthFactorTokenRequired" {
                return Error::CodeNeeded;
            }
            match failed(e, "signing in") {
                // A wrong password is a 401 too: say so, not "signed out".
                Error::SignedOut => Error::Refused("Bluesky didn't take that handle and password".into()),
                other => other,
            }
        })?;
    session_of(&v, server)
}

/// Whether `password` has an app password's shape: four groups of four
/// letters or digits, such as `abcd-efgh-ijkl-mnop`.
pub fn is_app_password(password: &str) -> bool {
    let groups: Vec<&str> = password.split('-').collect();
    groups.len() == 4 && groups.iter().all(|g| g.len() == 4 && g.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// The name Moxon's app passwords get, with when it was made (`stamp`, an
/// RFC 3339 time) so each is new and you can tell them apart in Bluesky's list.
pub fn app_password_name(stamp: &str) -> String {
    format!("Moxon {}", stamp.get(..16).unwrap_or(stamp).replace('T', " "))
}

/// Connect an account: sign in with `password`, and if that's the account's
/// own password rather than an app password, have Bluesky make an app
/// password for Moxon, sign in with that instead, and end the first session.
/// The session to keep, which never has more than an app password's rights.
pub fn connect(
    http: &dyn Http,
    server: &str,
    identifier: &str,
    password: &str,
    code: Option<&str>,
    stamp: &str,
) -> Result<Session, Error> {
    let first = sign_in(http, server, identifier, password, code)?;
    if is_app_password(password) {
        return Ok(first);
    }
    let body = json!({"name": app_password_name(stamp), "privileged": false});
    let made = xrpc(
        http,
        &first.pds,
        "com.atproto.server.createAppPassword",
        Some(&first.access),
        &[],
        Body::Json(body),
    )
    .map_err(|e| failed(e, "making an app password"))
    .and_then(|v| {
        v.get("password")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or(Error::Unavailable("Bluesky didn't give an app password".into()))
    });
    let ours = made.and_then(|app| sign_in(http, server, &first.did, &app, None));
    // The full-rights session isn't kept either way.
    sign_out(http, &first);
    ours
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

/// A picture to post, read and checked.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub mime: &'static str,
    pub bytes: Arc<[u8]>,
    pub alt: String,
    pub width: u32,
    pub height: u32,
}

/// The MIME type of the pictures posted, told by their first bytes.
pub fn picture_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else {
        None
    }
}

/// Put `p` on the account's server: what a record refers to it by. One no
/// record refers to is deleted there after a while.
fn upload(http: &dyn Http, s: &Session, p: &Picture) -> Result<Value, Error> {
    let body = Body::File(p.mime, p.bytes.clone());
    let v = xrpc(http, &s.pds, "com.atproto.repo.uploadBlob", Some(&s.access), &[], body)
        .map_err(|e| failed(e, "sending a picture"))?;
    v.get("blob")
        .filter(|b| b.is_object())
        .cloned()
        .ok_or(Error::Unavailable("Bluesky didn't say where a picture went".into()))
}

/// The embed showing `pictures`, each with what [`upload`] gave for it.
fn images_embed(pictures: &[Picture], blobs: Vec<Value>) -> Value {
    let images: Vec<Value> = pictures
        .iter()
        .zip(blobs)
        .map(|(p, blob)| {
            json!({"image": blob, "alt": p.alt, "aspectRatio": {"width": p.width, "height": p.height}})
        })
        .collect();
    json!({"$type": "app.bsky.embed.images", "images": images})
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

/// What a request as an account did: its answer, and the session if it was
/// refreshed on the way (to keep), or marked signed out.
pub struct Outcome<T> {
    pub result: Result<T, Error>,
    pub session: Option<Session>,
}

/// Do `call` as `session`. An expired access token is refreshed once and
/// `call` tried again; if the refresh is refused too, the session comes back
/// marked signed out.
pub fn authed<T>(
    http: &dyn Http,
    session: &Session,
    call: impl Fn(&Session) -> Result<T, Error>,
) -> Outcome<T> {
    match call(session) {
        Err(Error::SignedOut) => match refresh(http, session) {
            Ok(fresh) => Outcome { result: call(&fresh), session: Some(fresh) },
            Err(Error::SignedOut) => Outcome {
                result: Err(Error::SignedOut),
                session: Some(Session { signed_out: true, ..session.clone() }),
            },
            Err(e) => Outcome { result: Err(e), session: None },
        },
        result => Outcome { result, session: None },
    }
}

/// The collection posts are in.
const POSTS: &str = "app.bsky.feed.post";

/// A key for a post made at `micros` (since the Unix epoch), as Bluesky makes
/// them: a TID, the time and a clock's number (`clock`, 10 bits) in 13 letters
/// that sort by time. Choosing it before posting means a post whose answer was
/// lost can be looked for ([`posted`]) instead of posted twice.
pub fn new_rkey(micros: u64, clock: u16) -> String {
    const LETTERS: &[u8; 32] = b"234567abcdefghijklmnopqrstuvwxyz";
    let n = (micros & ((1 << 53) - 1)) << 10 | u64::from(clock & 0x3ff);
    (0..13).rev().map(|i| LETTERS[(n >> (i * 5) & 31) as usize] as char).collect()
}

/// The `at://` URI of the account's post with key `rkey`, if there is one.
pub fn posted(http: &dyn Http, session: &Session, rkey: &str) -> Outcome<Option<String>> {
    authed(http, session, |s| {
        let query = [("repo", s.did.as_str()), ("collection", POSTS), ("rkey", rkey)];
        match xrpc(http, &s.pds, "com.atproto.repo.getRecord", Some(&s.access), &query, Body::Get) {
            Ok(_) => Ok(Some(format!("at://{}/{POSTS}/{rkey}", s.did))),
            Err((_, name, _)) if name == "RecordNotFound" => Ok(None),
            Err(e) => Err(failed(e, "looking for a post")),
        }
    })
}

/// Post `text` and `pictures` as `session`: find its links, mentions and
/// tags, look the mentions up, upload the pictures, and create the record.
/// The post's `at://` URI. Its key is `rkey` ([`new_rkey`]), or Bluesky's to choose.
pub fn post(
    http: &dyn Http,
    session: &Session,
    text: &str,
    pictures: &[Picture],
    created_at: &str,
    rkey: Option<&str>,
) -> Outcome<String> {
    let spans = facets::find(text);
    let facets = facets::facets(&spans, |h| resolve_handle(http, &session.pds, h));
    let record = post_record(text, facets, created_at);
    authed(http, session, |s| {
        let mut record = record.clone();
        if !pictures.is_empty() {
            let blobs = pictures.iter().map(|p| upload(http, s, p)).collect::<Result<Vec<_>, _>>()?;
            record["embed"] = images_embed(pictures, blobs);
        }
        let mut body = json!({"repo": s.did, "collection": POSTS, "record": record});
        if let Some(rkey) = rkey {
            body["rkey"] = json!(rkey);
        }
        xrpc(http, &s.pds, "com.atproto.repo.createRecord", Some(&s.access), &[], Body::Json(body))
            .map_err(|e| failed(e, "posting"))
            .and_then(|v| {
                v.get("uri")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .ok_or(Error::Unavailable("Bluesky didn't say where the post went".into()))
            })
    })
}

/// A page of the account's Following timeline, newest first, from `cursor`
/// (the start if `None`): Bluesky's answer, as it is (see [`crate::timeline`]).
pub fn timeline(http: &dyn Http, session: &Session, cursor: Option<&str>, limit: u32) -> Outcome<Value> {
    let limit = limit.to_string();
    let mut query = vec![("limit", limit.as_str())];
    if let Some(c) = cursor {
        query.push(("cursor", c));
    }
    authed(http, session, |s| {
        xrpc(http, &s.pds, "app.bsky.feed.getTimeline", Some(&s.access), &query, Body::Get)
            .map_err(|e| failed(e, "reading the timeline"))
    })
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
    fn a_posts_key_is_a_tid() {
        // The TID spec's own example of the lowest, and its time in order.
        assert_eq!(new_rkey(0, 0), "2222222222222");
        let (a, b) = (new_rkey(1_798_848_000_000_000, 5), new_rkey(1_798_848_000_000_001, 0));
        assert!(a < b && a.len() == 13, "{a} {b}");
        assert!("234567abcdefghij".contains(&a[..1]), "its top bit is 0");
    }

    #[test]
    fn a_post_is_looked_for_by_its_key() {
        let none = json!({"error": "RecordNotFound", "message": "Could not locate record"});
        let p = Pretend::new(&[("com.atproto.repo.getRecord", 400, none)]);
        assert_eq!(posted(&p, &alice(), "3kq").result, Ok(None));
        let p = Pretend::new(&[("com.atproto.repo.getRecord", 200, json!({"uri": "x", "value": {}}))]);
        let uri = "at://did:plc:alice/app.bsky.feed.post/3kq".to_string();
        assert_eq!(posted(&p, &alice(), "3kq").result, Ok(Some(uri)));
        let p = Pretend::new(&[("com.atproto.repo.getRecord", 502, Value::Null)]);
        assert!(matches!(posted(&p, &alice(), "3kq").result, Err(Error::Unavailable(_))));
    }

    #[test]
    fn signing_in_keeps_the_pds_from_the_did_document() {
        let p = Pretend::new(&[("com.atproto.server.createSession", 200, session_json("a1"))]);
        let s = sign_in(&p, "https://bsky.social", "alice.bsky.social", "pw", None).unwrap();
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
        assert!(matches!(sign_in(&p, "https://bsky.social", "a", "b", None), Err(Error::Refused(_))));
        let p = Pretend::new(&[("com.atproto.server.createSession", 503, json!({}))]);
        assert!(matches!(sign_in(&p, "https://bsky.social", "a", "b", None), Err(Error::Unavailable(_))));
    }

    #[test]
    fn the_accounts_own_password_is_swapped_for_an_app_password() {
        let p = Pretend::new(&[
            ("com.atproto.server.createSession", 200, session_json("full")),
            ("com.atproto.server.createSession", 200, session_json("app")),
            (
                "com.atproto.server.createAppPassword",
                200,
                json!({"name": "Moxon", "password": "wxyz-wxyz-wxyz-wxyz"}),
            ),
            ("com.atproto.server.deleteSession", 200, json!({})),
        ]);
        let s = connect(
            &p,
            "https://bsky.social",
            "alice.bsky.social",
            "hunter2",
            Some("ABC12"),
            "2026-12-11T17:50:03Z",
        )
        .unwrap();
        assert_eq!(s.access, "app", "the app password's session is kept");
        let asked = p.asked.lock().unwrap();
        let urls: Vec<&str> = asked.iter().map(|r| r.url.rsplit('/').next().unwrap()).collect();
        assert_eq!(
            urls,
            [
                "com.atproto.server.createSession",
                "com.atproto.server.createAppPassword",
                "com.atproto.server.createSession",
                "com.atproto.server.deleteSession"
            ]
        );
        assert_eq!(json_of(&asked[0])["authFactorToken"], "ABC12");
        assert_eq!(*json_of(&asked[1]), json!({"name": "Moxon 2026-12-11 17:50", "privileged": false}));
        assert_eq!(asked[1].bearer.as_deref(), Some("full"));
        assert_eq!(json_of(&asked[2])["password"], "wxyz-wxyz-wxyz-wxyz");
        assert_eq!(json_of(&asked[2])["identifier"], "did:plc:alice");
        assert_eq!(asked[3].bearer.as_deref(), Some("r-full"), "the full session is ended");
    }

    #[test]
    fn an_app_password_is_used_as_it_is() {
        let p = Pretend::new(&[("com.atproto.server.createSession", 200, session_json("app"))]);
        let s =
            connect(&p, "https://bsky.social", "alice", "abcd-efgh-ijkl-mnop", None, "2026-12-11T17:50:03Z")
                .unwrap();
        assert_eq!(s.access, "app");
        assert_eq!(p.asked.lock().unwrap().len(), 1);
        assert!(is_app_password("ab12-cd34-ef56-gh78"));
        assert!(!is_app_password("abcd-efgh-ijkl") && !is_app_password("abcd-efgh-ijkl-mn!p"));
    }

    #[test]
    fn the_full_session_is_ended_even_if_making_the_app_password_fails() {
        let p = Pretend::new(&[
            ("com.atproto.server.createSession", 200, session_json("full")),
            (
                "com.atproto.server.createAppPassword",
                400,
                json!({"error": "InvalidRequest", "message": "Too many app passwords"}),
            ),
            ("com.atproto.server.deleteSession", 200, json!({})),
        ]);
        let e =
            connect(&p, "https://bsky.social", "alice", "hunter2", None, "2026-12-11T17:50:03Z").unwrap_err();
        assert!(matches!(e, Error::Refused(ref why) if why == "Too many app passwords"));
        assert!(p.asked_for("deleteSession").len() == 1);
    }

    #[test]
    fn an_emailed_code_is_asked_for() {
        let need = json!({"error": "AuthFactorTokenRequired", "message": "A sign in code has been sent to your email address"});
        let p = Pretend::new(&[("com.atproto.server.createSession", 401, need)]);
        assert!(matches!(connect(&p, "https://bsky.social", "a", "pw", None, "x"), Err(Error::CodeNeeded)));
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
        let out =
            post(&p, &alice(), "hi @bob.example https://x.example #t", &[], "2026-12-11T15:00:00.000Z", None);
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
        let out = post(&p, &alice(), "plain", &[], "t", None);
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
        let out = post(&p, &alice(), "plain", &[], "t", None);
        assert_eq!(out.result, Err(Error::SignedOut));
        assert!(out.session.unwrap().signed_out);
        // A refusal of the post itself is not a sign-out.
        let p = Pretend::new(&[(
            "com.atproto.repo.createRecord",
            400,
            json!({"error": "InvalidRequest", "message": "Record/text must not be longer than 300 graphemes"}),
        )]);
        let out = post(&p, &alice(), "plain", &[], "t", None);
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
