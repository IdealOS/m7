//! A container read over HTTP, from a small loopback server that takes Range
//! requests, gives the same frames as the file read from disk.

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use videod::container::{Container, Origin};
use videod::stream::Demux;

fn testdata(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata").join(name)
}

/// Serve `data` on a loopback port, with ranges: its URL.
fn serve(data: Vec<u8>) -> String {
    let data = Arc::new(data);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/Videos/1/stream?static=true&api_key=secret", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let data = data.clone();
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
                let body = &data[start..];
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
                if stream.write_all(head.as_bytes()).is_ok() {
                    let _ = stream.write_all(body);
                }
            });
        }
    });
    url
}

/// Every access unit, from the start and again from a seek.
fn units(c: &mut Container) -> (Vec<Vec<u8>>, u32, Vec<Vec<u8>>) {
    let mut all = Vec::new();
    while let Some(u) = c.next_unit().unwrap() {
        all.push(u);
    }
    let at = c.seek(c.frames() / 2).unwrap();
    let mut after = Vec::new();
    while let Some(u) = c.next_unit().unwrap() {
        after.push(u);
    }
    (all, at, after)
}

#[test]
fn a_video_over_http_is_the_same_as_from_disk() {
    for name in ["clip.mp4", "clip.mkv"] {
        let path = testdata(name);
        let mut disk = Container::open(File::open(&path).unwrap()).unwrap();
        let mut http = Container::open_from(Origin::Http(serve(std::fs::read(&path).unwrap()))).unwrap();
        assert_eq!(http.frames(), disk.frames(), "{name}");
        assert_eq!(http.frame_rate(), disk.frame_rate(), "{name}");
        assert_eq!(http.size(), disk.size(), "{name}");
        let (a, b) = (units(&mut disk), units(&mut http));
        assert!(!a.0.is_empty());
        assert!(a == b, "{name}: the same units, and the same after a seek");
    }
}

#[test]
fn a_server_that_isnt_there_says_so_without_its_key() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/Videos/1/stream?api_key=secret", listener.local_addr().unwrap());
    drop(listener);
    let e = Container::open_from(Origin::Http(url)).err().unwrap();
    assert!(!e.contains("secret"), "{e}");
}

#[test]
fn a_films_late_sound_is_noticed() {
    let film = Container::open(File::open(testdata("late-sound.mkv")).unwrap()).unwrap();
    assert!(film.has_sound());
    let start = film.sound_start().expect("read past on opening");
    assert!((start - 0.479).abs() < 0.002, "{start}");
}
