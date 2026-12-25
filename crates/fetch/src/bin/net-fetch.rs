//! `net-fetch`: one fetch, for a service that mustn't touch the network
//! itself. It reads one JSON [`fetch::Request`] on stdin and writes one JSON
//! line on stdout, then the body's bytes:
//!
//! ```text
//! {"ok":{"status":200,"url":"https://…","contentType":"…","length":1234}}
//! {"notModified":true}
//! {"error":{"kind":"forbidden","detail":"…"}}
//! ```
//!
//! A request with `progress` gets `{"progress":{"done":65536,"total":1234567,"unit":"bytes"}}`
//! lines first, as the body comes (a [`fetch::Progress`], throttled by
//! `protocol::progress::Reporter`).
//!
//! It exits 0 whatever happened to the fetch, and 2 if the request didn't
//! parse. The caller runs it sandboxed (its own uid, HTTPS out only).

use std::io::{Read, Write};

use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum Out {
    Ok {
        #[serde(flatten)]
        response: fetch::Response,
        length: usize,
    },
    NotModified(bool),
    Error(fetch::Error),
    Progress(fetch::Progress),
}

fn main() {
    let mut input = Vec::new();
    if std::io::stdin().take(4 * fetch::MAX_POST as u64 + 64 * 1024).read_to_end(&mut input).is_err() {
        std::process::exit(2);
    }
    let req: fetch::Request = match serde_json::from_slice(&input) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("net-fetch: a bad request: {e}");
            std::process::exit(2);
        }
    };
    let mut tell = |p: fetch::Progress| {
        if req.progress {
            let line = serde_json::to_string(&Out::Progress(p)).expect("serializes");
            let mut stdout = std::io::stdout().lock();
            let _ = writeln!(stdout, "{line}").and_then(|()| stdout.flush());
        }
    };
    let (out, body) = match fetch::get_with(&req, &fetch::Policy::default().for_request(&req), &mut tell) {
        Ok(fetch::Fetched::Ok(mut response)) => {
            let body = std::mem::take(&mut response.body);
            (Out::Ok { length: body.len(), response }, body)
        }
        Ok(fetch::Fetched::NotModified) => (Out::NotModified(true), Vec::new()),
        Err(e) => (Out::Error(e), Vec::new()),
    };
    let mut stdout = std::io::stdout().lock();
    let line = serde_json::to_string(&out).expect("serializes");
    let _ = writeln!(stdout, "{line}").and_then(|()| stdout.write_all(&body)).and_then(|()| stdout.flush());
}
