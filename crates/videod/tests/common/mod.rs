//! A small loopback web server that takes Range requests, for the tests that
//! read videos over HTTP.
#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::time::Duration;

/// Serve `data` on a loopback port, with ranges: its URL.
pub fn serve(data: Vec<u8>) -> String {
    serve_with(data, None)
}

/// As [`serve`], but every connection after the first goes quiet for `quiet`
/// after its headers, as a server held up on the network would.
pub fn serve_with(data: Vec<u8>, quiet: Option<Duration>) -> String {
    let data = Arc::new(data);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/Videos/1/stream?static=true&api_key=secret", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for (n, stream) in listener.incoming().enumerate() {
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
                if stream.write_all(head.as_bytes()).is_err() {
                    return;
                }
                if let Some(quiet) = quiet.filter(|_| n > 0) {
                    let _ = stream.flush();
                    std::thread::sleep(quiet);
                }
                let _ = stream.write_all(body);
            });
        }
    });
    url
}
