//! An email's HTML as a simple HTML tree (the `simplehtml` crate's `Doc`),
//! which Mail shows with the compositor's `html` node.
//!
//! HTML from a stranger is parsed by `html-worker`, a separate program run in
//! the tightest sandbox (another user, no network, nowhere to write, capped
//! memory, killed after [`WORKER_TIME`]), never by maild itself. What it says
//! back is checked like anything else untrusted: it must be a valid tree,
//! within the limits, and small enough to keep on the email.
//!
//! Without the worker (it isn't beside maild, or isn't set up, as in unit
//! tests) emails keep only their text.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde_json::Value;

/// The most HTML the worker reads.
pub const MAX_HTML_BYTES: usize = 2 * 1024 * 1024;
/// The largest tree kept on an email, as JSON: with the email's text, its
/// document must stay under the database's 1 MB.
pub const MAX_DOC_BYTES: usize = 512 * 1024;
/// The most the worker may answer: a tree, with any `data:` pictures in it
/// (taken out to be blobs before it's kept).
pub const MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
/// The address space the worker may use.
pub const WORKER_MEMORY: u64 = 256 * 1024 * 1024;
/// How long one email may take.
pub const WORKER_TIME: Duration = Duration::from_secs(5);
/// The Unix user the worker runs as, when maild runs as root: it owns nothing.
pub const WORKER_USER: u32 = 61_002;

static WORKER: OnceLock<PathBuf> = OnceLock::new();

/// Use `program` as the worker. Only the first call counts.
pub fn set_worker(program: PathBuf) {
    let _ = WORKER.set(program);
}

/// An email's HTML as a tree to keep, and the pictures it had in `data:` URLs,
/// taken out to be stored as blobs: the tree names each by a made-up
/// Content-ID (`data:1` and so on, which no real one can be, having no `@`).
#[derive(Debug, Clone, PartialEq)]
pub struct Tree {
    pub doc: Value,
    pub pictures: Vec<(String, Vec<u8>)>,
    /// What the HTML lost to normalizing, as the worker says (untrusted: see
    /// [`crate::tally`], which counts it only by names it knows).
    pub dropped: Vec<simplehtml::Dropped>,
}

/// The most things lost the worker's answer is read for.
pub const MOST_DROPPED: usize = 1024;

/// What the worker answers: the tree, and what normalizing left out.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Answer<D> {
    pub doc: D,
    #[serde(default)]
    pub dropped: Vec<simplehtml::Dropped>,
}

/// `html` as a simple HTML tree, or None if there's no worker, it failed, or
/// the tree is too big to keep.
pub fn to_doc(html: &str) -> Option<Tree> {
    let program = WORKER.get()?;
    match run(program, html) {
        Ok(doc) => doc,
        Err(e) => {
            log::warn!("maild: html-worker: {e}");
            None
        }
    }
}

fn run(program: &Path, html: &str) -> Result<Option<Tree>, String> {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).current_dir("/");
    if std::env::var_os("IDEALOS_NO_SANDBOX").is_none() {
        use sandbox::{Limit, Sandbox, Spec};
        let limits = vec![
            (Limit::Memory, WORKER_MEMORY),
            (Limit::FileSize, 0),
            (Limit::OpenFiles, 16),
            (Limit::CoreSize, 0),
        ];
        let sb =
            Sandbox::prepare(&Spec::for_helper(program, WORKER_USER, limits)).map_err(|e| e.to_string())?;
        use std::os::unix::process::CommandExt;
        // SAFETY: enter only makes system calls, between fork and exec.
        unsafe { cmd.pre_exec(move || sb.enter()) };
    }
    let mut child = cmd.spawn().map_err(|e| format!("couldn't start it: {e}"))?;
    let mut stdin = child.stdin.take().expect("piped");
    let input = html.as_bytes()[..html.len().min(MAX_HTML_BYTES)].to_vec();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let mut stdout = child.stdout.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let r = (&mut stdout).take(MAX_OUTPUT_BYTES as u64 + 1).read_to_end(&mut out);
        r.map(|_| out)
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < WORKER_TIME => std::thread::sleep(Duration::from_millis(5)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("it took over {} s", WORKER_TIME.as_secs()));
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let _ = writer.join();
    let out = reader.join().map_err(|_| "its reader failed")?.map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("it failed ({status})"));
    }
    if out.len() > MAX_OUTPUT_BYTES {
        return Ok(None);
    }
    let (doc, dropped) = checked(&out)?;
    Ok(kept(doc)?.map(|t| Tree { dropped, ..t }))
}

/// The worker's answer, if it's a valid tree.
fn checked(out: &[u8]) -> Result<(simplehtml::Doc, Vec<simplehtml::Dropped>), String> {
    let a: Answer<simplehtml::Doc> =
        serde_json::from_slice(out).map_err(|e| format!("it said nonsense: {e}"))?;
    a.doc.validate(&simplehtml::Limits::default()).map_err(|e| format!("its tree: {e}"))?;
    let mut dropped = a.dropped;
    dropped.truncate(MOST_DROPPED);
    Ok((a.doc, dropped))
}

/// `doc` with its `data:` pictures taken out, if it's then small enough to
/// keep (if not, the email shows its text).
fn kept(mut doc: simplehtml::Doc) -> Result<Option<Tree>, String> {
    let pictures = take_pictures(&mut doc);
    let json = serde_json::to_vec(&doc).map_err(|e| e.to_string())?;
    if json.len() > MAX_DOC_BYTES {
        return Ok(None);
    }
    let doc = serde_json::from_slice(&json).map_err(|e| e.to_string())?;
    Ok(Some(Tree { doc, pictures, dropped: Vec::new() }))
}

/// Take the `data:` pictures out of `doc`, naming each by a made-up Content-ID
/// instead; the same picture twice is one. One that isn't base64 is dropped.
fn take_pictures(doc: &mut simplehtml::Doc) -> Vec<(String, Vec<u8>)> {
    use simplehtml::{ImageSrc, Kind};
    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    let mut seen: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for node in &mut doc.nodes {
        let Kind::Image(img) = &mut node.kind else { continue };
        let ImageSrc::Data { base64, .. } = &img.src else { continue };
        let cid = match seen.get(base64) {
            Some(cid) => Some(cid.clone()),
            None => crate::message::unbase64(base64).map(|bytes| {
                let cid = format!("data:{}", out.len() + 1);
                out.push((cid.clone(), bytes));
                seen.insert(base64.clone(), cid.clone());
                cid
            }),
        };
        img.src = cid.map_or(ImageSrc::None, ImageSrc::Cid);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_is_checked_before_its_kept() {
        let doc = simplehtml::normalize("<p>Hi <a href='https://x.example'>there</a></p>");
        let answer = |dropped| serde_json::to_vec(&Answer { doc: &doc, dropped }).unwrap();
        let (v, dropped) = checked(&answer(Vec::new())).unwrap();
        assert_eq!(v.links, ["https://x.example"]);
        assert!(dropped.is_empty());
        // What it says was left out is read only so far.
        let many = vec![simplehtml::Dropped::Property("x".into()); MOST_DROPPED + 50];
        assert_eq!(checked(&answer(many)).unwrap().1.len(), MOST_DROPPED);
        assert!(checked(&serde_json::to_vec(&doc).unwrap()).is_err(), "a tree alone isn't an answer");
        assert!(checked(b"{\"version\": 1}").is_err());
        assert!(checked(b"not json").is_err());
    }

    #[test]
    fn data_pictures_are_taken_out_to_be_blobs() {
        let gif = "R0lGODlhAQABAAAAACw=";
        let html = format!(
            "<img src='data:image/gif;base64,{gif}'><img src='data:image/gif;base64,{gif}'>\
             <img src='data:image/png;base64,iVBO'><img src='cid:logo@x'><img src='data:image/gif;base64,!!'>"
        );
        let tree = kept(simplehtml::normalize(&html)).unwrap().unwrap();
        let bytes = crate::message::unbase64(gif).unwrap();
        assert_eq!(
            tree.pictures,
            [
                ("data:1".to_string(), bytes),
                ("data:2".to_string(), crate::message::unbase64("iVBO").unwrap())
            ]
        );
        let doc: simplehtml::Doc = serde_json::from_value(tree.doc).unwrap();
        let srcs: Vec<simplehtml::ImageSrc> = doc
            .nodes
            .iter()
            .filter_map(|n| match &n.kind {
                simplehtml::Kind::Image(i) => Some(i.src.clone()),
                _ => None,
            })
            .collect();
        use simplehtml::ImageSrc::{Cid, None as Gone};
        assert_eq!(
            srcs,
            [Cid("data:1".into()), Cid("data:1".into()), Cid("data:2".into()), Cid("logo@x".into()), Gone]
        );
    }
}
