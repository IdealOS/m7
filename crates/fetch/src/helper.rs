//! Fetching through `net-fetch`, a separate program in a sandbox of its own:
//! its own user, nothing to write, nothing to read but programs, libraries and
//! what DNS needs, and TCP to port 443 only. The fetching rules themselves
//! (HTTPS only, public addresses only, each redirect checked, time and size
//! capped) are this crate's, which net-fetch runs. A service (feedd, maild)
//! finds net-fetch beside its own program and fetches with [`NetFetch`].

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::{Error, Fetched, Progress, Request, Response};
use serde::Deserialize;

/// How long a fetch may take, all told: net-fetch's own deadline is 30 s.
pub const FETCH_TIME: Duration = Duration::from_secs(40);
/// The most net-fetch may answer: its line, then the body (at most 8 MB).
pub const MAX_ANSWER: usize = 9 * 1024 * 1024;

/// How long a fetch of `req` may take, and the most net-fetch may answer:
/// more of each for one that asked for a bigger body.
fn limits(req: &Request) -> (Duration, usize) {
    match req.max_body.filter(|&m| m > crate::MAX_BODY) {
        Some(m) => {
            (crate::BIG_DEADLINE + Duration::from_secs(10), m.min(crate::MAX_ASKED_BODY) + 1024 * 1024)
        }
        None => (FETCH_TIME, MAX_ANSWER),
    }
}
/// The address space net-fetch may use.
pub const FETCH_MEMORY: u64 = 256 * 1024 * 1024;
/// The Unix user net-fetch runs as, when its service runs as root.
pub const FETCH_USER: u32 = 61_011;
/// What DNS reads, besides the system's libraries.
const DNS_FILES: &[&str] = &[
    "/etc/resolv.conf",
    "/etc/hosts",
    "/etc/nsswitch.conf",
    "/etc/host.conf",
    "/etc/gai.conf",
    "/etc/services",
];

/// `paths`, and where each that's a symlink leads: the sandbox shows a link
/// as a link, so its target must be readable too (on the device
/// /etc/resolv.conf links to NetworkManager's copy under /run).
fn with_targets<'a>(paths: impl Iterator<Item = &'a Path>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in paths {
        out.push(p.to_owned());
        if p.is_symlink()
            && let Ok(real) = std::fs::canonicalize(p)
            && !out.contains(&real)
        {
            out.push(real);
        }
    }
    out
}

/// Something that fetches: net-fetch, or a pretend one in tests.
pub trait Fetch {
    fn fetch(&self, req: &Request) -> Result<Fetched, Error>;

    /// [`Fetch::fetch`], telling `progress` how the body's coming as it
    /// comes, where the fetcher can.
    fn fetch_with_progress(
        &self,
        req: &Request,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<Fetched, Error> {
        let _ = progress;
        self.fetch(req)
    }
}

/// net-fetch, at `program`.
pub struct NetFetch {
    pub program: PathBuf,
    pub sandboxed: bool,
}

impl Fetch for NetFetch {
    fn fetch(&self, req: &Request) -> Result<Fetched, Error> {
        self.fetch_with_progress(req, &mut |_| {})
    }

    fn fetch_with_progress(
        &self,
        req: &Request,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<Fetched, Error> {
        run(&self.program, req, self.sandboxed, progress).map_err(|e| {
            log::warn!("net-fetch: {e}");
            Error::Connect(e)
        })?
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Line {
    Ok {
        #[serde(flatten)]
        response: Response,
        length: usize,
    },
    NotModified(serde::de::IgnoredAny),
    Error(Error),
}

/// The sandbox net-fetch at `program` runs in: the network, but TCP to port
/// 443 only (Landlock ABI 4+), nowhere to write, only the system's programs
/// and libraries and the DNS files to read, its own user (when started by
/// root), and capped memory. `tests/sandbox.rs` probes it.
pub fn sandbox_spec(program: &Path) -> sandbox::Spec {
    use sandbox::{Limit, SYSTEM_PATHS, Spec};
    let mut read_exec: Vec<PathBuf> = SYSTEM_PATHS.iter().map(PathBuf::from).collect();
    read_exec.extend(with_targets(DNS_FILES.iter().map(Path::new)));
    if let Some(dir) = program.parent().filter(|d| !d.as_os_str().is_empty()) {
        read_exec.push(dir.to_owned());
    }
    Spec {
        network: true,
        runtime_dir: None,
        read_exec,
        user: Some(FETCH_USER),
        limits: vec![
            (Limit::Memory, FETCH_MEMORY),
            (Limit::FileSize, 0),
            (Limit::OpenFiles, 32),
            (Limit::CoreSize, 0),
        ],
        // HTTPS only: Landlock lets it connect to port 443 and nothing else.
        connect_ports: vec![443],
    }
}

/// Run net-fetch on `req`: the fetch's outcome, or why net-fetch itself failed.
fn run(
    program: &Path,
    req: &Request,
    sandboxed: bool,
    progress: &mut dyn FnMut(Progress),
) -> Result<Result<Fetched, Error>, String> {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).current_dir("/");
    if sandboxed {
        use sandbox::Sandbox;
        let spec = sandbox_spec(program);
        let sb = Sandbox::prepare(&spec).map_err(|e| e.to_string())?;
        use std::os::unix::process::CommandExt;
        // SAFETY: enter only makes system calls, between fork and exec.
        unsafe { cmd.pre_exec(move || sb.enter()) };
    }
    let mut child = cmd.spawn().map_err(|e| format!("couldn't start it: {e}"))?;
    let mut stdin = child.stdin.take().expect("piped");
    let input = serde_json::to_vec(req).map_err(|e| e.to_string())?;
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let (fetch_time, max_answer) = limits(req);
    let mut stdout = child.stdout.take().expect("piped");
    let (told, heard) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || read_answer(&mut stdout, max_answer, &told));
    let started = Instant::now();
    let status = loop {
        while let Ok(p) = heard.try_recv() {
            progress(p);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < fetch_time => std::thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(Err(Error::Timeout));
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let _ = writer.join();
    let out = reader.join().map_err(|_| "its reader failed")?.map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("it failed ({status})"));
    }
    if out.len() > max_answer {
        return Ok(Err(Error::TooBig));
    }
    answer(&out)
}

/// net-fetch's output, up to `max` bytes past its progress lines (one more if
/// there's more), each progress line sent on `told` as it comes and left out.
fn read_answer(
    r: &mut impl Read,
    max: usize,
    told: &std::sync::mpsc::Sender<Progress>,
) -> std::io::Result<Vec<u8>> {
    #[derive(Deserialize)]
    struct Told {
        progress: Progress,
    }
    let mut out = Vec::new();
    let mut lines_done = false;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            return Ok(out);
        }
        out.extend_from_slice(&buf[..n]);
        // Progress lines come first, each whole: peel them off.
        while !lines_done && let Some(end) = out.iter().position(|&b| b == b'\n') {
            match serde_json::from_slice::<Told>(&out[..end]) {
                Ok(t) => {
                    let _ = told.send(t.progress);
                    out.drain(..=end);
                }
                Err(_) => lines_done = true,
            }
        }
        if !lines_done && out.len() > MAX_PROGRESS_LINE {
            lines_done = true;
        }
        if out.len() > max {
            return Ok(out);
        }
    }
}

/// The longest a progress line may be.
const MAX_PROGRESS_LINE: usize = 256;

/// net-fetch's answer: a JSON line, then the body.
fn answer(out: &[u8]) -> Result<Result<Fetched, Error>, String> {
    let end = out.iter().position(|&b| b == b'\n').ok_or("it answered no line")?;
    let line: Line = serde_json::from_slice(&out[..end]).map_err(|e| format!("it said nonsense: {e}"))?;
    let body = &out[end + 1..];
    Ok(match line {
        Line::Ok { mut response, length } => {
            if length != body.len() {
                return Err(format!("it said {length} bytes and sent {}", body.len()));
            }
            response.body = body.to_vec();
            Ok(Fetched::Ok(response))
        }
        Line::NotModified(_) => Ok(Fetched::NotModified),
        Line::Error(e) => Err(e),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_lines_are_told_and_left_out_of_the_answer() {
        let out = b"{\"progress\":{\"done\":10,\"total\":20}}\n{\"progress\":{\"done\":20,\"total\":20}}\n\
            {\"ok\":{\"status\":200,\"url\":\"https://a.example/\",\"length\":3}}\nabc";
        let (told, heard) = std::sync::mpsc::channel();
        // Read a few bytes at a time, so lines arrive in pieces.
        struct Drip<'a>(&'a [u8]);
        impl Read for Drip<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = self.0.len().min(7).min(buf.len());
                buf[..n].copy_from_slice(&self.0[..n]);
                self.0 = &self.0[n..];
                Ok(n)
            }
        }
        let answer_bytes = read_answer(&mut Drip(out), MAX_ANSWER, &told).unwrap();
        let heard: Vec<Progress> = heard.try_iter().collect();
        assert_eq!(heard, [Progress::bytes(10, Some(20)), Progress::bytes(20, Some(20))]);
        match answer(&answer_bytes).unwrap() {
            Ok(Fetched::Ok(r)) => assert_eq!(r.body, b"abc"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_dns_file_that_is_a_link_brings_its_target() {
        let dir = std::env::temp_dir().join(format!("fetch-links-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("run")).unwrap();
        let real = dir.join("run/resolv.conf");
        std::fs::write(&real, "nameserver 192.0.2.1\n").unwrap();
        let link = dir.join("resolv.conf");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink("run/resolv.conf", &link).unwrap();
        let plain = dir.join("hosts");
        std::fs::write(&plain, "").unwrap();
        let got = with_targets([link.as_path(), plain.as_path()].into_iter());
        assert_eq!(got, [link.clone(), std::fs::canonicalize(&real).unwrap(), plain.clone()]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn net_fetchs_answers_are_read() {
        let ok = b"{\"ok\":{\"status\":200,\"url\":\"https://a.example/\",\"etag\":\"x\",\"moved\":false,\"length\":5}}\n<rss>";
        match answer(ok).unwrap() {
            Ok(Fetched::Ok(r)) => {
                assert_eq!((r.status, r.etag.as_deref(), r.body.as_slice()), (200, Some("x"), &b"<rss>"[..]))
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(answer(b"{\"notModified\":true}\n").unwrap(), Ok(Fetched::NotModified));
        assert_eq!(answer(b"{\"error\":{\"kind\":\"timeout\"}}\n").unwrap(), Err(Error::Timeout));
        assert_eq!(
            answer(b"{\"error\":{\"kind\":\"forbidden\",\"detail\":\"x is 10.0.0.1\"}}\n").unwrap(),
            Err(Error::Forbidden("x is 10.0.0.1".into()))
        );
        assert!(answer(b"{\"ok\":{\"status\":200,\"url\":\"u\",\"length\":9}}\nshort").is_err());
        assert!(answer(b"no line").is_err());
    }
}
