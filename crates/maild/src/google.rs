//! Gmail itself, over HTTPS: the REST API at `gmail.googleapis.com` (and the
//! account's contacts at `people.googleapis.com`), with an access token got
//! from the account's refresh token (and got again when it expires or Google
//! says it's no good).
//!
//! TLS is rustls with Mozilla's root certificates built in (webpki-roots), so
//! nothing depends on the device's certificate store. The device's clock must be
//! right for certificates to check (session runs ntpd).

use std::io::Read;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use protocol::mail::ConnectParams;
use serde_json::{Value, json};

use crate::gcal::{self, Calendars, EventsPage, EventsQuery};
use crate::gmail::{self, Brief, Error, Gmail, HistoryPage, Label, ListPage, Profile, Result};
use crate::message::base64;
use crate::people::{self, People, PeoplePage};

pub const API: &str = "https://gmail.googleapis.com/gmail/v1/users/me";
pub const PEOPLE_API: &str = "https://people.googleapis.com/v1";
pub const CALENDAR_API: &str = "https://www.googleapis.com/calendar/v3";
pub use protocol::google_oauth::{SCOPE, TOKEN_URL};

/// The biggest message sent as JSON: Gmail refuses those over 5 MB, base64
/// and all, so bigger ones go to its upload endpoint.
const MAX_JSON_SEND: usize = 3 << 20;

/// Gmail's upload endpoint for API base `api`: `.../upload/gmail/v1/...`.
fn upload_api(api: &str) -> String {
    api.replacen("/gmail/", "/upload/gmail/", 1)
}

/// The most of one answer read: a message with its parts, or a page of history.
const MAX_BODY: u64 = 32 * 1024 * 1024;

struct Token {
    value: String,
    until: Instant,
}

/// One account, over HTTPS.
pub struct Google {
    agent: ureq::Agent,
    tokens: ConnectParams,
    api: String,
    people_api: String,
    calendar_api: String,
    token_url: String,
    token: Mutex<Option<Token>>,
    /// The first wait after Gmail says to slow down; each next one doubles.
    backoff: Duration,
}

/// How many times a request Gmail says to slow down for is tried again.
const BUSY_RETRIES: u32 = 5;

/// Whether an answer says to slow down: 429, or a 403 for a rate limit or a quota
/// (Gmail's per-user units per minute), rather than a real refusal.
fn busy(status: u16, body: &str) -> bool {
    status == 429
        || (status == 403
            && ["rateLimitExceeded", "userRateLimitExceeded", "RATE_LIMIT_EXCEEDED", "Quota exceeded"]
                .iter()
                .any(|w| body.contains(w)))
}

/// `text` for a URL's query: everything but letters, digits and `-._~` as `%XX`.
fn enc(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// What an answer's JSON says went wrong: Google's `error.message`, or for the
/// token endpoint `error_description` or `error`.
fn why(body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let said = v
        .pointer("/error/message")
        .or_else(|| v.get("error_description"))
        .or_else(|| v.get("error"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let said: String = said.chars().take(300).collect();
    if said.is_empty() { "no reason given".into() } else { said }
}

impl Google {
    pub fn new(tokens: ConnectParams) -> Google {
        Google::with_endpoints(tokens, API, TOKEN_URL).with_people_api(PEOPLE_API)
    }

    /// Talk to `calendar_api` for calendars instead of Google's (tests).
    pub fn with_calendar_api(mut self, calendar_api: &str) -> Google {
        self.calendar_api = calendar_api.into();
        self
    }

    /// Talk to `people_api` for contacts instead of Google's (tests).
    pub fn with_people_api(mut self, people_api: &str) -> Google {
        self.people_api = people_api.into();
        self
    }

    /// Talk to `api` and `token_url` instead of Google's (tests).
    pub fn with_endpoints(tokens: ConnectParams, api: &str, token_url: &str) -> Google {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(60)))
            .http_status_as_error(false)
            .user_agent("idealos-maild")
            .build()
            .into();
        Google {
            agent,
            tokens,
            api: api.into(),
            people_api: PEOPLE_API.into(),
            calendar_api: CALENDAR_API.into(),
            token_url: token_url.into(),
            token: Mutex::new(None),
            backoff: Duration::from_secs(1),
        }
    }

    fn read(resp: &mut ureq::http::Response<ureq::Body>) -> Result<String> {
        let mut text = String::new();
        resp.body_mut()
            .as_reader()
            .take(MAX_BODY)
            .read_to_string(&mut text)
            .map_err(|e| Error::Unreachable(format!("reading Google's answer: {e}")))?;
        Ok(text)
    }

    /// An access token: the one held while it's good, or a new one.
    fn access_token(&self, fresh: bool) -> Result<String> {
        let mut held = self.token.lock().unwrap();
        if !fresh && let Some(t) = held.as_ref().filter(|t| t.until > Instant::now()) {
            return Ok(t.value.clone());
        }
        let form = [
            ("client_id", self.tokens.client_id.as_str()),
            ("client_secret", self.tokens.client_secret.as_str()),
            ("refresh_token", self.tokens.refresh_token.as_str()),
            ("grant_type", "refresh_token"),
        ];
        let mut resp = self
            .agent
            .post(&self.token_url)
            .send_form(form)
            .map_err(|e| Error::Unreachable(e.to_string()))?;
        let status = resp.status().as_u16();
        let body = Google::read(&mut resp)?;
        if status != 200 {
            let e = format!("signing in again failed ({status}): {}", why(&body));
            return Err(if status >= 500 { Error::Unreachable(e) } else { Error::Rejected(e) });
        }
        let v: Value =
            serde_json::from_str(&body).map_err(|_| Error::Rejected("an odd token answer".into()))?;
        let value =
            v.get("access_token").and_then(Value::as_str).ok_or(Error::Rejected("no access token".into()))?;
        let secs = v.get("expires_in").and_then(Value::as_u64).unwrap_or(3600);
        // A minute early, so a request doesn't start with a token about to lapse.
        let until = Instant::now() + Duration::from_secs(secs.saturating_sub(60));
        *held = Some(Token { value: value.into(), until });
        Ok(value.into())
    }

    /// Call Gmail's `path` (GET, or POST with `body`); see [`Google::request`].
    fn call(&self, path: &str, body: Option<&Value>) -> std::result::Result<Value, (u16, Error)> {
        let method = if body.is_some() { "POST" } else { "GET" };
        self.request(method, &format!("{}{path}", self.api), body)
    }

    /// `method` `url` (with `body` as JSON): the answer's JSON, or null for none.
    /// A 401 gets a new access token and one more try. When Google says to slow
    /// down, it waits (1, 2, 4, 8, 16 s) and tries again; after that Google counts
    /// as unreachable, which is tried again later, not taken as a refusal.
    fn request(
        &self,
        method: &str,
        url: &str,
        body: Option<&Value>,
    ) -> std::result::Result<Value, (u16, Error)> {
        let json = body.map(|v| v.to_string().into_bytes());
        self.request_raw(method, url, json.as_deref().map(|b| ("application/json", b)))
    }

    /// As [`Google::request`], with a body of any type: `(content type, bytes)`.
    fn request_raw(
        &self,
        method: &str,
        url: &str,
        body: Option<(&str, &[u8])>,
    ) -> std::result::Result<Value, (u16, Error)> {
        let (mut refreshed, mut waits) = (false, 0);
        let (kind, bytes) = body.unwrap_or(("application/json", b""));
        loop {
            let token = self.access_token(refreshed).map_err(|e| (0, e))?;
            let auth = format!("Bearer {token}");
            let sent = match method {
                "GET" => self.agent.get(url).header("Authorization", &auth).call(),
                "DELETE" => self.agent.delete(url).header("Authorization", &auth).call(),
                "PATCH" => self
                    .agent
                    .patch(url)
                    .header("Authorization", &auth)
                    .header("Content-Type", kind)
                    .send(bytes),
                _ => self
                    .agent
                    .post(url)
                    .header("Authorization", &auth)
                    .header("Content-Type", kind)
                    .send(bytes),
            };
            let mut resp = sent.map_err(|e| (0, Error::Unreachable(e.to_string())))?;
            let status = resp.status().as_u16();
            let text = Google::read(&mut resp).map_err(|e| (0, e))?;
            if busy(status, &text) {
                if waits < BUSY_RETRIES {
                    std::thread::sleep(self.backoff * 2u32.pow(waits));
                    waits += 1;
                    continue;
                }
                return Err((
                    status,
                    Error::Unreachable(format!("Google says to slow down: {}", why(&text))),
                ));
            }
            match status {
                200..=299 if text.trim().is_empty() => return Ok(Value::Null),
                200..=299 => {
                    return serde_json::from_str(&text)
                        .map_err(|_| (status, Error::Rejected("an odd answer".into())));
                }
                401 if !refreshed => refreshed = true,
                404 => return Err((404, Error::NotFound)),
                500..=599 => {
                    return Err((status, Error::Unreachable(format!("Google is busy ({status})"))));
                }
                _ => return Err((status, Error::Rejected(format!("{status}: {}", why(&text))))),
            }
        }
    }

    fn get(&self, path: &str) -> Result<Value> {
        self.call(path, None).map_err(|(_, e)| e)
    }

    fn post(&self, path: &str, body: Value) -> Result<Value> {
        self.call(path, Some(&body)).map_err(|(_, e)| e)
    }
}

/// What a refusal from the People API means: an expired sync token or an old
/// etag get their own errors.
fn people_error((status, e): (u16, Error)) -> Error {
    match e {
        Error::Rejected(why) if matches!(status, 400 | 410) && why.contains("ync token") => {
            Error::HistoryExpired
        }
        Error::Rejected(why) if status == 400 && why.contains("etag") => Error::Conflict,
        e => e,
    }
}

impl People for Google {
    fn connections(&self, page: Option<&str>, sync: Option<&str>) -> Result<PeoplePage> {
        let mut url = format!(
            "{}/people/me/connections?personFields={}&pageSize=1000&requestSyncToken=true",
            self.people_api,
            enc(people::PERSON_FIELDS)
        );
        if let Some(p) = page {
            url.push_str(&format!("&pageToken={}", enc(p)));
        }
        if let Some(s) = sync {
            url.push_str(&format!("&syncToken={}", enc(s)));
        }
        people::page_from(&self.request("GET", &url, None).map_err(people_error)?)
    }

    fn person(&self, resource: &str) -> Result<Value> {
        let url = format!("{}/{resource}?personFields={}", self.people_api, enc(people::PERSON_FIELDS));
        self.request("GET", &url, None).map_err(people_error)
    }

    fn create(&self, person: &Value) -> Result<Value> {
        let url =
            format!("{}/people:createContact?personFields={}", self.people_api, enc(people::PERSON_FIELDS));
        self.request("POST", &url, Some(person)).map_err(people_error)
    }

    fn update(&self, resource: &str, person: &Value) -> Result<Value> {
        let url = format!(
            "{}/{resource}:updateContact?updatePersonFields={}&personFields={}",
            self.people_api,
            enc(people::UPDATE_FIELDS),
            enc(people::PERSON_FIELDS)
        );
        self.request("PATCH", &url, Some(person)).map_err(people_error)
    }

    fn delete(&self, resource: &str) -> Result<()> {
        let url = format!("{}/{resource}:deleteContact", self.people_api);
        self.request("DELETE", &url, None).map(|_| ()).map_err(people_error)
    }
}

/// What a refusal from the Calendar API means: 410 is an expired sync token.
fn calendar_error((status, e): (u16, Error)) -> Error {
    match e {
        Error::Rejected(_) if status == 410 => Error::HistoryExpired,
        e => e,
    }
}

impl Calendars for Google {
    fn calendar_list(&self) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        let mut page: Option<String> = None;
        loop {
            let mut url = format!("{}/users/me/calendarList?maxResults=250", self.calendar_api);
            if let Some(p) = &page {
                url.push_str(&format!("&pageToken={}", enc(p)));
            }
            let v = self.request("GET", &url, None).map_err(calendar_error)?;
            out.extend(v.get("items").and_then(Value::as_array).cloned().unwrap_or_default());
            match v.get("nextPageToken").and_then(Value::as_str) {
                Some(p) if out.len() < 10_000 => page = Some(p.to_owned()),
                _ => return Ok(out),
            }
        }
    }

    fn events(&self, id: &str, q: &EventsQuery) -> Result<EventsPage> {
        // A sync token carries the first read's window: Google refuses the two
        // together, and lists deleted events with it.
        let mut url =
            format!("{}/calendars/{}/events?singleEvents=true&maxResults=2500", self.calendar_api, enc(id));
        match &q.sync {
            Some(s) => url.push_str(&format!("&syncToken={}", enc(s))),
            None => url.push_str(&format!(
                "&timeMin={}&timeMax={}",
                enc(&gcal::utc_text(q.from)),
                enc(&gcal::utc_text(q.to))
            )),
        }
        if let Some(p) = &q.page {
            url.push_str(&format!("&pageToken={}", enc(p)));
        }
        gcal::page_from(&self.request("GET", &url, None).map_err(calendar_error)?)
    }

    fn insert_event(&self, cal: &str, body: &Value) -> Result<Value> {
        let url = format!("{}/calendars/{}/events", self.calendar_api, enc(cal));
        self.request("POST", &url, Some(body)).map_err(calendar_error)
    }

    fn patch_event(&self, cal: &str, id: &str, body: &Value) -> Result<Value> {
        let url = format!("{}/calendars/{}/events/{}", self.calendar_api, enc(cal), enc(id));
        match self.request("PATCH", &url, Some(body)) {
            Err((410, _)) => Err(Error::NotFound),
            other => other.map_err(calendar_error),
        }
    }

    fn delete_event(&self, cal: &str, id: &str) -> Result<()> {
        let url = format!("{}/calendars/{}/events/{}", self.calendar_api, enc(cal), enc(id));
        // 410 Gone: deleted already.
        match self.request("DELETE", &url, None) {
            Err((410, _)) => Err(Error::NotFound),
            other => other.map(|_| ()).map_err(calendar_error),
        }
    }

    fn respond(&self, cal: &str, id: &str, email: &str, response: &str) -> Result<Value> {
        // sendUpdates=all: Google emails the organizer the answer.
        let url = format!("{}/calendars/{}/events/{}?sendUpdates=all", self.calendar_api, enc(cal), enc(id));
        match self.request("PATCH", &url, Some(&gcal::response_body(email, response))) {
            Err((410, _)) => Err(Error::NotFound),
            other => other.map_err(calendar_error),
        }
    }

    fn events_by_uid(&self, cal: &str, uid: &str) -> Result<Vec<Value>> {
        let url = format!(
            "{}/calendars/{}/events?iCalUID={}&showHiddenInvitations=true&maxResults=250",
            self.calendar_api,
            enc(cal),
            enc(uid)
        );
        let found = gcal::page_from(&self.request("GET", &url, None).map_err(calendar_error)?)?.events;
        // Google leaves an unknown sender's invitation out of that list too, but
        // gives it by its id, which for its own events is the UID's first part.
        let Some(id) = uid.strip_suffix("@google.com").filter(|_| found.is_empty()) else { return Ok(found) };
        let url = format!("{}/calendars/{}/events/{}", self.calendar_api, enc(cal), enc(id));
        match self.request("GET", &url, None) {
            Ok(event) => Ok(vec![event]),
            Err((404 | 410, _)) => Ok(found),
            Err(e) => Err(calendar_error(e)),
        }
    }
}

impl Gmail for Google {
    fn profile(&self) -> Result<Profile> {
        gmail::profile_from(&self.get("/profile")?)
    }

    fn labels(&self) -> Result<Vec<Label>> {
        gmail::labels_from(&self.get("/labels")?)
    }

    fn list(&self, page: Option<&str>, max: u32, query: Option<&str>) -> Result<ListPage> {
        let mut path = format!("/messages?maxResults={}", max.clamp(1, 500));
        if let Some(p) = page {
            path.push_str(&format!("&pageToken={}", enc(p)));
        }
        if let Some(q) = query {
            path.push_str(&format!("&q={}", enc(q)));
        }
        gmail::list_from(&self.get(&path)?)
    }

    fn message(&self, id: &str, full: bool) -> Result<Value> {
        self.get(&format!("/messages/{}?format={}", enc(id), if full { "full" } else { "minimal" }))
    }

    fn attachment(&self, message: &str, part: &str) -> Result<Vec<u8>> {
        gmail::attachment_from(&self.get(&format!("/messages/{}/attachments/{}", enc(message), enc(part)))?)
    }

    fn history(&self, start: &str, page: Option<&str>) -> Result<HistoryPage> {
        let mut path = format!(
            "/history?startHistoryId={}&historyTypes=messageAdded&historyTypes=messageDeleted\
             &historyTypes=labelAdded&historyTypes=labelRemoved&maxResults=500",
            enc(start)
        );
        if let Some(p) = page {
            path.push_str(&format!("&pageToken={}", enc(p)));
        }
        match self.call(&path, None) {
            Ok(v) => gmail::history_from(&v),
            // Gmail's answer to a history id it no longer has.
            Err((404, _)) => Err(Error::HistoryExpired),
            Err((_, e)) => Err(e),
        }
    }

    fn modify(&self, ids: &[String], add: &[String], remove: &[String]) -> Result<()> {
        self.post("/messages/batchModify", json!({"ids": ids, "addLabelIds": add, "removeLabelIds": remove}))
            .map(|_| ())
    }

    fn trash(&self, id: &str) -> Result<Brief> {
        let m = self.post(&format!("/messages/{}/trash", enc(id)), json!({}))?;
        gmail::brief_from(&m).ok_or(Error::Rejected("an odd answer to trash".into()))
    }

    fn untrash(&self, id: &str) -> Result<Brief> {
        let m = self.post(&format!("/messages/{}/untrash", enc(id)), json!({}))?;
        gmail::brief_from(&m).ok_or(Error::Rejected("an odd answer to untrash".into()))
    }

    fn send(&self, raw: &[u8], thread: Option<&str>) -> Result<Brief> {
        let mut meta = json!({});
        if let Some(t) = thread {
            meta["threadId"] = t.into();
        }
        let m = if raw.len() <= MAX_JSON_SEND {
            meta["raw"] = base64(raw, true).into();
            self.post("/messages/send", meta)?
        } else {
            // Bigger ones (with files) go to the upload endpoint, as the
            // message itself after its metadata.
            let boundary = "=_upload_=_"; // not a prefix of one inside, which are letters after "=_idealos_"
            let mut body = format!(
                "--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{meta}\r\n--{boundary}\r\nContent-Type: message/rfc822\r\n\r\n"
            )
            .into_bytes();
            body.extend_from_slice(raw);
            body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
            let url = format!("{}/messages/send?uploadType=multipart", upload_api(&self.api));
            let kind = format!("multipart/related; boundary=\"{boundary}\"");
            self.request_raw("POST", &url, Some((&kind, &body))).map_err(|(_, e)| e)?
        };
        gmail::brief_from(&m).ok_or(Error::Rejected("an odd answer to send".into()))
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    use super::*;

    /// A request as the pretend Google saw it.
    #[derive(Debug, Clone)]
    struct Seen {
        line: String,
        auth: Option<String>,
        body: String,
    }

    /// A pretend Google on a local port, answering requests in order with
    /// `answers` (status and body), and keeping what it was sent.
    fn google(answers: Vec<(u16, &'static str)>) -> (String, Arc<Mutex<Vec<Seen>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for (status, body) in answers {
                let Ok((stream, _)) = listener.accept() else { return };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let (mut auth, mut length) = (None, 0);
                loop {
                    let mut h = String::new();
                    reader.read_line(&mut h).unwrap();
                    let h = h.trim_end();
                    if h.is_empty() {
                        break;
                    }
                    let (name, value) = h.split_once(": ").unwrap_or((h, ""));
                    if name.eq_ignore_ascii_case("authorization") {
                        auth = Some(value.to_owned());
                    }
                    if name.eq_ignore_ascii_case("content-length") {
                        length = value.parse().unwrap();
                    }
                }
                let mut buf = vec![0; length];
                reader.read_exact(&mut buf).unwrap();
                log.lock().unwrap().push(Seen {
                    line: line.trim_end().to_owned(),
                    auth,
                    body: String::from_utf8_lossy(&buf).into_owned(),
                });
                let mut out = stream;
                write!(
                    out,
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        (base, seen)
    }

    fn tokens() -> ConnectParams {
        ConnectParams {
            client_id: "cid".into(),
            client_secret: "secret".into(),
            refresh_token: "refresh me".into(),
        }
    }

    const TOKEN: &str = r#"{"access_token": "at1", "expires_in": 3599, "token_type": "Bearer"}"#;

    #[test]
    fn a_token_is_got_once_and_sent_with_each_request() {
        let (base, seen) = google(vec![
            (200, TOKEN),
            (200, r#"{"emailAddress": "you@example.com", "historyId": "77"}"#),
            (200, r#"{"messages": [{"id": "a", "threadId": "t"}]}"#),
        ]);
        let g = Google::with_endpoints(tokens(), &format!("{base}/gmail"), &format!("{base}/token"));
        assert_eq!(g.profile().unwrap().history_id, "77");
        assert_eq!(g.list(Some("p/2+"), 50, None).unwrap().ids, ["a"]);
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen[0].line, "POST /token HTTP/1.1");
        assert!(
            seen[0].body.contains("refresh_token=refresh+me")
                && seen[0].body.contains("grant_type=refresh_token"),
            "{}",
            seen[0].body
        );
        assert_eq!(seen[1].line, "GET /gmail/profile HTTP/1.1");
        assert_eq!(seen[1].auth.as_deref(), Some("Bearer at1"));
        assert_eq!(
            seen[2].line, "GET /gmail/messages?maxResults=50&pageToken=p%2F2%2B HTTP/1.1",
            "query values encoded"
        );
    }

    #[test]
    fn a_refused_token_is_renewed_once_and_old_history_means_sync_in_full() {
        let (base, seen) = google(vec![
            (200, TOKEN),
            (401, r#"{"error": {"code": 401, "message": "Invalid Credentials"}}"#),
            (200, r#"{"access_token": "at2", "expires_in": 3599}"#),
            (404, r#"{"error": {"code": 404, "message": "Requested entity was not found."}}"#),
            (403, r#"{"error": {"code": 403, "message": "Insufficient Permission"}}"#),
        ]);
        let g = Google::with_endpoints(tokens(), &format!("{base}/gmail"), &format!("{base}/token"));
        assert_eq!(g.history("12", None), Err(Error::HistoryExpired));
        assert_eq!(
            seen.lock().unwrap()[3].auth.as_deref(),
            Some("Bearer at2"),
            "tried again with a new token"
        );
        assert_eq!(g.labels(), Err(Error::Rejected("403: Insufficient Permission".into())));
    }

    #[test]
    fn a_revoked_sign_in_says_so_and_no_answer_is_unreachable() {
        let (base, _) = google(vec![(
            400,
            r#"{"error": "invalid_grant", "error_description": "Token has been expired or revoked."}"#,
        )]);
        let g = Google::with_endpoints(tokens(), &format!("{base}/gmail"), &format!("{base}/token"));
        assert_eq!(
            g.profile(),
            Err(Error::Rejected("signing in again failed (400): Token has been expired or revoked.".into()))
        );
        let nowhere =
            Google::with_endpoints(tokens(), "http://127.0.0.1:9/gmail", "http://127.0.0.1:9/token");
        assert!(matches!(nowhere.profile(), Err(Error::Unreachable(_))));
    }

    #[test]
    fn being_told_to_slow_down_waits_and_tries_again_then_counts_as_unreachable() {
        const QUOTA: &str = r#"{"error": {"code": 403, "message": "Quota exceeded for quota metric 'Total Query Cost' and limit 'Units per minute per user'"}}"#;
        let (base, seen) = google(vec![
            (200, TOKEN),
            (403, QUOTA),
            (429, r#"{"error": {"code": 429, "message": "Too many requests"}}"#),
            (200, r#"{"emailAddress": "you@example.com", "historyId": "9"}"#),
        ]);
        let mut g = Google::with_endpoints(tokens(), &format!("{base}/gmail"), &format!("{base}/token"));
        g.backoff = Duration::from_millis(1);
        assert_eq!(g.profile().unwrap().history_id, "9", "after two waits");
        assert_eq!(seen.lock().unwrap().len(), 4);

        let answers = std::iter::once((200, TOKEN)).chain(std::iter::repeat_n((403, QUOTA), 6)).collect();
        let (base, _) = google(answers);
        let mut g = Google::with_endpoints(tokens(), &format!("{base}/gmail"), &format!("{base}/token"));
        g.backoff = Duration::from_millis(1);
        assert!(
            matches!(g.profile(), Err(Error::Unreachable(why)) if why.contains("slow down")),
            "not a refusal"
        );
    }

    #[test]
    fn calendars_are_listed_by_page_and_events_read_by_window_or_token() {
        let (base, seen) = google(vec![
            (200, TOKEN),
            (200, r#"{"items": [{"id": "you@example.com", "primary": true}], "nextPageToken": "c2"}"#),
            (200, r#"{"items": [{"id": "fam#1@group.calendar.google.com", "selected": true}]}"#),
            (200, r#"{"items": [{"id": "e1", "status": "confirmed"}], "nextSyncToken": "tok/1"}"#),
            (200, r#"{"items": [{"id": "e1", "status": "cancelled"}], "nextSyncToken": "tok2"}"#),
            (
                410,
                r#"{"error": {"code": 410, "message": "Sync token is no longer valid, a full sync is required."}}"#,
            ),
        ]);
        let g = Google::with_endpoints(tokens(), &format!("{base}/gmail"), &format!("{base}/token"))
            .with_calendar_api(&format!("{base}/cal"));
        assert_eq!(g.calendar_list().unwrap().len(), 2);
        let q = EventsQuery { page: None, sync: None, from: 1_796_029_200_000, to: 1_796_115_600_000 };
        let page = g.events("fam#1@group.calendar.google.com", &q).unwrap();
        assert_eq!(page.sync_token.as_deref(), Some("tok/1"));
        let q = EventsQuery { sync: Some("tok/1".into()), ..q };
        assert!(gcal::is_cancelled(&g.events("p", &q).unwrap().events[0]));
        assert_eq!(g.events("p", &q), Err(Error::HistoryExpired));
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen[1].line, "GET /cal/users/me/calendarList?maxResults=250 HTTP/1.1");
        assert_eq!(seen[2].line, "GET /cal/users/me/calendarList?maxResults=250&pageToken=c2 HTTP/1.1");
        assert_eq!(
            seen[3].line,
            "GET /cal/calendars/fam%231%40group.calendar.google.com/events?singleEvents=true&maxResults=2500\
             &timeMin=2026-11-30T09%3A00%3A00Z&timeMax=2026-12-01T09%3A00%3A00Z HTTP/1.1"
        );
        assert_eq!(
            seen[4].line,
            "GET /cal/calendars/p/events?singleEvents=true&maxResults=2500&syncToken=tok%2F1 HTTP/1.1",
            "no window with a sync token"
        );
    }

    #[test]
    fn events_are_made_patched_and_deleted_and_gone_ones_say_so() {
        let (base, seen) = google(vec![
            (200, TOKEN),
            (200, r#"{"id": "n1", "summary": "Lunch"}"#),
            (200, r#"{"id": "e1", "summary": "Moved"}"#),
            (204, ""),
            (410, r#"{"error": {"code": 410, "message": "Resource has been deleted"}}"#),
            (404, r#"{"error": {"code": 404, "message": "Not Found"}}"#),
            (200, r#"{"items": [{"id": "h1"}]}"#),
            (200, r#"{"items": []}"#),
            (200, r#"{"id": "h2"}"#),
            (200, r#"{"items": []}"#),
            (404, r#"{"error": {"code": 404, "message": "Not Found"}}"#),
            (200, r#"{"items": []}"#),
        ]);
        let g = Google::with_endpoints(tokens(), &format!("{base}/gmail"), &format!("{base}/token"))
            .with_calendar_api(&format!("{base}/cal"));
        let body = json!({"summary": "Lunch"});
        assert_eq!(g.insert_event("fam#1", &body).unwrap()["id"], "n1");
        assert_eq!(g.patch_event("p", "e1", &body).unwrap()["summary"], "Moved");
        g.delete_event("p", "e1").unwrap();
        assert_eq!(g.delete_event("p", "e1"), Err(Error::NotFound), "410: deleted already");
        assert_eq!(g.patch_event("p", "e9", &body), Err(Error::NotFound));
        assert_eq!(g.events_by_uid("p", "h1@google.com").unwrap(), [json!({"id": "h1"})]);
        assert_eq!(g.events_by_uid("p", "h2@google.com").unwrap(), [json!({"id": "h2"})], "hidden");
        assert!(g.events_by_uid("p", "h3@google.com").unwrap().is_empty());
        assert!(g.events_by_uid("p", "h4@example.com").unwrap().is_empty(), "not an id at Google");
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen[8].line, "GET /cal/calendars/p/events/h2 HTTP/1.1");
        assert_eq!(seen[1].line, "POST /cal/calendars/fam%231/events HTTP/1.1");
        assert_eq!(seen[2].line, "PATCH /cal/calendars/p/events/e1 HTTP/1.1");
        assert_eq!(seen[3].line, "DELETE /cal/calendars/p/events/e1 HTTP/1.1");
        assert_eq!(
            seen[6].line,
            "GET /cal/calendars/p/events?iCalUID=h1%40google.com&showHiddenInvitations=true&maxResults=250 HTTP/1.1"
        );
        assert_eq!(serde_json::from_str::<Value>(&seen[1].body).unwrap(), body);
    }

    #[test]
    fn a_big_message_goes_to_the_upload_endpoint() {
        let (base, seen) =
            google(vec![(200, TOKEN), (200, r#"{"id": "s2", "threadId": "t9", "labelIds": ["SENT"]}"#)]);
        let g =
            Google::with_endpoints(tokens(), &format!("{base}/gmail/v1/users/me"), &format!("{base}/token"));
        let raw = [b"Subject: Big\r\n\r\n".as_slice(), &vec![b'A'; MAX_JSON_SEND]].concat();
        assert_eq!(g.send(&raw, Some("t9")).unwrap().id, "s2");
        let seen = &seen.lock().unwrap()[1];
        assert!(
            seen.line.starts_with("POST /upload/gmail/v1/users/me/messages/send?uploadType=multipart "),
            "{}",
            seen.line
        );
        let (meta, message) = seen.body.split_once("Content-Type: message/rfc822\r\n\r\n").unwrap();
        assert!(meta.contains(r#"{"threadId":"t9"}"#), "{meta}");
        assert!(message.starts_with("Subject: Big\r\n\r\nAAAA"));
        assert!(message.ends_with("AAAA\r\n--=_upload_=_--\r\n"));
    }

    #[test]
    fn sending_posts_the_raw_message_in_its_thread() {
        let (base, seen) =
            google(vec![(200, TOKEN), (200, r#"{"id": "s1", "threadId": "t9", "labelIds": ["SENT"]}"#)]);
        let g = Google::with_endpoints(tokens(), &format!("{base}/gmail"), &format!("{base}/token"));
        let brief = g.send(b"Subject: Hi\r\n\r\nHello", Some("t9")).unwrap();
        assert_eq!((brief.id.as_str(), brief.labels.as_slice()), ("s1", &["SENT".to_string()][..]));
        let sent: Value = serde_json::from_str(&seen.lock().unwrap()[1].body).unwrap();
        assert_eq!(sent["threadId"], "t9");
        assert_eq!(
            crate::message::unbase64(sent["raw"].as_str().unwrap()).unwrap(),
            b"Subject: Hi\r\n\r\nHello"
        );
    }
}
