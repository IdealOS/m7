//! An article's HTML as a simple HTML tree, made by `zim-worker` in a sandbox.
//!
//! A ZIM archive is a file someone else made, so zimd never parses its HTML
//! itself. `zim-worker`, a separate program, does: it reads the HTML on its
//! standard input and writes the tree, as JSON, to its standard output, in the
//! tightest sandbox (its own user, no network, nowhere to write, capped memory,
//! killed after [`WORKER_TIME`]). What it says back is checked like anything
//! untrusted: it must be a valid tree within the limits.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

/// The most of an article's HTML the worker reads. Wikipedia's longest
/// articles are about 2 MB of HTML; past this, the article is cut short.
pub const MAX_HTML_BYTES: usize = 8 * 1024 * 1024;
/// The most the worker may answer: a tree must fit in a bus message (4 MB).
pub const MAX_OUTPUT_BYTES: usize = 3 * 1024 * 1024;
/// The address space the worker may use.
pub const WORKER_MEMORY: u64 = 512 * 1024 * 1024;
/// How long one article may take.
pub const WORKER_TIME: Duration = Duration::from_secs(10);
/// The Unix user the worker runs as, when zimd runs as root: it owns nothing.
pub const WORKER_USER: u32 = 61_020;

/// What the worker does: `html` as a simple HTML tree, untrusted. Its links
/// are kept as the article wrote them, relative ones too, for zimd to resolve
/// against the article's path when one is followed.
pub fn work(html: &[u8]) -> simplehtml::Doc {
    let html = &html[..html.len().min(MAX_HTML_BYTES)];
    simplehtml::normalize_with(&String::from_utf8_lossy(html), &simplehtml::Limits::default())
}

/// `html` as a tree's JSON, by the worker at `program` (sandboxed unless
/// `sandboxed` is false, as on a Mac), or why not.
pub fn run(program: &Path, html: &[u8], sandboxed: bool) -> Result<Value, String> {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).current_dir("/");
    if sandboxed {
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
    let mut child = cmd.spawn().map_err(|e| format!("couldn't start zim-worker: {e}"))?;
    let mut stdin = child.stdin.take().expect("piped");
    let input = html[..html.len().min(MAX_HTML_BYTES)].to_vec();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let mut stdout = child.stdout.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        (&mut stdout).take(MAX_OUTPUT_BYTES as u64 + 1).read_to_end(&mut out).map(|_| out)
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < WORKER_TIME => std::thread::sleep(Duration::from_millis(2)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("zim-worker took over {} s", WORKER_TIME.as_secs()));
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let _ = writer.join();
    let out = reader.join().map_err(|_| "zim-worker's reader failed")?.map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("zim-worker failed ({status})"));
    }
    if out.len() > MAX_OUTPUT_BYTES {
        return Err("the article is too long to show".into());
    }
    checked(&out)
}

/// The worker's answer, if it's a valid tree.
pub fn checked(out: &[u8]) -> Result<Value, String> {
    let doc: simplehtml::Doc =
        serde_json::from_slice(out).map_err(|e| format!("zim-worker said nonsense: {e}"))?;
    doc.validate(&simplehtml::Limits::default()).map_err(|e| format!("zim-worker's tree: {e}"))?;
    serde_json::to_value(&doc).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_links_are_kept_for_zimd_to_resolve() {
        let doc = work(b"<p><a href='Moon'>the Moon</a> and <a href='../I/x.png'>x</a> <a href='https://example.org/'>out</a></p>");
        assert_eq!(doc.links, ["Moon", "../I/x.png", "https://example.org/"]);
    }

    #[test]
    fn a_tree_is_checked() {
        let doc = work(b"<h1>Moon</h1><p>Earth's satellite.</p>");
        let json = serde_json::to_vec(&doc).unwrap();
        assert!(checked(&json).is_ok());
        assert!(checked(b"{\"nodes\": 7}").is_err());
        assert!(checked(b"not json").is_err());
    }
}
