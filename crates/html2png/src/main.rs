//! `html2png`: draw an HTML file, a web page or an email to a PNG, with
//! simplehtml on the CPU. Run `html2png --help` for its options.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use mail_parser::MimeHeaders;
use simplehtml::pictures::load_all;
use simplehtml::{Doc, Limits, Profile, Rgba};
use simplehtml_paint::{Painter, Pictures, View, encode_png};
use simplehtml_pictures::{Loader, MOST_PICTURES, Remote};

const HELP: &str = "\
html2png: draw an HTML file, a web page or an email to a PNG.

Usage: html2png [options] INPUT

INPUT is an .html file, an .eml file (the email's HTML part, with its
attached pictures), an http: or https: URL, or - for HTML on stdin.

Options:
  -o, --output FILE   Where to write the PNG (default: INPUT's name with
                      .png, in this folder; page.png for a URL or stdin)
  --width PX          The view's width in CSS pixels (default 600, as
                      mail apps show email). A page that can't be that
                      narrow is drawn smaller to fit.
  --scale N           Device pixels per CSS pixel (default 1; 2 for Retina)
  --height PX         Draw only the top PX CSS pixels (default: the whole
                      page, up to 16384)
  --full-page         The whole page (the default)
  --dark              Turn a light page dark, as for a dark theme
  --pictures MODE     embedded: data: URLs, an email's attachments, and a
                      first-party page's local files (the default);
                      on: those and pictures from the web too;
                      off: none, boxes instead
  --profile P         untrusted (the default: email, the web) or
                      first-party (your own pages: their local pictures
                      load, and app: links are kept)
  --dump              Print the page's box tree (nodes and their styles)
  --dump-paints       Print the layout's paint list
  -h, --help          This help
";

/// The tallest page drawn, in CSS pixels.
const MOST_HEIGHT: f32 = 16384.0;
/// The biggest page or email read, in bytes.
const MOST_INPUT: u64 = 32 << 20;

#[derive(Clone, Copy, PartialEq, Debug)]
enum PictureMode {
    Off,
    Embedded,
    On,
}

#[derive(Debug)]
struct Options {
    input: String,
    output: Option<PathBuf>,
    width: f32,
    scale: f32,
    height: Option<f32>,
    dark: bool,
    pictures: PictureMode,
    profile: Profile,
    dump: bool,
    dump_paints: bool,
}

fn parse(args: impl IntoIterator<Item = String>) -> Result<Options, String> {
    let mut o = Options {
        input: String::new(),
        output: None,
        width: 600.0,
        scale: 1.0,
        height: None,
        dark: false,
        pictures: PictureMode::Embedded,
        profile: Profile::Untrusted,
        dump: false,
        dump_paints: false,
    };
    let mut input = None;
    let mut args = args.into_iter();
    let number = |name: &str, v: Option<String>, lo: f32, hi: f32| -> Result<f32, String> {
        let v = v.ok_or(format!("{name} needs a number"))?;
        match v.parse::<f32>() {
            Ok(n) if (lo..=hi).contains(&n) => Ok(n),
            _ => Err(format!("{name}: {v:?} isn't a number from {lo} to {hi}")),
        }
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Err(String::new()),
            "-o" | "--output" => o.output = Some(args.next().ok_or("--output needs a file")?.into()),
            "--width" => o.width = number("--width", args.next(), 1.0, 8192.0)?,
            "--scale" => o.scale = number("--scale", args.next(), 0.25, 8.0)?,
            "--height" => o.height = Some(number("--height", args.next(), 1.0, MOST_HEIGHT)?),
            "--full-page" => o.height = None,
            "--dark" => o.dark = true,
            "--dump" => o.dump = true,
            "--dump-paints" => o.dump_paints = true,
            "--pictures" => {
                o.pictures = match args.next().as_deref() {
                    Some("off") => PictureMode::Off,
                    Some("embedded") => PictureMode::Embedded,
                    Some("on") => PictureMode::On,
                    other => return Err(format!("--pictures is off, embedded or on, not {other:?}")),
                }
            }
            "--profile" => {
                o.profile = match args.next().as_deref() {
                    Some("untrusted") => Profile::Untrusted,
                    Some("first-party") => Profile::FirstParty,
                    other => return Err(format!("--profile is untrusted or first-party, not {other:?}")),
                }
            }
            a if a.starts_with('-') && a != "-" => return Err(format!("no option {a}")),
            _ if input.is_some() => return Err("only one INPUT".into()),
            _ => input = Some(arg),
        }
    }
    o.input = input.ok_or("no INPUT")?;
    Ok(o)
}

/// A page to draw: its HTML, where it's from, and an email's pictures.
struct Page {
    html: String,
    /// A web page's URL, for its relative links and pictures.
    url: Option<String>,
    /// The folder a file is in, for a first-party page's pictures.
    folder: Option<PathBuf>,
    attachments: Vec<Attachment>,
}

/// An email part by its Content-ID: the ID and the part's bytes.
type Attachment = (String, Vec<u8>);

fn is_url(input: &str) -> bool {
    let lower = input.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn read(input: &str) -> Result<Page, String> {
    if is_url(input) {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(30)))
            .build()
            .into();
        let mut response = agent.get(input).call().map_err(|e| format!("{input}: {e}"))?;
        let html = response
            .body_mut()
            .with_config()
            .limit(MOST_INPUT)
            .read_to_string()
            .map_err(|e| format!("{input}: {e}"))?;
        return Ok(Page { html, url: Some(input.into()), folder: None, attachments: Vec::new() });
    }
    let bytes = if input == "-" {
        use std::io::Read;
        let mut bytes = Vec::new();
        std::io::stdin().take(MOST_INPUT).read_to_end(&mut bytes).map_err(|e| format!("stdin: {e}"))?;
        bytes
    } else {
        let size = std::fs::metadata(input).map_err(|e| format!("{input}: {e}"))?.len();
        if size > MOST_INPUT {
            return Err(format!("{input}: {size} bytes is more than {MOST_INPUT}"));
        }
        std::fs::read(input).map_err(|e| format!("{input}: {e}"))?
    };
    let folder = Path::new(input).parent().map(Path::to_path_buf);
    if input.to_ascii_lowercase().ends_with(".eml") {
        let (html, attachments) = email(&bytes).ok_or(format!("{input}: not an email with text in it"))?;
        return Ok(Page { html, url: None, folder, attachments });
    }
    Ok(Page {
        html: String::from_utf8_lossy(&bytes).into_owned(),
        url: None,
        folder,
        attachments: Vec::new(),
    })
}

/// An email's HTML (or its plain text made HTML), and its parts that
/// have a Content-ID, for `cid:` pictures.
fn email(raw: &[u8]) -> Option<(String, Vec<Attachment>)> {
    let message = mail_parser::MessageParser::default().parse(raw)?;
    // A plain-text email comes as HTML too, its text escaped.
    let html = message.body_html(0)?.into_owned();
    let attachments = message
        .parts
        .iter()
        .filter_map(|part| {
            Some((part.content_id()?.trim_matches(['<', '>']).to_string(), part.contents().to_vec()))
        })
        .collect();
    Some((html, attachments))
}

fn normalize(page: &Page, profile: Profile) -> Doc {
    match (profile, &page.url) {
        (Profile::Untrusted, Some(url)) => {
            simplehtml::normalize_at(&page.html, Some(url), &Limits::default())
        }
        _ => simplehtml::normalize_profile(&page.html, profile),
    }
}

fn pictures(doc: &Doc, page: Page, o: &Options) -> Pictures {
    if o.pictures == PictureMode::Off {
        return Pictures::default();
    }
    let mut loader = Loader::with_attachments(page.attachments);
    loader.base = page.folder;
    loader.remote = if o.pictures == PictureMode::On { Remote::Always } else { Remote::Never };
    Pictures::new(&load_all(doc, &loader, MOST_PICTURES))
}

fn output(o: &Options) -> PathBuf {
    if let Some(path) = &o.output {
        return path.clone();
    }
    if o.input == "-" || is_url(&o.input) {
        return "page.png".into();
    }
    let stem = Path::new(&o.input).file_stem().map_or("page".into(), |s| s.to_string_lossy().into_owned());
    format!("{stem}.png").into()
}

fn run(o: &Options) -> Result<(), String> {
    let page = read(&o.input)?;
    let doc = normalize(&page, o.profile);
    if o.dump {
        print!("{}", doc.dump(doc.band(o.width)));
    }
    let pictures = pictures(&doc, page, o);
    let mut painter = Painter::new();
    let (mut laid, zoom) = painter.fit(&doc, o.width, &pictures);
    if o.dump_paints {
        print!("{}", laid.dump());
    }
    if laid.truncated {
        eprintln!("html2png: the page is too big to lay out whole; the rest is left out");
    }
    let mut view = View { scale: o.scale * zoom, ..View::default() };
    if o.dark {
        use simplehtml::theme::{dark_fill, dark_paint};
        laid.paints = laid.paints.iter().map(dark_paint).collect();
        laid.background = dark_fill(laid.background);
        view.background = dark_fill(Rgba([255, 255, 255, 255]));
    }
    let full = (laid.height * zoom).min(MOST_HEIGHT);
    let height = o.height.map_or(full, |h| h.min(full)).max(1.0);
    let px = |v: f32| (v * o.scale).ceil().max(1.0) as u32;
    let mut pixmap = simplehtml_paint::tiny_skia::Pixmap::new(px(o.width), px(height)).ok_or(format!(
        "{} x {} pixels is too big to draw",
        px(o.width),
        px(height)
    ))?;
    painter.paint(&laid, &pictures, view, &mut pixmap.as_mut());
    let path = output(o);
    std::fs::write(&path, encode_png(pixmap.as_ref())).map_err(|e| format!("{}: {e}", path.display()))?;
    eprintln!("html2png: wrote {} ({} x {})", path.display(), pixmap.width(), pixmap.height());
    Ok(())
}

fn main() -> ExitCode {
    let options = match parse(std::env::args().skip(1)) {
        Ok(o) => o,
        Err(e) if e.is_empty() => {
            print!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("html2png: {e}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };
    match run(&options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("html2png: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &str) -> Result<Options, String> {
        parse(a.split_whitespace().map(String::from))
    }

    #[test]
    fn options_parse_and_bad_ones_are_named() {
        let o =
            args("--width 400 --scale 2 --height 300 --dark --pictures off --profile first-party in.html")
                .unwrap();
        assert_eq!((o.width, o.scale, o.height, o.dark), (400.0, 2.0, Some(300.0), true));
        assert_eq!(
            (o.pictures, o.profile, o.input.as_str()),
            (PictureMode::Off, Profile::FirstParty, "in.html")
        );
        let o = args("mail.eml").unwrap();
        assert_eq!((o.width, o.pictures, o.profile), (600.0, PictureMode::Embedded, Profile::Untrusted));
        assert_eq!(output(&o), PathBuf::from("mail.png"));
        assert_eq!(output(&args("https://example.com/").unwrap()), PathBuf::from("page.png"));
        assert!(args("--width wide x.html").unwrap_err().contains("--width"));
        assert!(args("--pictures maybe x.html").unwrap_err().contains("--pictures"));
        assert!(args("--frobnicate x.html").unwrap_err().contains("--frobnicate"));
        assert_eq!(args("").unwrap_err(), "no INPUT");
        assert_eq!(args("-h").unwrap_err(), "");
    }

    #[test]
    fn an_emails_html_and_its_pictures_by_content_id() {
        let raw = b"From: a@example.com\r\nSubject: Hi\r\nMIME-Version: 1.0\r\n\
Content-Type: multipart/related; boundary=\"b\"\r\n\r\n--b\r\n\
Content-Type: text/html; charset=utf-8\r\n\r\n<p>Hi <img src=\"cid:logo@x\"></p>\r\n--b\r\n\
Content-Type: image/gif\r\nContent-ID: <logo@x>\r\nContent-Transfer-Encoding: base64\r\n\r\n\
R0lGODlhAQABAIAAAP///wAAACwAAAAAAQABAAACAkQBADs=\r\n--b--\r\n";
        let (html, attachments) = email(raw).unwrap();
        assert!(html.contains("cid:logo@x"), "{html}");
        assert_eq!(attachments.len(), 1);
        assert_eq!(attachments[0].0, "logo@x");
        assert!(attachments[0].1.starts_with(b"GIF89a"));
        let plain = b"Subject: Plain\r\n\r\nJust <text> & more\r\n";
        let (html, _) = email(plain).unwrap();
        assert!(html.contains("Just &lt;text"), "escaped: {html}");
    }
}
