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
            ("app.bsky.feed.getTimeline", _) => ok(timeline()),
            ("com.atproto.repo.uploadBlob", Body::File(mime, bytes)) => ok(json!({"blob": {
                "$type": "blob", "ref": {"$link": "fake"}, "mimeType": mime, "size": bytes.len()}})),
            ("com.atproto.repo.createRecord", Body::Json(b)) => {
                let n = self.posts.fetch_add(1, Ordering::Relaxed) + 1;
                let repo = b["repo"].as_str().unwrap_or("did:plc:someone");
                ok(json!({"uri": format!("at://{repo}/app.bsky.feed.post/fake{n}"), "cid": "fake"}))
            }
            _ => Ok(Response { status: 400, body: json!({"error": "MethodNotImplemented"}).to_string() }),
        }
    }
}

/// A post on the pretend timeline.
fn feed_post(rkey: &str, handle: &str, name: &str, text: &str, at: &str, counts: [u64; 3]) -> Value {
    json!({"post": {
        "uri": format!("at://did:plc:{}/app.bsky.feed.post/{rkey}", handle.replace('.', "-")),
        "author": {"handle": handle, "displayName": name},
        "record": {"text": text, "createdAt": at},
        "replyCount": counts[0], "repostCount": counts[1], "likeCount": counts[2]
    }})
}

/// The pretend Following timeline: one page, the same every time.
pub(crate) fn timeline() -> Value {
    let mut card = feed_post(
        "t1",
        "ana.bsky.social",
        "Ana Ruiz",
        "Wrote up how the new tram line got its level boarding.",
        "2026-12-11T14:10:00Z",
        [4, 12, 58],
    );
    card["post"]["embed"] = json!({"$type": "app.bsky.embed.external#view", "external": {
        "uri": "https://tram.example/line-7", "title": "Line 7 is back on the riverside",
        "description": "After eleven weeks of track work, Line 7 runs along the river again."}});
    let mut pictures = feed_post(
        "t2",
        "sam.bsky.social",
        "Sam",
        "First snow of the year on the harbour.",
        "2026-12-11T12:45:00Z",
        [2, 3, 41],
    );
    pictures["post"]["embed"] = json!({"$type": "app.bsky.embed.images#view", "images": [
        {"alt": "Snow on the harbour wall at dawn"}, {"alt": "A gull on a snowy bollard"}]});
    pictures["reason"] = json!({"$type": "app.bsky.feed.defs#reasonRepost",
        "by": {"handle": "ana.bsky.social", "displayName": "Ana Ruiz"}});
    let mut reply = feed_post(
        "t3",
        "lee.bsky.social",
        "",
        "Same here: soup weather. The spiced lentil one froze really well.",
        "2026-12-11T09:30:00Z",
        [0, 0, 6],
    );
    reply["reply"] =
        json!({"parent": {"author": {"handle": "kitchen.bsky.social", "displayName": "The Slow Kitchen"}}});
    reply["post"]["embed"] = json!({"$type": "app.bsky.embed.record#view", "record": {
        "$type": "app.bsky.embed.record#viewRecord",
        "author": {"handle": "kitchen.bsky.social", "displayName": "The Slow Kitchen"},
        "value": {"text": "Three big pots that freeze well this winter."}}});
    json!({"feed": [card, pictures, reply]})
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
