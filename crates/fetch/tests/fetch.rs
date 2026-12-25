//! The fetch rules, against a local TLS server that misbehaves on purpose.
//! The test certificates (tests/certs) name feeds.test, other.test and
//! internal.test, signed by a test CA. Loopback stands in for "public" here,
//! and 10.0.0.0/8 for private.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, TcpListener};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use fetch::{Error, Fetched, Policy, Progress, Request, get, get_with};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

const CA: &[u8] = include_bytes!("certs/ca.pem");
const LEAF: &[u8] = include_bytes!("certs/leaf.pem");
const KEY: &[u8] = include_bytes!("certs/leaf.pkcs8.pem");

fn policy() -> Policy {
    let mut roots = rustls::RootCertStore::empty();
    for c in CertificateDer::pem_slice_iter(CA) {
        roots.add(c.unwrap()).unwrap();
    }
    Policy {
        deadline: Duration::from_secs(5),
        max_body: 64 * 1024,
        roots: Arc::new(roots),
        port: None,
        allow: |ip: IpAddr| ip.is_loopback(),
        resolve: Arc::new(|host, _| {
            let ips: &[&str] = match host {
                "feeds.test" | "other.test" | "wrong.test" => &["127.0.0.1"],
                "internal.test" => &["10.0.0.5"],
                "mixed.test" => &["127.0.0.1", "10.0.0.5"],
                _ => return Err(std::io::Error::other("no such host")),
            };
            Ok(ips.iter().map(|s| s.parse().unwrap()).collect())
        }),
        ..Policy::default()
    }
}

/// What the server saw of a request: its request line and headers.
type Seen = Vec<String>;

/// A TLS server on a free loopback port, answering each connection with
/// `answer(request, port, stream)`. Returns the port.
fn serve(answer: impl Fn(&Seen, u16, &mut dyn Write) + Send + Sync + 'static) -> u16 {
    let certs: Vec<_> = CertificateDer::pem_slice_iter(LEAF).map(|c| c.unwrap()).collect();
    let key = PrivateKeyDer::from_pem_slice(KEY).unwrap();
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap();
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let answer = Arc::new(answer);
    thread::spawn(move || {
        for sock in listener.incoming() {
            let Ok(sock) = sock else { continue };
            let (config, answer) = (config.clone(), answer.clone());
            thread::spawn(move || {
                let conn = rustls::ServerConnection::new(config).unwrap();
                let mut tls = rustls::StreamOwned::new(conn, sock);
                let mut seen = Vec::new();
                {
                    let mut r = BufReader::new(&mut tls);
                    loop {
                        let mut l = String::new();
                        if r.read_line(&mut l).unwrap_or(0) == 0 {
                            return;
                        }
                        let l = l.trim_end().to_string();
                        if l.is_empty() {
                            break;
                        }
                        seen.push(l);
                    }
                    // A body sent with it, as one more line: `body: …`.
                    let length =
                        seen.iter().find_map(|l| l.strip_prefix("Content-Length: ")?.parse::<usize>().ok());
                    if let Some(n) = length {
                        let mut sent = vec![0; n];
                        if r.read_exact(&mut sent).is_err() {
                            return;
                        }
                        seen.push(format!("body: {}", String::from_utf8_lossy(&sent)));
                    }
                }
                answer(&seen, port, &mut tls);
                let _ = tls.flush();
                tls.conn.send_close_notify();
                let _ = tls.flush();
            });
        }
    });
    port
}

fn reply(status: &str, headers: &[&str], body: &[u8]) -> Vec<u8> {
    let mut out = format!("HTTP/1.1 {status}\r\n").into_bytes();
    for h in headers {
        out.extend_from_slice(format!("{h}\r\n").as_bytes());
    }
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(body);
    out
}

fn ok(body: &str) -> Vec<u8> {
    reply(
        "200 OK",
        &[&format!("Content-Length: {}", body.len()), "Content-Type: application/rss+xml"],
        body.as_bytes(),
    )
}

fn fetch(url: String) -> Result<Fetched, Error> {
    get(&Request { url, ..Request::default() }, &policy())
}

fn body(r: Result<Fetched, Error>) -> fetch::Response {
    match r {
        Ok(Fetched::Ok(r)) => r,
        other => panic!("not a response: {other:?}"),
    }
}

#[test]
fn a_feed_is_fetched_with_nothing_about_the_user_sent() {
    let seen = Arc::new(std::sync::Mutex::new(Seen::new()));
    let s = seen.clone();
    let port = serve(move |req, _, w| {
        *s.lock().unwrap() = req.clone();
        w.write_all(&reply(
            "200 OK",
            &[
                "Content-Length: 5",
                "Content-Type: application/rss+xml",
                "ETag: \"v1\"",
                "Last-Modified: Mon, 07 Dec 2026 10:00:00 GMT",
            ],
            b"<rss>",
        ))
        .unwrap();
    });
    let r = body(fetch(format!("https://feeds.test:{port}/feed.xml?a=1#frag")));
    assert_eq!(r.status, 200);
    assert_eq!(r.body, b"<rss>");
    assert_eq!(r.url, format!("https://feeds.test:{port}/feed.xml?a=1"));
    assert_eq!(r.content_type.as_deref(), Some("application/rss+xml"));
    assert_eq!(r.etag.as_deref(), Some("\"v1\""));
    assert!(!r.moved);
    let seen = seen.lock().unwrap();
    assert_eq!(seen[0], "GET /feed.xml?a=1 HTTP/1.1");
    assert!(seen.contains(&format!("Host: feeds.test:{port}")));
    assert!(seen.contains(&"Connection: close".to_string()));
    for h in seen.iter() {
        let name = h.split(':').next().unwrap().to_ascii_lowercase();
        assert!(!["cookie", "referer", "authorization", "if-none-match"].contains(&name.as_str()), "{h}");
    }
}

#[test]
fn an_unchanged_feed_is_not_modified() {
    let port = serve(|req, _, w| {
        if req.iter().any(|h| h == "If-None-Match: \"v1\"")
            && req.iter().any(|h| h.starts_with("If-Modified-Since: Mon"))
        {
            w.write_all(&reply("304 Not Modified", &[], b"")).unwrap();
        } else {
            w.write_all(&ok("<rss>")).unwrap();
        }
    });
    let req = Request {
        url: format!("https://feeds.test:{port}/"),
        etag: Some("\"v1\"".into()),
        last_modified: Some("Mon, 07 Dec 2026 10:00:00 GMT".into()),
        accept: None,
        max_body: None,
        progress: false,
        user_agent: None,
        post: None,
    };
    assert_eq!(get(&req, &policy()), Ok(Fetched::NotModified));
    // A header that would end the line isn't sent.
    let sneaky = Request { etag: Some("x\r\nCookie: a=b".into()), last_modified: None, ..req };
    assert!(matches!(get(&sneaky, &policy()), Ok(Fetched::Ok(_))));
}

#[test]
fn gzip_and_chunked_bodies_are_undone() {
    use flate2::write::GzEncoder;
    let mut gz = GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(b"<rss>gzipped</rss>").unwrap();
    let gz = gz.finish().unwrap();
    let port = serve(move |req, _, w| match req[0].as_str() {
        "GET /gzip HTTP/1.1" => w
            .write_all(&reply(
                "200 OK",
                &[&format!("Content-Length: {}", gz.len()), "Content-Encoding: gzip"],
                &gz,
            ))
            .unwrap(),
        "GET /chunked HTTP/1.1" => w
            .write_all(&reply(
                "200 OK",
                &["Transfer-Encoding: chunked"],
                b"4;ext=1\r\n<rss\r\nC\r\n>chunks</rss\r\n1\r\n>\r\n0\r\nX-Trailer: y\r\n\r\n",
            ))
            .unwrap(),
        _ => w.write_all(&reply("200 OK", &[], b"until close")).unwrap(),
    });
    assert_eq!(body(fetch(format!("https://feeds.test:{port}/gzip"))).body, b"<rss>gzipped</rss>");
    assert_eq!(body(fetch(format!("https://feeds.test:{port}/chunked"))).body, b"<rss>chunks</rss>");
    assert_eq!(body(fetch(format!("https://feeds.test:{port}/close"))).body, b"until close");
}

#[test]
fn redirects_are_followed_and_each_is_checked() {
    let port = serve(|req, port, w| {
        let to = |l: String| reply("301 Moved Permanently", &[&format!("Location: {l}")], b"");
        let out = match req[0].split(' ').nth(1).unwrap() {
            "/moved" => to(format!("https://other.test:{port}/new")),
            "/relative" => reply("302 Found", &["Location: new"], b""),
            "/new" => ok("<rss>new</rss>"),
            "/to-private-name" => to(format!("https://internal.test:{port}/")),
            "/to-private-ip" => to(format!("https://10.0.0.1:{port}/")),
            "/to-rebinding" => to(format!("https://mixed.test:{port}/")),
            "/to-http" => to("http://feeds.test/".into()),
            "/to-file" => to("file:///etc/passwd".into()),
            "/nowhere" => reply("302 Found", &[], b""),
            "/loop" => reply("302 Found", &["Location: /loop"], b""),
            _ => reply("404 Not Found", &["Content-Length: 0"], b""),
        };
        w.write_all(&out).unwrap();
    });
    let at = |p: &str| fetch(format!("https://feeds.test:{port}{p}"));
    let r = body(at("/moved"));
    assert_eq!((r.status, r.body.as_slice(), r.moved), (200, &b"<rss>new</rss>"[..], true));
    assert_eq!(r.url, format!("https://other.test:{port}/new"));
    let r = body(at("/relative"));
    assert_eq!((r.status, r.moved), (200, false));
    assert!(matches!(at("/to-private-name"), Err(Error::Forbidden(_))));
    assert!(matches!(at("/to-private-ip"), Err(Error::Forbidden(_))));
    assert!(matches!(at("/to-rebinding"), Err(Error::Forbidden(_))));
    assert!(matches!(at("/to-http"), Err(Error::BadUrl(_))));
    assert!(matches!(at("/to-file"), Err(Error::BadUrl(_))));
    assert!(matches!(at("/nowhere"), Err(Error::Redirects(_))));
    assert!(matches!(at("/loop"), Err(Error::Redirects(_))));
    assert_eq!(body(at("/missing")).status, 404);
}

#[test]
fn a_forms_values_are_posted_and_a_redirect_never_hands_them_to_another_site() {
    let seen = Arc::new(Mutex::new(Vec::<Seen>::new()));
    let log = seen.clone();
    let port = serve(move |req, port, w| {
        log.lock().unwrap().push(req.clone());
        let to = |status: &str, l: String| reply(status, &[&format!("Location: {l}")], b"");
        let out = match req[0].split(' ').nth(1).unwrap() {
            "/note" => ok("<p>Thanks</p>"),
            "/then-see" => to("303 See Other", "/note".into()),
            "/found-elsewhere" => to("302 Found", format!("https://other.test:{port}/note")),
            "/again" => to("307 Temporary Redirect", "/note".into()),
            "/again-elsewhere" => to("308 Permanent Redirect", format!("https://other.test:{port}/note")),
            _ => reply("404 Not Found", &["Content-Length: 0"], b""),
        };
        w.write_all(&out).unwrap();
    });
    let send = |path: &str| {
        seen.lock().unwrap().clear();
        let req = Request {
            url: format!("https://feeds.test:{port}{path}"),
            post: Some("note=two+words&x=%26".into()),
            etag: Some("\"old\"".into()),
            ..Request::default()
        };
        let r = get(&req, &policy());
        let lines: Vec<String> = seen.lock().unwrap().iter().map(|s| s.join("\n")).collect();
        (r, lines)
    };
    let body_line = "body: note=two+words&x=%26";

    // Sent as a form is, with nothing else about the user.
    let (r, lines) = send("/note");
    assert_eq!(body(r).body, b"<p>Thanks</p>");
    assert!(lines[0].starts_with("POST /note HTTP/1.1"), "{lines:?}");
    assert!(lines[0].contains("Content-Type: application/x-www-form-urlencoded"));
    assert!(lines[0].contains("Content-Length: 20") && lines[0].ends_with(body_line));
    for never in ["Cookie", "Referer", "Origin", "Authorization", "If-None-Match"] {
        assert!(!lines[0].contains(never), "{never} was sent");
    }

    // "See the answer over there": the new address is only asked for, here
    // or on another site, and the values aren't sent again.
    for path in ["/then-see", "/found-elsewhere"] {
        let (r, lines) = send(path);
        assert_eq!(body(r).status, 200, "{path}");
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("POST ") && lines[0].ends_with(body_line));
        assert!(lines[1].starts_with("GET /note HTTP/1.1") && !lines[1].contains("note="), "{lines:?}");
    }

    // "Send it again there": on the same site only.
    let (r, lines) = send("/again");
    assert_eq!(body(r).status, 200);
    assert!(lines[1].starts_with("POST /note HTTP/1.1") && lines[1].ends_with(body_line));
    let (r, lines) = send("/again-elsewhere");
    assert!(matches!(r, Err(Error::Redirects(_))), "{r:?}");
    assert_eq!(lines.len(), 1, "the other site heard nothing");

    // Too much to send is refused before anything is.
    let (big, url) = ("x".repeat(fetch::MAX_POST + 1), format!("https://feeds.test:{port}/note"));
    seen.lock().unwrap().clear();
    assert!(matches!(
        get(&Request { url, post: Some(big), ..Request::default() }, &policy()),
        Err(Error::TooBig)
    ));
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn private_and_wrongly_named_servers_are_refused() {
    let port = serve(|_, _, w| w.write_all(&ok("<rss>")).unwrap());
    assert!(matches!(fetch(format!("https://internal.test:{port}/")), Err(Error::Forbidden(_))));
    assert!(matches!(fetch(format!("https://mixed.test:{port}/")), Err(Error::Forbidden(_))));
    assert!(matches!(fetch(format!("https://nowhere.test:{port}/")), Err(Error::Dns(_))));
    // The certificate doesn't name wrong.test.
    assert!(matches!(fetch(format!("https://wrong.test:{port}/")), Err(Error::Connect(_))));
    // Nor is 127.0.0.1 named, and the default policy refuses it anyway.
    assert!(matches!(
        get(&Request { url: "https://127.0.0.1/".into(), ..Request::default() }, &Policy::default()),
        Err(Error::Forbidden(_))
    ));
}

#[test]
fn a_server_that_drips_runs_into_the_deadline() {
    let port = serve(|_, _, w| {
        let _ = w.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n");
        for _ in 0..1000 {
            if w.write_all(b"x").and_then(|()| w.flush()).is_err() {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
    });
    let p = Policy { deadline: Duration::from_millis(700), ..policy() };
    let started = Instant::now();
    let r = get(&Request { url: format!("https://feeds.test:{port}/"), ..Request::default() }, &p);
    assert_eq!(r, Err(Error::Timeout));
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
}

#[test]
fn bodies_and_headers_past_the_caps_are_refused() {
    use flate2::write::GzEncoder;
    // A megabyte of zeros gzips to about a kilobyte: more than the 64 KB cap
    // once undone.
    let mut gz = GzEncoder::new(Vec::new(), flate2::Compression::best());
    gz.write_all(&vec![0u8; 1 << 20]).unwrap();
    let bomb = gz.finish().unwrap();
    assert!(bomb.len() < 4096);
    let port = serve(move |req, _, w| {
        let _ = match req[0].split(' ').nth(1).unwrap() {
            "/endless" => {
                let _ = w.write_all(b"HTTP/1.1 200 OK\r\n\r\n");
                let chunk = [b'x'; 8192];
                while w.write_all(&chunk).is_ok() {}
                Ok(())
            }
            "/big-length" => w.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 99999999\r\n\r\n"),
            "/big-chunk" => w.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nFFFFFFF\r\n"),
            "/bomb" => w.write_all(&reply(
                "200 OK",
                &[&format!("Content-Length: {}", bomb.len()), "Content-Encoding: gzip"],
                &bomb,
            )),
            "/headers" => {
                let _ = w.write_all(b"HTTP/1.1 200 OK\r\n");
                let h = format!("X-Pad: {}\r\n", "y".repeat(1000));
                (0..200).try_for_each(|_| w.write_all(h.as_bytes()))
            }
            "/brotli" => w.write_all(&reply("200 OK", &["Content-Length: 1", "Content-Encoding: br"], b"x")),
            "/garbage" => w.write_all(b"SSH-2.0-OpenSSH\r\n\r\n"),
            _ => w.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nshort"),
        };
    });
    let at = |p: &str| fetch(format!("https://feeds.test:{port}{p}"));
    assert_eq!(at("/endless"), Err(Error::TooBig));
    assert_eq!(at("/big-length"), Err(Error::TooBig));
    assert_eq!(at("/big-chunk"), Err(Error::TooBig));
    assert_eq!(at("/bomb"), Err(Error::TooBig));
    assert_eq!(at("/headers"), Err(Error::TooBig));
    assert!(matches!(at("/brotli"), Err(Error::Protocol(_))));
    assert!(matches!(at("/garbage"), Err(Error::Protocol(_))));
    assert!(matches!(at("/short"), Err(Error::Protocol(_))));
}

#[test]
fn a_bodys_progress_is_told_as_it_comes() {
    let big = "x".repeat(300 * 1024);
    let page = big.clone();
    let port = serve(move |_, _, w| w.write_all(&ok(&page)).unwrap());
    let mut told = Vec::new();
    let req = Request { url: format!("https://feeds.test:{port}/big"), ..Request::default() };
    let roomy = Policy { max_body: 1 << 20, ..policy() };
    let got = body(get_with(&req, &roomy, &mut |p| told.push(p)));
    assert_eq!(got.body.len(), big.len());
    let total = Some(big.len() as u64);
    // A body this quick to come is told as it starts and as it ends; a slow one
    // every 64 KB, at most every 100 ms (protocol::progress::Reporter).
    assert!(told.len() >= 2, "as it starts and ends: {told:?}");
    assert!(told[0].done < big.len() as u64, "told before it all came: {told:?}");
    assert!(told.windows(2).all(|w| w[0].done < w[1].done), "{told:?}");
    assert!(told.iter().all(|p| p.total == total));
    assert_eq!(told.last(), Some(&Progress::bytes(big.len() as u64, total)));
}
