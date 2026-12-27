//! A message's HTML as a simple HTML tree, made by `html-worker` (maild's), a separate
//! program in the tightest sandbox: another user, no network, nowhere to write, capped
//! memory and time. This process never parses it. Without the worker, messages keep
//! only their text.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use protocol::chat::MAX_FORMATTED_BYTES;
use serde::Deserialize;
use serde_json::Value;

/// The most HTML read of one message: Matrix events are at most 64 KB.
const MAX_HTML: usize = 64 * 1024;
const MAX_OUTPUT: u64 = 1024 * 1024;
const MEMORY: u64 = 256 * 1024 * 1024;
const TIME: Duration = Duration::from_secs(5);
/// The Unix user the worker runs as on the device: `html-worker`'s, which owns nothing.
const USER: u32 = 61_002;

#[derive(Deserialize)]
struct Answer {
    doc: simplehtml::Doc,
}

/// `html` as a tree to keep; none if it can't be had, or is too big.
pub async fn to_tree(worker: Option<PathBuf>, html: String) -> Option<Value> {
    let worker = worker?;
    match tokio::task::spawn_blocking(move || run(&worker, &html)).await {
        Ok(Ok(tree)) => tree,
        Ok(Err(e)) => {
            log::warn!("chatd-matrix: html-worker: {e}");
            None
        }
        Err(_) => None,
    }
}

fn run(worker: &Path, html: &str) -> Result<Option<Value>, String> {
    if html.len() > MAX_HTML {
        return Ok(None);
    }
    let mut cmd = Command::new(worker);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).current_dir("/");
    if std::env::var_os("IDEALOS_NO_SANDBOX").is_none() {
        use sandbox::{Limit, Sandbox, Spec};
        use std::os::unix::process::CommandExt;
        let limits =
            vec![(Limit::Memory, MEMORY), (Limit::FileSize, 0), (Limit::OpenFiles, 16), (Limit::CoreSize, 0)];
        let sandbox = Sandbox::prepare(&Spec::for_helper(worker, USER, limits)).map_err(|e| e.to_string())?;
        // SAFETY: enter only makes system calls, between fork and exec.
        unsafe { cmd.pre_exec(move || sandbox.enter()) };
    }
    let mut child = cmd.spawn().map_err(|e| format!("couldn't start it: {e}"))?;
    let mut stdin = child.stdin.take().expect("piped");
    let input = html.as_bytes().to_vec();
    let writer = std::thread::spawn(move || _ = stdin.write_all(&input));
    let stdout = child.stdout.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        stdout.take(MAX_OUTPUT + 1).read_to_end(&mut out).map(|_| out)
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < TIME => std::thread::sleep(Duration::from_millis(2)),
            other => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(other.err().map_or_else(|| "it took too long".into(), |e| e.to_string()));
            }
        }
    };
    let _ = writer.join();
    let out = reader.join().map_err(|_| "its reader failed")?.map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("it failed ({status})"));
    }
    if out.len() as u64 > MAX_OUTPUT {
        return Ok(None);
    }
    let answer: Answer = serde_json::from_slice(&out).map_err(|e| format!("it said nonsense: {e}"))?;
    answer.doc.validate(&simplehtml::Limits::default()).map_err(|e| format!("its tree: {e}"))?;
    let tree = serde_json::to_vec(&answer.doc).map_err(|e| e.to_string())?;
    if tree.len() > MAX_FORMATTED_BYTES {
        return Ok(None);
    }
    serde_json::from_slice(&tree).map(Some).map_err(|e| e.to_string())
}
