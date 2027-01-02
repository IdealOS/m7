//! Requests to a social network's servers, behind [`Http`] so tests (and
//! `sociald --fake`) can answer them without the network.
//!
//! [`Https`] is the real one: ureq with rustls and Mozilla's roots built in,
//! like maild's. It goes only to `https:` addresses, and reads at most
//! [`MAX_BODY`] of an answer.

use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

/// The most of one answer read.
pub const MAX_BODY: u64 = 4 * 1024 * 1024;

/// One request.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub url: String,
    /// Sent as `Authorization: Bearer …`.
    pub bearer: Option<String>,
    pub body: Body,
}

/// How a request is sent.
#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    Get,
    /// A POST with nothing in it (XRPC procedures that take no input refuse even `{}`).
    Empty,
    /// A POST of this JSON.
    Json(Value),
    /// A POST of a file's bytes, of this MIME type.
    File(&'static str, Arc<[u8]>),
}

/// An answer: its status and its body, as text.
#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    pub status: u16,
    pub body: String,
}

pub trait Http: Send + Sync {
    /// Send `req`: the answer, whatever its status, or why there was none.
    fn send(&self, req: &Request) -> Result<Response, String>;
}

/// Over HTTPS.
pub struct Https {
    agent: ureq::Agent,
}

impl Default for Https {
    fn default() -> Https {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(60)))
            .http_status_as_error(false)
            .user_agent("moxon-sociald")
            .build()
            .into();
        Https { agent }
    }
}

impl Http for Https {
    fn send(&self, req: &Request) -> Result<Response, String> {
        if !req.url.starts_with("https://") {
            return Err(format!("only https: addresses, not {}", req.url));
        }
        let auth = req.bearer.as_ref().map(|t| format!("Bearer {t}"));
        let sent = match &req.body {
            Body::Get => {
                let mut r = self.agent.get(&req.url).header("Accept", "application/json");
                if let Some(a) = &auth {
                    r = r.header("Authorization", a);
                }
                r.call()
            }
            Body::Empty => {
                let mut r = self.agent.post(&req.url);
                if let Some(a) = &auth {
                    r = r.header("Authorization", a);
                }
                r.send_empty()
            }
            Body::Json(body) => {
                let mut r = self.agent.post(&req.url).header("Content-Type", "application/json");
                if let Some(a) = &auth {
                    r = r.header("Authorization", a);
                }
                r.send(body.to_string())
            }
            Body::File(mime, bytes) => {
                let mut r = self.agent.post(&req.url).header("Content-Type", *mime);
                if let Some(a) = &auth {
                    r = r.header("Authorization", a);
                }
                r.send(&bytes[..])
            }
        };
        let mut resp = sent.map_err(|e| e.to_string())?;
        let status = resp.status().as_u16();
        let mut body = String::new();
        resp.body_mut()
            .as_reader()
            .take(MAX_BODY)
            .read_to_string(&mut body)
            .map_err(|e| format!("reading the answer: {e}"))?;
        Ok(Response { status, body })
    }
}
