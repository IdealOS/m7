//! A small loopback web server that takes Range requests, for the tests that
//! read videos over HTTP.
#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Serve `data` on a loopback port, with ranges: its URL.
pub fn serve(data: Vec<u8>) -> String {
    serve_with(data, None).0
}

/// What's late of a film: from this byte on, connections are closed until it's `here`,
/// as on a network that comes and goes.
#[derive(Clone)]
pub struct Late {
    pub from: usize,
    pub here: Arc<AtomicBool>,
}

/// As [`serve`], with some of it `late`. Its URL, and how many requests it's had.
pub fn serve_with(data: Vec<u8>, late: Option<Late>) -> (String, Arc<AtomicUsize>) {
    let requests = Arc::new(AtomicUsize::new(0));
    let asked = requests.clone();
    let data = Arc::new(data);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/Videos/1/stream?static=true&api_key=secret", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            asked.fetch_add(1, Ordering::SeqCst);
            let (data, late) = (data.clone(), late.clone());
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut from = None;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let line = line.trim_end();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(r) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        from = r.split('-').next().and_then(|f| f.parse::<usize>().ok());
                    }
                }
                let start = from.unwrap_or(0).min(data.len());
                let mut body = &data[start..];
                let head = match from {
                    Some(_) => format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{}/{}\r\nConnection: close\r\n\r\n",
                        body.len(),
                        data.len() - 1,
                        data.len()
                    ),
                    None => format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    ),
                };
                if stream.write_all(head.as_bytes()).is_err() {
                    return;
                }
                // The file's tail isn't late: see `film_with_a_gap`.
                if let Some(late) = late.filter(|l| !l.here.load(Ordering::SeqCst))
                    && start < late.from + GAP as usize
                {
                    body = &body[..late.from.saturating_sub(start)];
                }
                let _ = stream.write_all(body);
            });
        }
    });
    (url, requests)
}

const GAP: u32 = 512 * 1024;

/// `testdata/clip-long.mp4` with a gap put in it before its 101st frame (a keyframe), and
/// the film from the middle of that on, as what's [`Late`]: what's before comes quickly,
/// however much is read at a time. The gap is small enough to be read through, rather
/// than asked past with another request.
///
/// With `tail`, there's a long empty box after it: a reader that looks at a file's end
/// for tags (symphonia does if it's built to read them, as for all of the workspace)
/// asks for that apart, and doesn't wait for the late part.
pub fn film_with_a_gap(tail: bool) -> (Vec<u8>, Late) {
    /// Where that frame is. The clip was made with `ffmpeg -f lavfi -i
    /// testsrc2=size=128x72:rate=30:duration=4 -f lavfi -i sine=duration=4 -c:v libx264
    /// -crf 40 -bf 0 -g 10 -c:a aac -b:a 32k -movflags +faststart`.
    const AT: u32 = 36890;
    let clip = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/clip-long.mp4");
    let mut film = std::fs::read(clip).unwrap();
    let word = |film: &[u8], i: usize| u32::from_be_bytes(film[i..i + 4].try_into().unwrap());
    let boxes = |name: &[u8]| -> Vec<usize> {
        film.windows(4).enumerate().filter(|(_, w)| *w == name).map(|(i, _)| i).collect()
    };
    // The chunks' places in the file, and the size of the box they're in.
    let mut later: Vec<usize> = boxes(b"mdat").iter().map(|i| i - 4).collect();
    for table in boxes(b"stco") {
        let chunks = (0..word(&film, table + 8) as usize).map(|n| table + 12 + 4 * n);
        later.extend(chunks.filter(|i| word(&film, *i) >= AT));
    }
    for i in later {
        let moved = word(&film, i) + GAP;
        film[i..i + 4].copy_from_slice(&moved.to_be_bytes());
    }
    film.splice(AT as usize..AT as usize, vec![0; GAP as usize]);
    if tail {
        const TAIL: u32 = 3 * 1024 * 1024;
        film.extend(TAIL.to_be_bytes());
        film.extend(b"free");
        film.resize(film.len() + TAIL as usize - 8, 0);
    }
    (film, Late { from: (AT + GAP / 2) as usize, here: Arc::default() })
}
