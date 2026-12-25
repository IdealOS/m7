//! HttpFile against a small server on a loopback port that takes Range
//! requests: reading straight through, seeking about, a connection dropped part
//! way, and a server that can't read from the middle.

use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use httpfile::{Config, HttpFile, Served, WAIT_TOLD, Waiting};

/// What the server does.
#[derive(Clone, Copy)]
struct Behaviour {
    ranges: bool,
    /// Close the first this many connections after sending this many bytes of body.
    drop_after: Option<(usize, usize)>,
    /// On the first connection, go quiet this long after this many bytes of body.
    pause: Option<(usize, Duration)>,
}

/// Serve `data` on a loopback port: its URL, and how many requests it's had.
fn serve(data: Arc<Vec<u8>>, how: Behaviour) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/file.mp4?api_key=secret", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let c = count.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let n = c.fetch_add(1, Ordering::SeqCst);
            let data = data.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut range: Option<u64> = None;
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
                        range = r.trim_end_matches('-').parse().ok();
                    }
                }
                let (status, from) = match range {
                    Some(f) if how.ranges => ("206 Partial Content", f as usize),
                    _ => ("200 OK", 0),
                };
                let body = &data[from.min(data.len())..];
                let mut head =
                    format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
                if status.starts_with("206") {
                    head.push_str(&format!(
                        "Content-Range: bytes {from}-{}/{}\r\n",
                        data.len() - 1,
                        data.len()
                    ));
                }
                head.push_str("\r\n");
                if stream.write_all(head.as_bytes()).is_err() {
                    return;
                }
                let body = match how.drop_after {
                    Some((conns, bytes)) if n < conns => &body[..bytes.min(body.len())],
                    _ => body,
                };
                let mut sent = 0;
                for part in body.chunks(8192) {
                    if let Some((after, quiet)) = how.pause
                        && n == 0
                        && sent < after
                        && sent + part.len() >= after
                    {
                        std::thread::sleep(quiet);
                    }
                    if stream.write_all(part).is_err() {
                        return;
                    }
                    sent += part.len();
                }
            });
        }
    });
    (url, count)
}

fn data(len: usize) -> Arc<Vec<u8>> {
    Arc::new((0..len).map(|i| (i * 7 + i / 251) as u8).collect())
}

const FAST: Config = Config {
    connect: Duration::from_secs(5),
    reconnect: Duration::from_secs(5),
    stall: Duration::from_secs(5),
    retries: 3,
};

#[test]
fn it_reads_straight_through() {
    let d = data(3_000_000);
    let (url, _) = serve(d.clone(), Behaviour { ranges: true, drop_after: None, pause: None });
    let mut f = HttpFile::open_with(&url, FAST).unwrap();
    assert_eq!(f.len(), 3_000_000);
    let mut all = Vec::new();
    f.read_to_end(&mut all).unwrap();
    assert!(all == *d, "the same bytes");
}

#[test]
fn it_seeks_about() {
    let d = data(40_000_000);
    let (url, count) = serve(d.clone(), Behaviour { ranges: true, drop_after: None, pause: None });
    let mut f = HttpFile::open_with(&url, FAST).unwrap();
    let mut buf = vec![0u8; 5000];
    // The end (a demuxer looking for an index), the top, far in, a little skip, a step back.
    for at in [39_990_000u64, 0, 25_000_000, 25_400_000, 25_100_000, 10] {
        f.seek(SeekFrom::Start(at)).unwrap();
        f.read_exact(&mut buf).unwrap();
        assert!(buf[..] == d[at as usize..at as usize + 5000], "at {at}");
    }
    f.seek(SeekFrom::End(-3)).unwrap();
    let mut tail = Vec::new();
    f.read_to_end(&mut tail).unwrap();
    assert_eq!(tail, d[d.len() - 3..]);
    // The little skip and the step back were served from what was held.
    assert!(count.load(Ordering::SeqCst) <= 6, "{} requests", count.load(Ordering::SeqCst));
}

#[test]
fn a_dropped_connection_is_opened_again() {
    let d = data(2_000_000);
    let (url, count) =
        serve(d.clone(), Behaviour { ranges: true, drop_after: Some((2, 300_000)), pause: None });
    let mut f = HttpFile::open_with(&url, FAST).unwrap();
    let mut all = Vec::new();
    f.read_to_end(&mut all).unwrap();
    assert!(all == *d, "the same bytes, across three connections");
    assert!(count.load(Ordering::SeqCst) >= 3);
}

#[test]
fn a_read_kept_waiting_is_told_and_so_is_its_end() {
    let d = data(2_000_000);
    let quiet = Duration::from_millis(1200);
    let (url, _) =
        serve(d.clone(), Behaviour { ranges: true, drop_after: None, pause: Some((1_000_000, quiet)) });
    let waiting = Waiting::default();
    let (tx, told) = std::sync::mpsc::channel();
    waiting.on_change(move |w| _ = tx.send((w, Instant::now())));
    let mut f = HttpFile::open_with(&url, FAST).unwrap().watched_by(waiting.clone());
    let t = Instant::now();
    let mut all = Vec::new();
    f.read_to_end(&mut all).unwrap();
    assert!(all == *d, "the same bytes, after the pause");
    let told: Vec<_> = told.try_iter().collect();
    assert_eq!(told.iter().map(|&(w, _)| w).collect::<Vec<_>>(), [true, false], "waiting, then not");
    let (began, ended) = (told[0].1 - t, told[1].1 - t);
    assert!(began >= WAIT_TOLD && began < quiet, "told once it had waited a while: {began:?}");
    assert!(ended >= quiet - Duration::from_millis(100), "and not until bytes came: {ended:?}");
    assert!(!waiting.is_waiting());
}

#[test]
fn a_quick_server_is_never_said_to_keep_reads_waiting() {
    let d = data(3_000_000);
    let (url, _) = serve(d.clone(), Behaviour { ranges: true, drop_after: None, pause: None });
    let waiting = Waiting::default();
    let (tx, told) = std::sync::mpsc::channel();
    waiting.on_change(move |w| _ = tx.send(w));
    let mut f = HttpFile::open_with(&url, FAST).unwrap().watched_by(waiting);
    let mut buf = vec![0u8; 5000];
    for at in [2_990_000u64, 0, 1_500_000] {
        f.seek(SeekFrom::Start(at)).unwrap();
        f.read_exact(&mut buf).unwrap();
    }
    assert_eq!(told.try_recv().ok(), None);
}

#[test]
fn a_server_without_ranges_reads_only_from_the_top() {
    let d = data(4_000_000);
    // The server holds back part way, so the seek is past what's been read.
    let pause = Some((1_000_000, Duration::from_secs(2)));
    let (url, _) = serve(d.clone(), Behaviour { ranges: false, drop_after: None, pause });
    let mut f = HttpFile::open_with(&url, FAST).unwrap();
    let mut head = vec![0u8; 1000];
    f.read_exact(&mut head).unwrap();
    assert_eq!(head, d[..1000]);
    f.seek(SeekFrom::Start(3_900_000)).unwrap();
    let e = f.read(&mut head).unwrap_err();
    assert!(e.to_string().contains("no Range support"), "{e}");
    assert!(!e.to_string().contains("secret"), "the token isn't in messages");
}

/// Read `n` bytes at `at`, and check them against `d`.
fn check(f: &mut (impl Read + Seek), d: &[u8], at: usize, n: usize) {
    let mut buf = vec![0u8; n];
    f.seek(SeekFrom::Start(at as u64)).unwrap();
    f.read_exact(&mut buf).unwrap();
    assert!(buf[..] == d[at..at + n], "at {at}");
}

#[test]
fn two_readers_of_a_file_download_it_once() {
    let d = data(20_000_000);
    let (url, count) = serve(d.clone(), Behaviour { ranges: true, drop_after: None, pause: None });
    let mut picture = HttpFile::open_with(&url, FAST).unwrap();
    let served = Served::open(picture.serve().unwrap()).unwrap();
    let mut sound = served.file();
    // The index at the end, then the film from the top, as a demuxer reads them.
    check(&mut picture, &d, 19_990_000, 10_000);
    check(&mut sound, &d, 19_990_000, 10_000);
    for at in (0..20_000_000).step_by(1_000_000) {
        check(&mut picture, &d, at, 1_000_000);
        check(&mut sound, &d, at, 1_000_000);
    }
    let mut again = picture.again();
    check(&mut again, &d, 5_000_000, 3_000_000);
    assert!(count.load(Ordering::SeqCst) <= 3, "{} requests", count.load(Ordering::SeqCst));
    // Past the end there's nothing, and a seek there is no trouble.
    sound.seek(SeekFrom::End(5)).unwrap();
    assert_eq!(sound.read(&mut [0; 10]).unwrap(), 0);
}

#[test]
fn two_readers_far_apart_both_get_what_they_ask_for() {
    let d = data(60_000_000);
    let (url, _) = serve(d.clone(), Behaviour { ranges: true, drop_after: None, pause: None });
    let mut picture = HttpFile::open_with(&url, FAST).unwrap();
    let served = Served::open(picture.serve().unwrap()).unwrap();
    let e = d.clone();
    let sound = std::thread::spawn(move || {
        let mut sound = served.file();
        (0..40).for_each(|i| check(&mut sound, &e, 50_000_000 + i * 100_000, 100_000));
    });
    (0..40).for_each(|i| check(&mut picture, &d, i * 500_000, 500_000));
    sound.join().unwrap();
}

#[test]
fn a_file_closed_here_ends_its_reading_elsewhere_at_once() {
    let d = data(4_000_000);
    let pause = Some((1_000_000, Duration::from_secs(4)));
    let (url, _) = serve(d, Behaviour { ranges: true, drop_after: None, pause });
    let picture = HttpFile::open_with(&url, FAST).unwrap();
    let mut sound = Served::open(picture.serve().unwrap()).unwrap().file();
    let reading = std::thread::spawn(move || sound.read_to_end(&mut Vec::new()).unwrap_err());
    std::thread::sleep(Duration::from_millis(300));
    let t = Instant::now();
    drop(picture);
    assert!(reading.join().unwrap().to_string().contains("closed"));
    assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
}

/// Serve `data` once per connection with no length, closing at its end, as a
/// server converting a stream as it goes does.
fn serve_live(data: Arc<Vec<u8>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/Audio/1/stream.mp3?api_key=secret", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let data = data.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim_end().is_empty() {
                        break;
                    }
                }
                let _ = stream
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nConnection: close\r\n\r\n");
                for part in data.chunks(5000) {
                    if stream.write_all(part).is_err() {
                        return;
                    }
                    std::thread::sleep(Duration::from_micros(200));
                }
            });
        }
    });
    url
}

#[test]
fn a_live_stream_is_read_once_from_the_top() {
    let d = data(700_000);
    let url = serve_live(d.clone());
    let mut s = httpfile::HttpStream::open_with(&url, FAST).unwrap();
    assert!(s.seek(SeekFrom::Start(10)).is_err(), "it can't seek");
    let mut all = Vec::new();
    s.read_to_end(&mut all).unwrap();
    assert!(all == *d, "the same bytes");
}

#[test]
fn a_live_stream_that_isnt_there_says_so_without_its_key() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/Audio/1/stream.mp3?api_key=secret", listener.local_addr().unwrap());
    drop(listener);
    let e = httpfile::HttpStream::open_with(&url, FAST).err().unwrap();
    assert!(!e.contains("secret"), "{e}");
}
