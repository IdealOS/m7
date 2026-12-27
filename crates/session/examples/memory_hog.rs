//! `memory_hog [MB] [SECS] [QUICK_MB] [MB_PER_SEC]`: take memory the way a page
//! that keeps growing does, to see what the system does when it runs out. It marks
//! itself first to be killed (`oom_score_adj` 1000), takes 8 MB at a time of bytes
//! that don't compress, keeps reading what it already has, and gives up after SECS
//! (default 120) or at MB (default: no limit). The first QUICK_MB come as fast as
//! they can, the rest at MB_PER_SEC (default: all as fast as it can): a slow
//! climb at the edge is what makes a system thrash rather than run out at once.
//! With `HOG_PACKS` set in the environment, its memory packs to about a third in
//! compressed swap, as a page's does. It prints how much it holds each second.
//!
//! On the Pi (2 GB), `HOG_PACKS=1 memory_hog 100000 150 1080 3` with nothing
//! keeping memory in use (`min_ttl_ms` 0) ran 102 s before the kernel stopped it,
//! the last 64 s of that with the system stalling for up to 1.3 s at a time;
//! with `min_ttl_ms` 1000 it was stopped after 34 s and nothing stalled (#1473).

use std::io::Write;
use std::time::{Duration, Instant};

fn main() {
    let mut args = std::env::args().skip(1);
    let most: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(usize::MAX);
    let secs: u64 = args.next().and_then(|a| a.parse().ok()).unwrap_or(120);
    let quick: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(usize::MAX);
    let rate: f64 = args.next().and_then(|a| a.parse().ok()).unwrap_or(f64::MAX);
    let packs = std::env::var_os("HOG_PACKS").is_some();
    let mut slow_since: Option<Instant> = None;
    let _ = std::fs::write("/proc/self/oom_score_adj", "1000");
    let start = Instant::now();
    let mut held: Vec<Vec<u8>> = Vec::new();
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut said = 0;
    let mut sum = 0u64;
    while start.elapsed() < Duration::from_secs(secs) {
        let mb = held.len() * 8;
        let due = if mb < quick {
            true
        } else {
            let since = *slow_since.get_or_insert_with(Instant::now);
            ((mb - quick.min(mb)) as f64) < since.elapsed().as_secs_f64() * rate
        };
        if mb < most && due {
            let mut chunk = vec![0u8; 8 << 20];
            // With HOG_PACKS set, two thirds of each page stay zero, so it packs
            // to about a third in compressed swap, as a page's memory does.
            let step = if packs { 3 } else { 1 };
            for (i, word) in chunk.as_chunks_mut::<8>().0.iter_mut().enumerate() {
                if (i / 512) * 512 + 512 / step <= i {
                    continue;
                }
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                *word = seed.to_le_bytes();
            }
            held.push(chunk);
        }
        // A live page reads what it has: one byte of each 4 KB page.
        for chunk in &held {
            for page in chunk.chunks(4096) {
                sum = sum.wrapping_add(page[0] as u64);
            }
        }
        let now = start.elapsed().as_secs();
        if now != said {
            said = now;
            println!("{now} s: {} MB", held.len() * 8);
            let _ = std::io::stdout().flush();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    println!("gave up at {} MB ({sum})", held.len() * 8);
}
