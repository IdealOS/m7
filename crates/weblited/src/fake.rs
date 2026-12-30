//! A made-up website, for tests and the app's screenshots.

use fetch::helper::Fetch;
use fetch::{Error, Fetched, Request, Response};

/// The site's home page.
pub const HOME: &str = include_str!("fake/home.html");
const STYLE: &str = include_str!("fake/style.css");
const PICTURE: &[u8] = include_bytes!("fake/lighthouse.png");

/// A long page: the harbour's log, some 400 KB of it.
static LOG: std::sync::LazyLock<Vec<u8>> = std::sync::LazyLock::new(|| {
    let mut page = String::from(
        "<!doctype html><title>Harbour log</title><link rel=stylesheet href=style.css><h1>Harbour log</h1>\n",
    );
    for n in 1..=6000 {
        page += &format!("<p class=entry>Entry {n}: the ferry left on time, with {} aboard.</p>\n", n % 40);
    }
    page.into_bytes()
});

/// Serves `https://harbour.example/`, and nothing else.
pub struct Site;

impl Fetch for Site {
    fn fetch(&self, req: &Request) -> Result<Fetched, Error> {
        let Some(path) = req.url.strip_prefix("https://harbour.example") else {
            return Err(Error::Dns("no such server".into()));
        };
        // A search: the form's page, and what it finds.
        let found;
        let (path, query) = path.split_once('?').map_or((path, None), |(p, q)| (p, Some(q)));
        let (status, kind, body) = match path {
            "/find" => {
                let asked = query.and_then(|q| q.split('&').find_map(|p| p.strip_prefix("q="))).unwrap_or("");
                let results = match asked {
                    "" => String::new(),
                    q => format!("<h2>Walks matching {}</h2><p>The lighthouse path.</p>", q.replace('<', "")),
                };
                found = format!(
                    "<title>Find a walk</title><link rel=stylesheet href=/style.css><h1>Find a walk</h1>\
                     <style>@media (max-width: 900px) {{ .wide {{ display: none }} }}</style>\
                     <form class=wide action=/find><input type=search name=q placeholder=\"Quick find\">\
                     <button>Go</button></form>\
                     <form action=/find><input type=hidden name=in value=walks>\
                     <input type=search name=q placeholder=\"A place or a walk\"> \
                     <select name=length><option value=any>Any length<option value=short>Under an hour</select> \
                     <label><input type=checkbox name=dry value=yes checked> Dry only</label> \
                     <input type=submit value=Find></form>{results}\
                     <form action=/notes method=post><textarea name=note placeholder=\"A note for the harbour\"></textarea><button>Send a note</button></form>"
                );
                (200, "text/html; charset=utf-8", found.as_bytes())
            }
            // A note is taken only when posted; the answer says what came,
            // as if the server had sent the browser on to a page of thanks.
            "/notes" => match req.post.as_deref().and_then(|p| p.strip_prefix("note=")) {
                Some(note) => {
                    let note = note.replace('+', " ").replace('<', "");
                    let thanks = format!(
                        "<title>Thanks</title><link rel=stylesheet href=/style.css><h1>Thanks</h1>\
                         <p>Your note: {note}</p><p><a href=/find>Find another walk</a></p>"
                    );
                    return Ok(Fetched::Ok(Response {
                        status: 200,
                        url: "https://harbour.example/notes/thanks".into(),
                        content_type: Some("text/html; charset=utf-8".into()),
                        body: thanks.into_bytes(),
                        ..Response::default()
                    }));
                }
                None => (405, "text/plain", &b"Send a note with the form."[..]),
            },
            "" | "/" => (200, "text/html; charset=utf-8", HOME.as_bytes()),
            "/style.css" => (200, "text/css", STYLE.as_bytes()),
            "/lighthouse.png" => (200, "image/png", PICTURE),
            "/buoy.svg" => (
                200,
                "image/svg+xml",
                &b"<svg xmlns='http://www.w3.org/2000/svg' width='16' height='16'><circle cx='8' cy='8' r='7' fill='red'/></svg>"[..],
            ),
            // An icon's shape, for a mask: the page gives it its colour.
            "/ferry.svg" => (
                200,
                "image/svg+xml",
                &b"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24'><path d='M4 14l8-9 8 9v2H4zM2 18h20l-3 4H5z'/></svg>"[..],
            ),
            "/broken.svg" => (200, "image/svg+xml", &b"<svg"[..]),
            "/tides" => (
                200,
                "text/html",
                &b"<title>Tide times</title><h1>Tide times</h1><p>High water at 7:42.</p>"[..],
            ),
            // A sheet that imports one that imports another, and one that's missing.
            "/imports" => (
                200,
                "text/html",
                &b"<link rel=stylesheet href=css/a.css><p>Buoys</p>"[..],
            ),
            "/no-imports" => (
                200,
                "text/html",
                &b"<link rel=stylesheet href=css/none.css><p>Buoys</p>"[..],
            ),
            "/css/a.css" => (200, "text/css", &b"@import 'b.css' screen; @import url(/missing.css);"[..]),
            "/css/b.css" => (200, "text/css", &b"@import url(\"../deep.css\") layer(l);"[..]),
            "/deep.css" => (200, "text/css", &b"p { color: #ff0000 }"[..]),
            // A page with an advert: its frame's style sheet and its picture.
            "/adverts" => (
                200,
                "text/html",
                &b"<link rel=stylesheet href=style.css><link rel=stylesheet href=https://cdn.taboola.com/a.css>\
                   <p>Ferries</p><img src=lighthouse.png><img src=https://ad.doubleclick.net/buy.png>"[..],
            ),
            "/log" => (200, "text/html", LOG.as_slice()),
            "/tides.zip" => (200, "application/zip", &b"PK"[..]),
            _ => (404, "text/html", &b"none"[..]),
        };
        Ok(Fetched::Ok(Response {
            status,
            url: if path.is_empty() { format!("{}/", req.url) } else { req.url.clone() },
            content_type: Some(kind.into()),
            body: body.to_vec(),
            ..Response::default()
        }))
    }
}
