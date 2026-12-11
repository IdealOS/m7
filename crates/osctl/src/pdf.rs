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
    /// Draw page `page` (from 1) of `doc` `width` pixels wide and, without a
    /// `height`, as tall as the page's shape makes it; write it to `out`.
    Render { doc: String, page: u32, width: u32, height: Option<u32>, out: Option<PathBuf> },
}

/// The width a page is drawn at unless asked.
const WIDTH: u32 = 1200;
/// How long pdfd gets to open the document and draw the page.
const WAIT: Duration = Duration::from_secs(60);

/// `osctl pdf SUB ARGS...`.
pub fn parse(sub: &str, positional: &[String], flags: &[(String, String)]) -> Result<Pdf, String> {
    if sub != "render" {
        return Err(format!("unknown pdf subcommand {sub}"));
    }
    let [doc, page] = positional else { return Err("pdf render takes a document and a page".into()) };
    let page: u32 = page.parse().ok().filter(|&p| p >= 1).ok_or(format!("pages count from 1, not {page}"))?;
    let (mut width, mut height, mut out) = (WIDTH, None, None);
    for (flag, value) in flags {
        let pixels = || {
            value
                .parse::<u32>()
                .ok()
                .filter(|&v| (1..=wire::MAX_SIDE).contains(&v))
                .ok_or(format!("--{flag} is 1 to {} pixels, not {value}", wire::MAX_SIDE))
        };
        match flag.as_str() {
            "width" => width = pixels()?,
            "height" => height = Some(pixels()?),
            "out" => out = Some(PathBuf::from(value)),
            other => return Err(format!("pdf render has no --{other}")),
        }
    }
    Ok(Pdf::Render { doc: doc.clone(), page, width, height, out })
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
    let Pdf::Render { doc, page, width, height, out: path } = what;
    let started = Instant::now();
    let mut open =
        bus.request_stream(SERVICE, method::OPEN, json!({"doc": doc})).await.map_err(|e| e.to_string())?;
    let (id, pages, sizes) = match next(&mut open).await? {
        DocEvent::Opened { id, pages, sizes } => (id, pages, sizes),
        other => return Err(format!("pdfd said {other:?} before opening it")),
    };
    let opened = started.elapsed();
    let (pw, ph) = page_size(&sizes, page).ok_or(format!("it has {pages} pages"))?;
    let height = height.unwrap_or_else(|| ((width as f32 * ph / pw).round() as u32).clamp(1, wire::MAX_SIDE));
    let asked = Instant::now();
    let params = json!({"id": surface_id(&id, page), "width": width, "height": height});
    let mut attach =
        bus.request_stream(SERVICE, wire::method::ATTACH, params).await.map_err(|e| e.to_string())?;
    let mut buffer: Option<(File, u32)> = None;
    let rgba = loop {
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
                        buffer = Some((File::from(fd), stride));
                    }
                    SurfacePart::Frame { .. } => {
                        let (file, stride) = buffer.as_ref().ok_or("a frame before any buffer")?;
                        break read_rows(file, *stride, width, height).map_err(|e| e.to_string())?;
                    }
                    SurfacePart::Clipboard { .. } => {}
                }
            }
            event = next(&mut open) => match event? {
                DocEvent::Failed { page: p, reason } if p == page => return Err(format!("page {page}: {reason}")),
                DocEvent::Crashed { reason } => return Err(reason),
                _ => {}
            },
            () = tokio::time::sleep(WAIT.saturating_sub(started.elapsed())) => {
                return Err(format!("no page after {} s", WAIT.as_secs()));
            }
        }
    };
    let drawn = asked.elapsed();
    let path = path.unwrap_or_else(|| PathBuf::from(format!("page-{page}.png")));
    write_png(&path, width, height, &rgba).map_err(|e| format!("{}: {e}", path.display()))?;
    writeln!(
        out,
        "{} ({width}x{height}): page {page} of {pages}, opened in {} ms, drawn in {} ms",
        path.display(),
        opened.as_millis(),
        drawn.as_millis()
    )
    .map_err(|e| e.to_string())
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
                page: 3,
                width: 800,
                height: None,
                out: Some("p.png".into())
            })
        );
        assert!(parse("render", &args(&["d1", "0"]), &[]).is_err(), "pages count from 1");
        assert!(parse("render", &args(&["d1"]), &[]).is_err());
        assert!(parse("render", &args(&["d1", "1"]), &[("width".into(), "99999".into())]).is_err());
        assert!(parse("render", &args(&["d1", "1"]), &[("dpi".into(), "2".into())]).is_err());
        assert!(parse("draw", &args(&["d1", "1"]), &[]).is_err());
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
