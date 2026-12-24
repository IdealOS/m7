//! The HTTP client against a small stand-in server on a loopback port: the
//! requests it sends (paths, the Authorization header, the sign-in body) and
//! how it reads the answers, including an old server's paths.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use jellyfind::api::{Api, Error, Http, Session};

/// What the stand-in heard: method, path and query, Authorization, body.
type Heard = Arc<Mutex<Vec<(String, String, String, String)>>>;

/// Serve `answer(method, path)` -> (status, body) on a loopback port; its address.
fn serve(old: bool, answer: fn(&str, &str, bool) -> (u16, String)) -> (String, Heard) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let heard: Heard = Arc::default();
    let h = heard.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            if reader.read_line(&mut line).is_err() {
                continue;
            }
            let mut parts = line.split_whitespace();
            let (method, path) =
                (parts.next().unwrap_or("").to_owned(), parts.next().unwrap_or("").to_owned());
            let (mut auth, mut length) = (String::new(), 0usize);
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).unwrap();
                let header = header.trim_end();
                if header.is_empty() {
                    break;
                }
                let (name, value) = header.split_once(": ").unwrap_or((header, ""));
                match name.to_ascii_lowercase().as_str() {
                    "authorization" => auth = value.to_owned(),
                    "content-length" => length = value.parse().unwrap(),
                    _ => {}
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let (status, text) = answer(&method, &path, old);
            h.lock().unwrap().push((method, path, auth, String::from_utf8(body).unwrap()));
            let reply = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                text.len()
            );
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    (address, heard)
}

fn jellyfin(method: &str, path: &str, old: bool) -> (u16, String) {
    let new_path = path.starts_with("/UserViews") || path.starts_with("/Items?");
    match (method, path.split('?').next().unwrap()) {
        _ if old && new_path => (404, String::new()),
        ("GET", "/System/Info/Public") => (200, r#"{"ServerName":"Den","Version":"10.10.7","Id":"abc"}"#.into()),
        ("POST", "/Users/AuthenticateByName") if path.contains('?') => (500, String::new()),
        ("POST", "/Users/AuthenticateByName") => {
            (200, r#"{"User":{"Id":"u1","Name":"Josh"},"AccessToken":"tok","ServerId":"abc"}"#.into())
        }
        ("GET", "/UserViews") | ("GET", "/Users/u1/Views") => {
            (200, r#"{"Items":[{"Id":"v1","Name":"Films","CollectionType":"movies"}],"TotalRecordCount":1}"#.into())
        }
        ("GET", "/Items") | ("GET", "/Users/u1/Items") => (
            200,
            r#"{"Items":[{"Id":"m1","Name":"A Film","Type":"Movie","ImageTags":{"Primary":"t1"}}],"TotalRecordCount":1}"#
                .into(),
        ),
        ("GET", "/Shows/NextUp") => {
            (200, r#"{"Items":[{"Id":"e2","Name":"Two","Type":"Episode"}],"TotalRecordCount":1}"#.into())
        }
        ("GET", "/Items/m1/Images/Primary") => (200, "\u{ff}".into()),
        ("POST", "/Sessions/Logout") => (204, String::new()),
        _ => (404, String::new()),
    }
}

fn session(address: &str) -> Session {
    Session { address: address.into(), token: "tok".into(), user_id: "u1".into(), device_id: "dev".into() }
}

#[test]
fn it_signs_in_and_reads_a_library() {
    let (address, heard) = serve(false, jellyfin);
    let http = Http::new();
    assert_eq!(http.server_name(&address).unwrap(), "Den");
    let auth = http.authenticate(&address, "josh", "secret pw", "dev").unwrap();
    assert_eq!((auth.token.as_str(), auth.user_id.as_str(), auth.user_name.as_str()), ("tok", "u1", "Josh"));
    let s = session(&address);
    let views = http.views(&s).unwrap();
    assert_eq!(views[0].collection_type.as_deref(), Some("movies"));
    let page = http.items(&s, "v1", 0, 50).unwrap();
    assert_eq!((page.items[0].name.as_deref(), page.total_record_count), (Some("A Film"), 1));
    http.poster(&s, "m1", "t1", 480).unwrap();
    http.logout(&s).unwrap();
    assert_eq!(http.next_up(&s).unwrap()[0].id, "e2");

    let heard = heard.lock().unwrap();
    let (_, _, auth, body) = &heard[1];
    assert!(auth.starts_with("MediaBrowser Client=\"IdealOS\""), "{auth}");
    assert!(auth.contains("DeviceId=\"dev\"") && !auth.contains("Token"), "{auth}");
    assert_eq!(body, r#"{"Pw":"secret pw","Username":"josh"}"#);
    let (_, path, auth, _) = &heard[2];
    assert_eq!(path, "/UserViews?userId=u1");
    assert!(auth.ends_with("Token=\"tok\""), "{auth}");
    let (_, path, _, _) = &heard[3];
    assert!(
        path.starts_with(
            "/Items?userId=u1&ParentId=v1&Recursive=true&IncludeItemTypes=Movie,Series,Season,Episode,Video"
        ),
        "{path}"
    );
    assert!(path.contains("StartIndex=0&Limit=50"), "{path}");
    assert_eq!(heard[4].1, "/Items/m1/Images/Primary?tag=t1&fillHeight=480&quality=85&format=Jpg");
    assert_eq!(heard[5].1, "/Sessions/Logout");
    assert!(heard[6].1.starts_with("/Shows/NextUp?userId=u1&"), "{}", heard[6].1);
}

#[test]
fn an_old_server_is_asked_by_the_old_paths() {
    let (address, heard) = serve(true, jellyfin);
    let http = Http::new();
    let s = session(&address);
    assert_eq!(http.views(&s).unwrap().len(), 1);
    assert_eq!(http.items(&s, "v1", 0, 50).unwrap().items.len(), 1);
    let paths: Vec<String> =
        heard.lock().unwrap().iter().map(|h| h.1.split('?').next().unwrap().to_owned()).collect();
    assert_eq!(paths, ["/UserViews", "/Users/u1/Views", "/Items", "/Users/u1/Items"]);
}

#[test]
fn a_refusal_and_a_missing_server_are_told_apart() {
    fn refuse(_: &str, path: &str, _: bool) -> (u16, String) {
        if path.starts_with("/Users/AuthenticateByName") {
            (401, "Error processing request.".into())
        } else {
            (401, String::new())
        }
    }
    let (address, _) = serve(false, refuse);
    let http = Http::new();
    assert_eq!(http.authenticate(&address, "josh", "wrong", "dev"), Err(Error::Denied));
    assert_eq!(http.views(&session(&address)), Err(Error::Denied));
    // Nothing listens on port 9 of loopback.
    assert!(matches!(http.server_name("http://127.0.0.1:9"), Err(Error::Unreachable(_))));
}
