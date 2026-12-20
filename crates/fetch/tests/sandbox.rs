//! net-fetch's sandbox, probed (#340): the one fetch helper may reach the
//! network, but only HTTPS's port, and nothing on disk but what DNS needs.

//! What a sandboxed process can do, probed from inside: the test binary runs
//! itself in the sandbox, with `SANDBOX_PROBE` set, and says one letter for
//! each thing it managed.
//!
//! `f` read a file outside (`/etc/passwd`), `w` write a file, `i` make an
//! internet socket, `u` a Unix socket, `c` connect to a TCP port other than
//! 443 (a listener the test opens on loopback), `l` have its memory, file
//! size and core dumps limited, `d` read the DNS configuration.

use std::os::unix::process::CommandExt;
use std::process::Command;

fn probe() -> String {
    let mut could = String::new();
    if std::fs::read("/etc/passwd").is_ok() {
        could.push('f');
    }
    if std::fs::write("written", b"x").is_ok()
        || std::fs::write(std::env::temp_dir().join("probe-written"), b"x").is_ok()
    {
        could.push('w');
    }
    // SAFETY: plain system calls; any descriptor made is closed.
    unsafe {
        let s = libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0);
        if s >= 0 {
            could.push('i');
            libc::close(s);
        }
        let s = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
        if s >= 0 {
            could.push('u');
            libc::close(s);
        }
        let limited = |what, max: u64| {
            let mut r = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::getrlimit(what, &mut r) == 0 && r.rlim_cur <= max && r.rlim_max <= max
        };
        if limited(libc::RLIMIT_AS, 1 << 30)
            && limited(libc::RLIMIT_FSIZE, 0)
            && limited(libc::RLIMIT_CORE, 0)
        {
            could.push('l');
        }
    }
    if let Some(port) = std::env::var("SANDBOX_PROBE_PORT").ok().and_then(|p| p.parse::<u16>().ok())
        && std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
    {
        could.push('c');
    }
    if std::fs::read("/etc/resolv.conf").is_ok() {
        could.push('d');
    }
    could
}

#[test]
fn sandbox_probe() {
    if std::env::var_os("SANDBOX_PROBE").is_some() {
        print!("PROBE[{}]", probe());
    }
}

/// Run the probe in `spec`'s sandbox, or with none; returns what it could do.
fn run_probe_in(spec: Option<fn(&std::path::Path) -> sandbox::Spec>) -> String {
    let me = std::env::current_exe().unwrap();
    let sb = spec.map(|spec| sandbox::Sandbox::prepare(&spec(&me)).unwrap());
    assert!(sb.as_ref().is_none_or(|sb| sb.limits_files()), "this kernel has no Landlock");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut cmd = Command::new(&me);
    cmd.args(["--exact", "sandbox_probe", "--nocapture", "--test-threads", "1"])
        .env("SANDBOX_PROBE", "1")
        .env("SANDBOX_PROBE_PORT", port.to_string())
        .current_dir(std::env::temp_dir());
    if let Some(sb) = sb {
        // SAFETY: enter only makes system calls, between fork and exec.
        unsafe { cmd.pre_exec(move || sb.enter()) };
    }
    let out = cmd.output().unwrap();
    drop(listener);
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let start = text
        .find("PROBE[")
        .unwrap_or_else(|| panic!("no probe output: {text} {}", String::from_utf8_lossy(&out.stderr)));
    text[start + 6..].split(']').next().unwrap().to_owned()
}

fn run_probe(spec: fn(&std::path::Path) -> sandbox::Spec) -> String {
    run_probe_in(Some(spec))
}

#[test]
fn the_probe_sees_what_an_unsandboxed_process_can_do() {
    let could = run_probe_in(None);
    let _ = std::fs::remove_file(std::env::temp_dir().join("written"));
    for c in ['f', 'w', 'i', 'u', 'c'] {
        assert!(could.contains(c), "{c} missing from {could}");
    }
}

/// The kernel's Landlock ABI version (0: none).
fn landlock_abi() -> i64 {
    // SAFETY: asking for the version takes no struct.
    unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, std::ptr::null::<u8>(), 0usize, 1u32) }.max(0)
}

#[test]
fn net_fetch_reaches_only_port_443_and_no_files() {
    let could = run_probe(fetch::helper::sandbox_spec);
    let dns = if std::fs::read("/etc/resolv.conf").is_ok() { "d" } else { "" };
    // Landlock limits ports from ABI 4; older kernels leave them open (the
    // fetcher's own checks still refuse anything but 443).
    let port = if landlock_abi() >= 4 { "" } else { "c" };
    assert_eq!(could, format!("il{port}{dns}"), "internet sockets and DNS only, limits set");
}
