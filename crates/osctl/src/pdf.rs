//! `osctl pdf render DOC PAGE ...`: have pdfd draw a page of a `Document`, the
//! way the compositor shows one (open it, attach to the page's surface, wait for
//! a frame), and write the frame as a PNG.

use std::fs::File;
use std::io::Write;
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use bus_client::{Client, Stream};
use protocol::pdf::{DocEvent, PageSizes, SERVICE, method, surface_id};
use protocol::surface::{self as wire, SurfacePart};
use serde_json::json;

/// What to do.
#[derive(Debug, PartialEq)]
pub enum Pdf {
    /// Draw `pages` (from 1) of `doc` in turn, each `widths[0]` pixels wide and,
    /// without a `height`, as tall as its page's shape makes it, then resized to each
    /// further width (as zooming does); write each to `out` (one page) or page-N.png.
    /// With `hold`, keep every page attached and wait that many seconds before
    /// letting go, so pdfd's memory with them shown can be looked at. With `pause`,
    /// wait that many milliseconds after each page, as someone reading does, so pdfd
    /// has time to draw the next ones ahead.
    Render {
        doc: String,
        pages: Vec<u32>,
        widths: Vec<u32>,
        height: Option<u32>,
        out: Option<PathBuf>,
        hold: Option<u64>,
        pause: Option<u64>,
    },
}

/// The width a page is drawn at unless asked.
const WIDTH: u32 = 1200;
/// How long pdfd gets to open the document and draw a page.
const WAIT: Duration = Duration::from_secs(60);
/// The most pages one run draws.
const MAX_PAGES: usize = 1000;

/// Pages as `3`, `1-14` or `1,5,9-12`.
fn pages(list: &str) -> Result<Vec<u32>, String> {
    let page =
        |p: &str| p.parse::<u32>().ok().filter(|&p| p >= 1).ok_or(format!("pages count from 1, not {p}"));
    let mut out = Vec::new();
    for part in list.split(',') {
        let (first, last) = match part.split_once('-') {
            Some((a, b)) => (page(a)?, page(b)?),
            None => (page(part)?, page(part)?),
        };
        if last < first || out.len() + (last - first) as usize >= MAX_PAGES {
            return Err(format!("{part} isn't a run of at most {MAX_PAGES} pages"));
        }
        out.extend(first..=last);
    }
    Ok(out)
}

/// `osctl pdf SUB ARGS...`.
pub fn parse(sub: &str, positional: &[String], flags: &[(String, String)]) -> Result<Pdf, String> {
    if sub != "render" {
        return Err(format!("unknown pdf subcommand {sub}"));
    }
    let [doc, list] = positional else { return Err("pdf render takes a document and pages".into()) };
    let pages = pages(list)?;
    let (mut widths, mut height, mut out) = (vec![WIDTH], None, None);
    let (mut hold, mut pause) = (None, None);
    for (flag, value) in flags {
        let pixels = |v: &str| {
            v.parse::<u32>()
                .ok()
                .filter(|&v| (1..=wire::MAX_SIDE).contains(&v))
                .ok_or(format!("--{flag} is 1 to {} pixels, not {v}", wire::MAX_SIDE))
        };
        match flag.as_str() {
            "width" => widths = value.split(',').map(pixels).collect::<Result<_, _>>()?,
            "height" => height = Some(pixels(value)?),
            "out" => out = Some(PathBuf::from(value)),
            "hold" => hold = Some(value.parse().map_err(|_| format!("--hold is seconds, not {value}"))?),
            "pause" => {
                pause = Some(value.parse().map_err(|_| format!("--pause is milliseconds, not {value}"))?)
            }
            other => return Err(format!("pdf render has no --{other}")),
        }
    }
    if out.is_some() && pages.len() > 1 {
        return Err("--out is for one page; more are written as page-N.png".into());
    }
    if widths.windows(2).any(|w| w[0] == w[1]) {
        // pdfd sends nothing for a resize to the size a page has.
        return Err("--width names the same width twice in a row".into());
    }
    if height.is_some() && widths.len() > 1 {
        return Err("--height is for one width".into());
    }
    Ok(Pdf::Render { doc: doc.clone(), pages, widths, height, out, hold, pause })
}

/// The size of page `page` (from 1) from its document's runs of sizes.
fn page_size(sizes: &[PageSizes], page: u32) -> Option<(f32, f32)> {
    let mut first = 1;
    for run in sizes {
        if page < first + run.count {
            return Some((run.width, run.height));
        }
        first += run.count;
    }
    None
}

pub async fn run(bus: &Client, what: Pdf, out: &mut impl Write) -> Result<(), String> {
    let Pdf::Render { doc, pages: list, widths, height, out: path, hold, pause } = what;
    let started = Instant::now();
    let mut open =
        bus.request_stream(SERVICE, method::OPEN, json!({"doc": doc})).await.map_err(|e| e.to_string())?;
    let (id, pages, sizes) = match next(&mut open).await? {
        DocEvent::Opened { id, pages, sizes } => (id, pages, sizes),
        other => return Err(format!("pdfd said {other:?} before opening it")),
    };
    writeln!(out, "{doc}: {pages} pages, opened in {} ms", started.elapsed().as_millis())
        .map_err(|e| e.to_string())?;
    // Pages kept attached for `hold`.
    let mut held = Vec::new();
    for page in list {
        let (pw, ph) = page_size(&sizes, page).ok_or(format!("it has {pages} pages"))?;
        let mut attach: Option<Stream> = None;
        let mut buffer: Option<(File, u32)> = None;
        for &width in &widths {
            let height =
                height.unwrap_or_else(|| ((width as f32 * ph / pw).round() as u32).clamp(1, wire::MAX_SIDE));
            let params = json!({"id": surface_id(&id, page), "width": width, "height": height});
            let asked = Instant::now();
            let stream = match attach.as_mut() {
                Some(s) => {
                    bus.request(SERVICE, wire::method::RESIZE, params).await.map_err(|e| e.to_string())?;
                    s
                }
                None => attach.insert(
                    bus.request_stream(SERVICE, wire::method::ATTACH, params)
                        .await
                        .map_err(|e| e.to_string())?,
                ),
            };
            let rgba = frame(stream, &mut open, &mut buffer, page, width, height).await?;
            let drawn = asked.elapsed();
            let file = match &path {
                Some(p) => p.clone(),
                None if widths.len() > 1 => PathBuf::from(format!("page-{page}-{width}.png")),
                None => PathBuf::from(format!("page-{page}.png")),
            };
            write_png(&file, width, height, &rgba).map_err(|e| format!("{}: {e}", file.display()))?;
            writeln!(
                out,
                "{} ({width}x{height}): page {page}, drawn in {} ms",
                file.display(),
                drawn.as_millis()
            )
            .map_err(|e| e.to_string())?;
        }
        if hold.is_some() {
            held.extend(attach);
        }
        if let Some(ms) = pause {
            tokio::time::sleep(Duration::from_millis(ms)).await;
        }
    }
    if let Some(secs) = hold {
        writeln!(out, "holding {} pages for {secs} s", held.len()).map_err(|e| e.to_string())?;
        out.flush().map_err(|e| e.to_string())?;
        tokio::time::sleep(Duration::from_secs(secs)).await;
    }
    Ok(())
}

/// The next frame of `page`, `width` × `height`, on its surface's stream: a new
/// buffer comes first when the size changed.
async fn frame(
    attach: &mut Stream,
    open: &mut Stream,
    buffer: &mut Option<(File, u32)>,
    page: u32,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    let deadline = tokio::time::Instant::now() + WAIT;
    let mut sized = false;
    loop {
        tokio::select! {
            part = attach.next_with_fds() => {
                let (part, mut fds) = match part {
                    Some(Ok(p)) => p,
                    Some(Err(e)) => return Err(e.to_string()),
                    None => return Err("pdfd ended the page's surface".into()),
                };
                match serde_json::from_value(part).map_err(|e| e.to_string())? {
                    SurfacePart::Buffers { width: w, height: h, stride, .. } => {
                        if (w, h) != (width, height) {
                            return Err(format!("pdfd sent a {w}x{h} buffer for a {width}x{height} page"));
                        }
                        let fd = fds.pop().ok_or("pdfd sent no buffer")?;
                        *buffer = Some((File::from(fd), stride));
                        sized = true;
                    }
                    SurfacePart::Frame { .. } if sized => {
                        let (file, stride) = buffer.as_ref().ok_or("a frame before any buffer")?;
                        return read_rows(file, *stride, width, height).map_err(|e| e.to_string());
                    }
                    SurfacePart::Frame { .. } | SurfacePart::Clipboard { .. } => {}
                }
            }
            event = next(open) => match event? {
                DocEvent::Failed { page: p, reason } if p == page => return Err(format!("page {page}: {reason}")),
                DocEvent::Crashed { reason } => return Err(reason),
                _ => {}
            },
            () = tokio::time::sleep_until(deadline) => {
                return Err(format!("no page after {} s", WAIT.as_secs()));
            }
        }
    }
}

/// The next part of `open`'s stream.
async fn next(open: &mut Stream) -> Result<DocEvent, String> {
    match open.next().await {
        Some(Ok(part)) => serde_json::from_value(part).map_err(|e| e.to_string()),
        Some(Err(e)) => Err(e.to_string()),
        None => Err("pdfd closed the document".into()),
    }
}

/// A `width` × `height` RGBA frame from a buffer whose rows are `stride` bytes.
fn read_rows(file: &File, stride: u32, width: u32, height: u32) -> std::io::Result<Vec<u8>> {
    let row = width as usize * 4;
    let mut rgba = vec![0; row * height as usize];
    for (y, out) in rgba.chunks_exact_mut(row).enumerate() {
        file.read_exact_at(out, y as u64 * u64::from(stride))?;
    }
    Ok(rgba)
}

fn write_png(path: &PathBuf, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    let f = File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), width, height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut w| w.write_image_data(rgba)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn render_takes_a_document_a_page_and_a_size() {
        let flags = vec![("width".into(), "800".into()), ("out".into(), "p.png".into())];
        assert_eq!(
            parse("render", &args(&["d1", "3"]), &flags),
            Ok(Pdf::Render {
                doc: "d1".into(),
                pages: vec![3],
                widths: vec![800],
                height: None,
                out: Some("p.png".into()),
                hold: None,
                pause: None
            })
        );
        assert!(parse("render", &args(&["d1", "0"]), &[]).is_err(), "pages count from 1");
        assert!(parse("render", &args(&["d1"]), &[]).is_err());
        assert!(parse("render", &args(&["d1", "1"]), &[("width".into(), "99999".into())]).is_err());
        assert!(parse("render", &args(&["d1", "1"]), &[("dpi".into(), "2".into())]).is_err());
        assert!(parse("draw", &args(&["d1", "1"]), &[]).is_err());
    }

    #[test]
    fn render_takes_runs_of_pages_widths_to_zoom_through_and_a_hold() {
        let flags = vec![
            ("width".into(), "600,1200".into()),
            ("hold".into(), "30".into()),
            ("pause".into(), "500".into()),
        ];
        assert_eq!(
            parse("render", &args(&["d1", "1-3,7"]), &flags),
            Ok(Pdf::Render {
                doc: "d1".into(),
                pages: vec![1, 2, 3, 7],
                widths: vec![600, 1200],
                height: None,
                out: None,
                hold: Some(30),
                pause: Some(500)
            })
        );
        assert!(parse("render", &args(&["d1", "3-1"]), &[]).is_err(), "a run goes up");
        assert!(parse("render", &args(&["d1", "1-5000"]), &[]).is_err(), "too many pages");
        assert!(parse("render", &args(&["d1", "1-2"]), &[("out".into(), "p.png".into())]).is_err());
        assert!(parse("render", &args(&["d1", "1"]), &[("hold".into(), "soon".into())]).is_err());
        assert!(parse("render", &args(&["d1", "1"]), &[("width".into(), "800,800".into())]).is_err());
    }

    #[test]
    fn a_page_size_is_found_in_its_run() {
        let sizes = [
            PageSizes { width: 612.0, height: 792.0, count: 2 },
            PageSizes { width: 792.0, height: 612.0, count: 1 },
        ];
        assert_eq!(page_size(&sizes, 2), Some((612.0, 792.0)));
        assert_eq!(page_size(&sizes, 3), Some((792.0, 612.0)));
        assert_eq!(page_size(&sizes, 4), None);
    }
}
