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

use crate::{Error, Fetched, Request, Response};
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
}

/// net-fetch, at `program`.
pub struct NetFetch {
    pub program: PathBuf,
    pub sandboxed: bool,
}

impl Fetch for NetFetch {
    fn fetch(&self, req: &Request) -> Result<Fetched, Error> {
        run(&self.program, req, self.sandboxed).map_err(|e| {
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

/// Run net-fetch on `req`: the fetch's outcome, or why net-fetch itself failed.
fn run(program: &Path, req: &Request, sandboxed: bool) -> Result<Result<Fetched, Error>, String> {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).current_dir("/");
    if sandboxed {
        use sandbox::{Limit, SYSTEM_PATHS, Sandbox, Spec};
        let mut read_exec: Vec<PathBuf> = SYSTEM_PATHS.iter().map(PathBuf::from).collect();
        read_exec.extend(with_targets(DNS_FILES.iter().map(Path::new)));
        if let Some(dir) = program.parent().filter(|d| !d.as_os_str().is_empty()) {
            read_exec.push(dir.to_owned());
        }
        let spec = Spec {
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
        };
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
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        (&mut stdout).take(max_answer as u64 + 1).read_to_end(&mut out).map(|_| out)
    });
    let started = Instant::now();
    let status = loop {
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
