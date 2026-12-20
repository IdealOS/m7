//! Reader mode on anything a server could send as an item's page.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let url = format!("{}https://feed.example/2026/12/post.html", feedd::worker::ARTICLE);
    if let Ok(p) = feedd::worker::work(&url, data) {
        let json = serde_json::to_vec(&feedd::worker::Answer::Ok(p)).expect("an answer serializes");
        feedd::worker::checked(&json).expect("the worker's own answer passes feedd's checks");
    }
});
