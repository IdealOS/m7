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

/// `html` as a simple HTML tree (its JSON), or None if there's no worker, it
/// failed, or the tree is too big to keep.
pub fn to_doc(html: &str) -> Option<Value> {
    let program = WORKER.get()?;
    match run(program, html) {
        Ok(doc) => doc,
        Err(e) => {
            log::warn!("maild: html-worker: {e}");
            None
        }
    }
}

fn run(program: &Path, html: &str) -> Result<Option<Value>, String> {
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
        let r = (&mut stdout).take(MAX_DOC_BYTES as u64 + 1).read_to_end(&mut out);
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
    if out.len() > MAX_DOC_BYTES {
        // Too big to keep: the email shows its text.
        return Ok(None);
    }
    checked(&out).map(Some)
}

/// The worker's answer, if it's a valid tree.
fn checked(out: &[u8]) -> Result<Value, String> {
    let doc: simplehtml::Doc = serde_json::from_slice(out).map_err(|e| format!("it said nonsense: {e}"))?;
    doc.validate(&simplehtml::Limits::default()).map_err(|e| format!("its tree: {e}"))?;
    serde_json::to_value(&doc).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_is_checked_before_its_kept() {
        let doc =
            serde_json::to_vec(&simplehtml::normalize("<p>Hi <a href='https://x.example'>there</a></p>"))
                .unwrap();
        let v = checked(&doc).unwrap();
        assert_eq!(v["links"], serde_json::json!(["https://x.example"]));
        assert!(checked(b"{\"version\": 1}").is_err());
        assert!(checked(b"not json").is_err());
    }
}
