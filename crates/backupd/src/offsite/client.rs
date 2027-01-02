//! Talking to a backup server (`docs/backup-server.md`): signed HTTPS requests, with
//! uploads held to a rate.
//!
//! Blocking (ureq); the service runs it off the bus's thread.

use std::io::Read;
use std::time::{Duration, Instant};

use backup_crypto::request;
use ed25519_dalek::SigningKey;
use serde::Deserialize;

use super::{Error, Result};

/// How long one request may take, start to finish: a 16 MB pack at a slow
/// 100 KB/s takes under three minutes.
const TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Most bytes read from an answer that isn't an object.
const MAX_ANSWER: u64 = 1 << 20;
/// Most bytes of sync records in one answer: the server sends about 8 MB, or
/// one record of up to 4 MB.
const MAX_SYNC_ANSWER: u64 = 16 << 20;

/// What a backup server said about an upload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Put {
    Stored,
    /// It was there already: the server never overwrites.
    AlreadyThere,
}

/// What a backup server said about removing an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    /// It goes when its wait is over, or wasn't there.
    Done,
    /// The replacement was made from one that isn't the newest any more.
    Stale,
}

/// One stored object or manifest, from a listing.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Listed {
    pub name: String,
    pub size: u64,
}

#[derive(Deserialize)]
struct Listing {
    entries: Vec<Listed>,
    next: Option<String>,
}

/// The caller's vault, as `GET /v1/vault` describes it.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct VaultInfo {
    pub quota: u64,
    pub used: u64,
}

/// A backup server, and the key that signs requests to it.
pub struct Client {
    base: String,
    key: SigningKey,
    agent: ureq::Agent,
    /// Most bytes a second to upload; 0 for no limit.
    limit: u64,
}

impl Client {
    /// The server at `base` (`https://backup.example.com`, no path).
    pub fn new(base: &str, key: SigningKey, limit: u64) -> Client {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .http_status_as_error(false)
            .user_agent("moxon-backupd")
            .build()
            .into();
        Client { base: base.trim_end_matches('/').to_owned(), key, agent, limit }
    }

    /// Check that `base` is a backup server, without signing in.
    pub fn check(&self) -> Result<()> {
        let mut answer = self
            .agent
            .get(format!("{}/v1/status", self.base))
            .call()
            .map_err(|e| Error::Network(format!("can't reach {}: {e}", self.base)))?;
        let body = read(&mut answer)?;
        let status: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
        if answer.status() != 200 || status["service"] != "backup-server" {
            return Err(Error::Server(format!("{} isn't a backup server", self.base)));
        }
        Ok(())
    }

    /// Trade an invite code for a credential: this key, enrolled as `name`.
    pub fn enrol(&self, invite: &str, name: &str) -> Result<()> {
        let body = serde_json::json!({"code": invite, "name": name}).to_string().into_bytes();
        let (status, answer) = self.send("POST", "/v1/enrol", Some(&body))?;
        match status {
            201 => Ok(()),
            _ => Err(refused(status, &answer, "enrolling")),
        }
    }

    /// Leave the vault: the server takes this key no more.
    pub fn leave(&self) -> Result<()> {
        let (status, answer) = self.send("POST", "/v1/leave", Some(b""))?;
        match status {
            200 => Ok(()),
            _ => Err(refused(status, &answer, "leaving the vault")),
        }
    }

    pub fn vault(&self) -> Result<VaultInfo> {
        let (status, answer) = self.send("GET", "/v1/vault", None)?;
        if status != 200 {
            return Err(refused(status, &answer, "reading the vault"));
        }
        serde_json::from_slice(&answer).map_err(|e| Error::Server(format!("an odd vault: {e}")))
    }

    /// Upload `body` as object (`kind` "objects") or manifest ("manifests") `name`.
    pub fn put(&self, kind: &str, name: &str, body: &[u8]) -> Result<Put> {
        let (status, answer) = self.send("PUT", &format!("/v1/{kind}/{name}"), Some(body))?;
        match status {
            201 => Ok(Put::Stored),
            200 => Ok(Put::AlreadyThere),
            _ => Err(refused(status, &answer, &format!("uploading {name}"))),
        }
    }

    /// Download object or manifest `name`; `None` if the server hasn't it.
    pub fn get(&self, kind: &str, name: &str, most: u64) -> Result<Option<Vec<u8>>> {
        let path = format!("/v1/{kind}/{name}");
        let mut answer = self.request("GET", &path, None)?;
        let status = answer.status().as_u16();
        if status == 404 {
            return Ok(None);
        }
        let mut body = Vec::new();
        answer
            .body_mut()
            .with_config()
            .limit(most)
            .reader()
            .read_to_end(&mut body)
            .map_err(|e| Error::Network(format!("downloading {name}: {e}")))?;
        if status != 200 {
            return Err(refused(status, &body, &format!("downloading {name}")));
        }
        Ok(Some(body))
    }

    /// Ask for object `name` to go after the server's wait, or to be replaced: by what's
    /// sealed, made from the waiting replacement with this SHA-256 ("" for none).
    pub fn ask_removal(&self, name: &str, replacement: Option<(&[u8], &str)>) -> Result<Asked> {
        let (body, over) = replacement.unwrap_or_default();
        let over = if over.is_empty() { String::new() } else { format!("?over={over}") };
        let (status, answer) = self.send("PUT", &format!("/v1/removals/{name}{over}"), Some(body))?;
        match status {
            200 => Ok(Asked::Done),
            409 => Ok(Asked::Stale),
            _ => Err(refused(status, &answer, &format!("asking to remove {name}"))),
        }
    }

    /// Whether the server takes [`Client::ask_removal`]: one from before it doesn't.
    pub fn removes(&self) -> Result<bool> {
        let (status, answer) = self.send("GET", &format!("/v1/removals/{}", "0".repeat(64)), None)?;
        match status {
            200 => Ok(true),
            404 => Ok(false),
            _ => Err(refused(status, &answer, "asking about removing files")),
        }
    }

    /// The newest replacement waiting to take object `name`'s place.
    pub fn replacement(&self, name: &str) -> Result<Option<Vec<u8>>> {
        self.get("removals", &format!("{name}/replacement"), super::restore::MOST)
    }

    /// Whether object `name` was removed as a device asked: `Some(true)` if it was
    /// replaced, `Some(false)` if it was deleted.
    pub fn removed(&self, name: &str) -> Result<Option<bool>> {
        let (status, answer) = self.send("GET", &format!("/v1/removals/{name}"), None)?;
        match status {
            200 => {
                let answer: serde_json::Value = serde_json::from_slice(&answer).unwrap_or_default();
                Ok(answer["removed"]["replaced"].as_bool())
            }
            404 => Ok(None),
            _ => Err(refused(status, &answer, &format!("asking about {name}"))),
        }
    }

    /// Every object or manifest in the vault, in name order.
    pub fn list(&self, kind: &str) -> Result<Vec<Listed>> {
        let mut out = Vec::new();
        let mut after = String::new();
        loop {
            let mut path = format!("/v1/{kind}?limit=1000");
            if !after.is_empty() {
                path.push_str(&format!("&after={after}"));
            }
            let (status, answer) = self.send("GET", &path, None)?;
            if status != 200 {
                return Err(refused(status, &answer, "listing the vault"));
            }
            let page: Listing =
                serde_json::from_slice(&answer).map_err(|e| Error::Server(format!("an odd listing: {e}")))?;
            out.extend(page.entries);
            match page.next {
                Some(next) => after = next,
                None => return Ok(out),
            }
        }
    }

    /// Append a sealed sync record to log `log`; its sequence number.
    pub fn sync_append(&self, log: &str, record: &[u8]) -> Result<u64> {
        let (status, answer) = self.send("POST", &format!("/v1/sync/logs/{log}"), Some(record))?;
        if status != 201 {
            return Err(refused(status, &answer, "sending a change"));
        }
        let answer: serde_json::Value = serde_json::from_slice(&answer).unwrap_or_default();
        answer["seq"].as_u64().ok_or_else(|| Error::Server("an odd answer to a sync record".into()))
    }

    /// The vault's sync records after sequence number `after`, up to `limit`.
    pub fn sync_changes(&self, after: u64, limit: u32) -> Result<Vec<backup_crypto::sync::Entry>> {
        let path = format!("/v1/sync/changes?after={after}&limit={limit}");
        let mut answer = self.request("GET", &path, None)?;
        let status = answer.status().as_u16();
        let mut body = Vec::new();
        answer
            .body_mut()
            .with_config()
            .limit(MAX_SYNC_ANSWER)
            .reader()
            .read_to_end(&mut body)
            .map_err(|e| Error::Network(format!("reading changes: {e}")))?;
        if status != 200 {
            return Err(refused(status, &body, "reading changes"));
        }
        backup_crypto::sync::decode(&body).ok_or_else(|| Error::Server("an odd list of changes".into()))
    }

    /// A signed request; the answer's status and (small) body.
    fn send(&self, method: &str, path: &str, body: Option<&[u8]>) -> Result<(u16, Vec<u8>)> {
        let mut answer = self.request(method, path, body)?;
        let status = answer.status().as_u16();
        Ok((status, read(&mut answer)?))
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&[u8]>,
    ) -> Result<ureq::http::Response<ureq::Body>> {
        let hash = body.map(protocol::sha256::hex).unwrap_or_default();
        let mut request = ureq::http::Request::builder().method(method).uri(format!("{}{path}", self.base));
        for (name, value) in request::sign(&self.key, method, path, now(), &hash) {
            request = request.header(name, value);
        }
        let sent = match body {
            Some(body) => {
                let mut throttled = Throttled::new(body, self.limit);
                // The server refuses an upload that's too big or over quota from its
                // headers: waiting for its go-ahead hears that before sending the body.
                let request = request
                    .header("content-length", body.len())
                    .header("expect", "100-continue")
                    .body(ureq::SendBody::from_reader(&mut throttled))
                    .expect("a well-formed request");
                self.agent.run(request)
            }
            None => self.agent.run(request.body(()).expect("a well-formed request")),
        };
        sent.map_err(|e| Error::Network(format!("{method} {path}: {e}")))
    }
}

fn read(answer: &mut ureq::http::Response<ureq::Body>) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    answer
        .body_mut()
        .as_reader()
        .take(MAX_ANSWER)
        .read_to_end(&mut body)
        .map_err(|e| Error::Network(format!("reading the server's answer: {e}")))?;
    Ok(body)
}

/// A refusal as an error, with the server's reason (`{"error": "..."}`).
fn refused(status: u16, body: &[u8], doing: &str) -> Error {
    let why = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_owned))
        .unwrap_or_else(|| String::from_utf8_lossy(&body[..body.len().min(200)]).into_owned());
    let message = format!("{doing}: the server said {status} ({why})");
    match status {
        401 | 403 => Error::Refused(message),
        507 => Error::Full(message),
        _ => Error::Server(message),
    }
}

/// Seconds since the epoch, for signing.
fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Bytes read no faster than `limit` a second (0: as fast as they're asked for).
struct Throttled<'a> {
    bytes: &'a [u8],
    limit: u64,
    start: Instant,
    sent: u64,
}

impl<'a> Throttled<'a> {
    fn new(bytes: &'a [u8], limit: u64) -> Throttled<'a> {
        Throttled { bytes, limit, start: Instant::now(), sent: 0 }
    }
}

impl Read for Throttled<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut most = buf.len().min(self.bytes.len());
        if self.limit > 0 {
            // Wait until what's been sent is within the rate, then send at most a
            // tenth of a second's worth.
            let due = Duration::from_secs_f64(self.sent as f64 / self.limit as f64);
            if let Some(wait) = due.checked_sub(self.start.elapsed()) {
                std::thread::sleep(wait);
            }
            most = most.min((self.limit / 10).max(1) as usize);
        }
        let (now, rest) = self.bytes.split_at(most);
        buf[..most].copy_from_slice(now);
        self.bytes = rest;
        self.sent += most as u64;
        Ok(most)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_throttled_body_takes_as_long_as_its_rate_says() {
        let bytes = vec![7u8; 30_000];
        let start = Instant::now();
        let mut out = Vec::new();
        Throttled::new(&bytes, 100_000).read_to_end(&mut out).unwrap();
        assert_eq!(out, bytes);
        let took = start.elapsed();
        assert!(took >= Duration::from_millis(200) && took < Duration::from_secs(2), "{took:?}");
        let start = Instant::now();
        Throttled::new(&bytes, 0).read_to_end(&mut Vec::new()).unwrap();
        assert!(start.elapsed() < Duration::from_millis(50));
    }
}
