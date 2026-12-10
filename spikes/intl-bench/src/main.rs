//! Times and weighs app-host running a bundle, for the Intl spike.
//!
//! ```text
//! intl-bench time APP_HOST BUNDLE RUNS          wall time from exec to exit
//! intl-bench mem  APP_HOST BUNDLE WAIT_MS RUNS  Rss and Pss (/proc/PID/smaps_rollup)
//!                                               WAIT_MS after exec, then kill it
//! ```
//!
//! Each prints the median, min and max over RUNS, then the bundle's own
//! `intl-bench:` log lines from the last run (the per-call timings it measures
//! itself). Run on the device, as root, with the session running: app-host
//! `--bundle` connects to the session's bus like any app run by hand.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let usage = "usage: intl-bench time APP_HOST BUNDLE RUNS | mem APP_HOST BUNDLE WAIT_MS RUNS";
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["time", bin, bundle, runs] => time(bin, bundle, runs.parse().expect(usage)),
        ["mem", bin, bundle, wait, runs] => {
            mem(bin, bundle, wait.parse().expect(usage), runs.parse().expect(usage))
        }
        _ => {
            eprintln!("{usage}");
            std::process::exit(2);
        }
    }
}

fn spawn(bin: &str, bundle: &str) -> std::process::Child {
    Command::new(bin)
        .args(["--bundle", bundle])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start app-host")
}

fn time(bin: &str, bundle: &str, runs: usize) {
    let mut ms = Vec::new();
    let mut log = String::new();
    for _ in 0..runs {
        let start = Instant::now();
        let mut child = spawn(bin, bundle);
        log.clear();
        child.stderr.take().unwrap().read_to_string(&mut log).unwrap();
        let status = child.wait().unwrap();
        ms.push(start.elapsed().as_secs_f64() * 1000.0);
        assert!(status.success(), "{bundle} failed: {log}");
    }
    report("wall ms", &mut ms);
    bundle_lines(&log);
}

fn mem(bin: &str, bundle: &str, wait_ms: u64, runs: usize) {
    let (mut rss, mut pss) = (Vec::new(), Vec::new());
    let mut log = String::new();
    for _ in 0..runs {
        let mut child = spawn(bin, bundle);
        std::thread::sleep(Duration::from_millis(wait_ms));
        let rollup =
            std::fs::read_to_string(format!("/proc/{}/smaps_rollup", child.id())).expect("smaps_rollup");
        let field = |name: &str| -> f64 {
            rollup
                .lines()
                .find(|l| l.starts_with(name))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse().ok())
                .unwrap_or(f64::NAN)
        };
        rss.push(field("Rss:"));
        pss.push(field("Pss:"));
        let _ = child.kill();
        log.clear();
        let _ = child.stderr.take().unwrap().read_to_string(&mut log);
        let _ = child.wait();
    }
    report("Rss kB", &mut rss);
    report("Pss kB", &mut pss);
    bundle_lines(&log);
}

fn report(what: &str, v: &mut [f64]) {
    v.sort_by(f64::total_cmp);
    let median = if v.len() % 2 == 1 { v[v.len() / 2] } else { (v[v.len() / 2 - 1] + v[v.len() / 2]) / 2.0 };
    println!("{what}: median {median:.1}  min {:.1}  max {:.1}  (n={})", v[0], v[v.len() - 1], v.len());
}

fn bundle_lines(log: &str) {
    for line in log.lines().filter(|l| l.contains("intl-bench:")) {
        println!("  {}", line.split_once("intl-bench:").map_or(line, |(_, r)| r.trim()));
    }
}
