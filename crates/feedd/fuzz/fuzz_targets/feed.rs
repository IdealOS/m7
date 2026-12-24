//! The feed worker on anything a server could send as a feed: it must answer
//! (or refuse) without crashing, and what it answers must pass feedd's checks.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(p) = feedd::worker::work("https://feed.example/blog/feed.xml", data) {
        let json = serde_json::to_vec(&feedd::worker::Answer::Ok(p)).expect("an answer serializes");
        feedd::worker::checked(&json).expect("the worker's own answer passes feedd's checks");
    }
});
