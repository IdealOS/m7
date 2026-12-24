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
        let (status, kind, body) = match path {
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
