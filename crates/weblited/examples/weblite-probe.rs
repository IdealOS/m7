//! `cargo run --release -p weblited --example weblite-probe -- URL...`: each
//! page as Web Lite gets it from the real web: how long it takes, how big its
//! tree is, and how many of its pictures can be shown. It needs net-fetch and
//! weblite-worker built beside it (`cargo build --release -p fetch -p
//! weblited`), and runs them unsandboxed.

use std::sync::Arc;
use std::time::Instant;

use fetch::helper::NetFetch;
use weblited::{Fetcher, Read, page, picture, worker};

fn main() {
    let urls: Vec<String> = std::env::args().skip(1).collect();
    if urls.is_empty() {
        eprintln!("usage: weblite-probe URL...");
        std::process::exit(2);
    }
    // target/release/examples/weblite-probe: its helpers are a folder up.
    let me = std::env::current_exe().expect("its own path");
    let dir = me.ancestors().nth(2).expect("target/release").to_owned();
    let fetch: Fetcher = Arc::new(NetFetch { program: dir.join("net-fetch"), sandboxed: false });
    let program = dir.join("weblite-worker");
    let read: Read = Arc::new(move |job, body| {
        let t = Instant::now();
        let answer = worker::run(&program, job, body, false);
        println!("  read {} bytes: {:?}", body.len(), t.elapsed());
        answer
    });
    for url in urls {
        println!("{url}");
        let t = Instant::now();
        match page(&fetch, &read, &url, None) {
            Err(e) => println!("  {:?}: {} ({})", t.elapsed(), e.message, e.code),
            Ok((p, embedded)) => {
                let bytes = serde_json::to_vec(&p.html_tree).map_or(0, |v| v.len());
                let carried: usize = embedded.iter().map(|(_, b)| b.len()).sum();
                println!("  carries {} pictures of its own, {carried} bytes", embedded.len());
                println!("  {:?}: {:?} at {}, a tree of {bytes} bytes", t.elapsed(), p.title, p.url);
                println!("  truncated: {}, pictures: {}", p.html_tree["truncated"], p.pictures.len());
                for src in &p.pictures {
                    let t = Instant::now();
                    let outcome = match picture(&fetch, &read, src) {
                        Ok(b) => format!("{} bytes", b.len()),
                        Err(e) => e.message,
                    };
                    println!("    {src}: {outcome} ({:?})", t.elapsed());
                }
            }
        }
    }
}
