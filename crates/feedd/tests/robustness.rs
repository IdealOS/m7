//! A short, deterministic fuzz of the feed worker that runs with every
//! `cargo test` (#340): each seed in `fuzz/seeds/` cut, spliced and with
//! bytes changed, a few thousand ways. The worker must answer or refuse
//! without panicking, and its answer must pass feedd's own checks. The long
//! runs are `cargo fuzz` (`fuzz/run.sh`), nightly.

use std::path::Path;

/// A small, seeded generator, so every run tries the same inputs.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        if n == 0 { 0 } else { (self.next() % n as u64) as usize }
    }
}

/// Pieces that make parsers take unusual paths.
const TOKENS: &[&[u8]] = &[
    b"<",
    b">",
    b"</",
    b"/>",
    b"&",
    b"&amp;",
    b"&#x0;",
    b"&#99999999;",
    b"<![CDATA[",
    b"]]>",
    b"<!--",
    b"-->",
    b"<item>",
    b"</item>",
    b"<entry>",
    b"<channel>",
    b"<outline xmlUrl=\"https://a.example/\">",
    b"<opml>",
    b"<rss>",
    b"<feed xmlns=\"http://www.w3.org/2005/Atom\">",
    b"{",
    b"}",
    b"[",
    b"]",
    b"\"",
    b"\\u0000",
    b"\0",
    b"\xff\xfe",
    b"\xef\xbb\xbf",
    b"\xc3",
    b"<p>",
    b"<table><tr><td colspan=999999>",
    b"<img src=",
    b"srcset=\"",
    b"<script>",
    b"<svg>",
    b"<math>",
    b"<a href=\"javascript:",
    b"<base href=\"file:///\">",
];

fn mutate(rng: &mut Rng, seed: &[u8], others: &[Vec<u8>]) -> Vec<u8> {
    let mut v = seed.to_vec();
    for _ in 0..1 + rng.below(8) {
        let at = rng.below(v.len() + 1);
        match rng.below(7) {
            0 => v.truncate(at),
            1 if !v.is_empty() => {
                let i = rng.below(v.len());
                v[i] = rng.next() as u8;
            }
            2 => {
                let t = TOKENS[rng.below(TOKENS.len())];
                v.splice(at..at, t.iter().copied());
            }
            3 if at < v.len() => {
                let end = (at + rng.below(64)).min(v.len());
                v.drain(at..end);
            }
            4 => {
                // Another seed's middle, spliced in.
                let o = &others[rng.below(others.len())];
                let s = rng.below(o.len());
                let e = (s + rng.below(256)).min(o.len());
                v.splice(at..at, o[s..e].iter().copied());
            }
            5 => {
                // A piece repeated, for nesting and length.
                let t = TOKENS[rng.below(TOKENS.len())];
                let n = 1 + rng.below(200);
                let rep: Vec<u8> = t.iter().copied().cycle().take(t.len() * n).collect();
                v.splice(at..at, rep);
            }
            _ => {}
        }
    }
    v
}

fn seeds(dir: &str) -> Vec<Vec<u8>> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fuzz/seeds").join(dir);
    let mut out: Vec<Vec<u8>> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| std::fs::read(e.unwrap().path()).unwrap())
        .collect();
    out.sort();
    assert!(!out.is_empty());
    out
}

fn check(url: &str, input: &[u8]) {
    if let Ok(p) = feedd::worker::work(url, input) {
        let json = serde_json::to_vec(&feedd::worker::Answer::Ok(p)).unwrap();
        feedd::worker::checked(&json).expect("the worker's own answer passes feedd's checks");
    }
}

fn shake(dir: &str, url: &str, runs: usize) {
    let all = seeds(dir);
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for seed in &all {
        check(url, seed);
    }
    for i in 0..runs {
        let seed = &all[i % all.len()];
        let input = mutate(&mut rng, seed, &all);
        let r = std::panic::catch_unwind(|| check(url, &input));
        if r.is_err() {
            let path = std::env::temp_dir().join(format!("feedd-robustness-{dir}-{i}"));
            std::fs::write(&path, &input).unwrap();
            panic!("the worker panicked on input {i}, kept at {}", path.display());
        }
    }
}

#[test]
fn the_worker_survives_mangled_feeds() {
    shake("feed", "https://feed.example/blog/feed.xml", 20_000);
}

#[test]
fn reader_mode_survives_mangled_pages() {
    let url = format!("{}https://feed.example/2026/12/post.html", feedd::worker::ARTICLE);
    shake("article", &url, 3000);
}
