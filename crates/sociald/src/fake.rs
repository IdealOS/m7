//! A pretend Bluesky, for trying the Social app without the network
//! (`sociald --fake`, app-shot): [`HANDLE`] is connected from the start, any
//! handle signs in with any app password, every handle with a dot exists, and
//! posts go nowhere.

use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};

use crate::http::{Body, Http, Request, Response};

/// The account `sociald --fake` starts with, connected.
pub const HANDLE: &str = "you.bsky.social";

/// Secrets holding [`HANDLE`]'s pretend session, for `sociald --fake`.
pub fn secrets() -> crate::MemorySecrets {
    let s = crate::bluesky::Session {
        did: format!("did:plc:{}", HANDLE.replace('.', "-")),
        handle: HANDLE.into(),
        pds: "https://bsky.social".into(),
        access: "fake-access".into(),
        refresh: "fake-refresh".into(),
        signed_out: false,
    };
    let kept = crate::MemorySecrets::default();
    kept.0.borrow_mut().insert(format!("bluesky:{}", s.did), serde_json::to_string(&s).expect("JSON"));
    kept
}

#[derive(Default)]
pub struct Fake {
    posts: AtomicU32,
}

fn ok(v: Value) -> Result<Response, String> {
    Ok(Response { status: 200, body: v.to_string() })
}

fn session(handle: &str) -> Value {
    json!({"did": format!("did:plc:{}", handle.replace('.', "-")), "handle": handle,
           "accessJwt": "fake-access", "refreshJwt": "fake-refresh"})
}

impl Http for Fake {
    fn send(&self, req: &Request) -> Result<Response, String> {
        let nsid = req.url.split("/xrpc/").nth(1).unwrap_or_default();
        let nsid = nsid.split('?').next().unwrap_or_default();
        match (nsid, &req.body) {
            ("com.atproto.server.createSession", Body::Json(b)) => {
                let id = b["identifier"].as_str().unwrap_or("someone.bsky.social");
                // Its own DIDs back to handles: a connect signs in again by DID.
                let handle = match id.strip_prefix("did:plc:") {
                    Some(rest) => rest.replace('-', "."),
                    None if id.contains('.') => id.to_string(),
                    None => format!("{id}.bsky.social"),
                };
                ok(session(&handle))
            }
            ("com.atproto.server.refreshSession", _) => ok(session("someone.bsky.social")),
            ("com.atproto.server.deleteSession", _) => ok(Value::Null),
            ("com.atproto.server.createAppPassword", Body::Json(b)) => {
                ok(json!({"name": b["name"], "password": "fake-fake-fake-fake", "privileged": false}))
            }
            ("com.atproto.identity.resolveHandle", _) => {
                let handle = req.url.split("handle=").nth(1).unwrap_or_default();
                ok(json!({"did": format!("did:plc:{}", handle.replace('.', "-"))}))
            }
            ("com.atproto.repo.createRecord", Body::Json(b)) => {
                let n = self.posts.fetch_add(1, Ordering::Relaxed) + 1;
                let repo = b["repo"].as_str().unwrap_or("did:plc:someone");
                ok(json!({"uri": format!("at://{repo}/app.bsky.feed.post/fake{n}"), "cid": "fake"}))
            }
            _ => Ok(Response { status: 400, body: json!({"error": "MethodNotImplemented"}).to_string() }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connecting_with_a_password_keeps_the_handle() {
        let s = crate::bluesky::connect(
            &Fake::default(),
            "https://bsky.social",
            "ana.bsky.social",
            "pw",
            None,
            "t",
        )
        .unwrap();
        assert_eq!(s.handle, "ana.bsky.social");
    }
}
