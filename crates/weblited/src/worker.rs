//! Reading a web page, in a sandbox.
//!
//! A page is a stranger's HTML, so weblited never parses it itself.
//! `weblite-worker`, a separate program, does ([`work`]), in the tightest
//! sandbox: its own user, no network, nowhere to write, capped memory, killed
//! after [`WORKER_TIME`]. It can't fetch, so a page that links style sheets
//! takes two runs: the first says which it needs ([`Answer::Sheets`]), and
//! weblited fetches them and runs it again with them; and once more for
//! each level of sheets those `@import` ([`Answer::Imports`]). What it says is checked
//! like anything untrusted ([`checked`]).
//!
//! An SVG picture is a stranger's file too, so the worker also draws those
//! ([`crate::svg`]), and answers with a PNG.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::{sheets, svg};

/// The most style sheets a page's `<link>`s bring in; the rest are left out.
/// Big sites split theirs up: GitHub's pages link 30, the first 14 of them
/// only colours.
pub const MAX_SHEETS: usize = 64;
/// The biggest style sheet used; a bigger one is left out.
pub const MAX_SHEET_BYTES: usize = 1024 * 1024;
/// The most a page's linked sheets are together, in bytes; those past it are
/// left out.
pub const MAX_SHEETS_BYTES: usize = 8 * 1024 * 1024;
/// The most sheets a page's sheets `@import`, in all; the rest are left out.
pub const MAX_IMPORTS: usize = 16;
/// The most the worker reads: the page, and its sheets escaped as JSON.
pub const MAX_INPUT_BYTES: usize = 64 * 1024 * 1024;
/// The most the worker may answer: a tree must fit in a bus message (4 MB).
pub const MAX_OUTPUT_BYTES: usize = 3 * 1024 * 1024;
/// The longest title kept, in characters.
const MAX_TITLE: usize = 300;
/// The address space the worker may use.
pub const WORKER_MEMORY: u64 = 512 * 1024 * 1024;
/// How long one run may take.
pub const WORKER_TIME: Duration = Duration::from_secs(15);
/// How long drawing one SVG may take.
pub const SVG_TIME: Duration = Duration::from_secs(5);
/// The Unix user the worker runs as, when weblited runs as root: it owns nothing.
pub const WORKER_USER: u32 = 61_021;

/// A page to read.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    /// Where it came from: its links and pictures resolve against it.
    pub url: String,
    /// The character encoding the server named, if it did.
    #[serde(default)]
    pub charset: Option<String>,
    /// It's plain text, to show as it is.
    #[serde(default)]
    pub plain: bool,
    /// The style sheets the worker asked for, by position (`None` for one that
    /// couldn't be had); left out on the first run.
    #[serde(default)]
    pub sheets: Option<Vec<Option<String>>>,
    /// The sheets those `@import` that the worker has asked for so far: each
    /// one's whole address, and its CSS if it could be had.
    #[serde(default)]
    pub imports: Vec<(String, Option<String>)>,
    /// It's an SVG picture, to draw ([`Answer::Picture`]).
    #[serde(default)]
    pub svg: bool,
}

/// The worker's input: `job` as a line of JSON, then the page's bytes.
pub fn input(job: &Job, body: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = serde_json::to_vec(job).map_err(|e| e.to_string())?;
    out.push(b'\n');
    out.extend_from_slice(body);
    Ok(out)
}

/// What [`input`] made, taken apart.
pub fn parse_input(input: &[u8]) -> Result<(Job, &[u8]), String> {
    let end = input.iter().position(|&b| b == b'\n').ok_or("no job")?;
    let job = serde_json::from_slice(&input[..end]).map_err(|e| e.to_string())?;
    Ok((job, &input[end + 1..]))
}

/// `body` as text: by its byte order mark, else the encoding the server named,
/// else the one the page's start names, else UTF-8 (or Windows' Western one,
/// if it isn't UTF-8, as old pages that name none mostly are).
fn text(body: &[u8], charset: Option<&str>) -> String {
    let start = String::from_utf8_lossy(&body[..body.len().min(1024)]).to_ascii_lowercase();
    let named = || {
        let after = start.split_once("charset=")?.1.trim_start_matches(['"', '\'', ' ']);
        after.split(|c: char| !(c.is_ascii_alphanumeric() || "-_:.".contains(c))).next()
    };
    let encoding = charset
        .and_then(|c| encoding_rs::Encoding::for_label(c.as_bytes()))
        .or_else(|| encoding_rs::Encoding::for_label(named()?.as_bytes()))
        .unwrap_or(if std::str::from_utf8(body).is_ok() {
            encoding_rs::UTF_8
        } else {
            encoding_rs::WINDOWS_1252
        });
    encoding.decode(body).0.into_owned()
}

/// What the worker says.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Answer {
    /// The page needs these style sheets first: whole addresses, by position.
    Sheets(Vec<Option<String>>),
    /// Its sheets import these, which it needs too: whole addresses, none of
    /// them asked for before.
    Imports(Vec<String>),
    /// The page.
    Page(Box<simplehtml::Doc>),
    /// The SVG as a PNG, or nothing if it can't be drawn. The worker writes
    /// its bytes as they are, not as JSON.
    #[serde(skip)]
    Picture(Vec<u8>),
}

/// What the worker does with a page's `body`.
pub fn work(job: &Job, body: &[u8]) -> Answer {
    let text = text(body, job.charset.as_deref());
    if job.svg {
        return Answer::Picture(svg::png(&text).unwrap_or_default());
    }
    // Laid out as a page of its own, with flexbox, grid and positioning, which
    // mail doesn't get. This is the one place that says so.
    let page = |html: &str| {
        let limits = simplehtml::Limits {
            inline_svg: crate::embedded::MAX_SVG_BYTES,
            ..simplehtml::Limits::of(simplehtml::Profile::Web)
        };
        let mut doc = simplehtml::normalize_web(html, Some(&job.url), &limits);
        // Its drawings, drawn here: nothing outside the worker reads SVG.
        crate::embedded::draw(&mut doc);
        Answer::Page(Box::new(doc))
    };
    if job.plain {
        let text = text.replace('&', "&amp;").replace('<', "&lt;");
        return page(&format!("<pre>{text}</pre>"));
    }
    let links = sheets::links(&text);
    if links.is_empty() {
        return page(&text);
    }
    let base = simplehtml::url::Base::parse(&job.url);
    let whole = |href: &str| sheets::whole(base.as_ref(), href);
    let Some(css) = &job.sheets else {
        return Answer::Sheets(links.iter().take(MAX_SHEETS).map(|l| whole(&l.href)).collect());
    };
    // Each sheet with what it imports in it, or a list of what's still to fetch.
    let (mut need, mut room) = (Vec::new(), MAX_IMPORTS * MAX_SHEET_BYTES);
    let css: Vec<Option<String>> = links
        .iter()
        .zip(css)
        .map(|(link, css)| {
            let (css, at) = (css.as_ref()?, whole(&link.href)?);
            Some(sheets::with_imports(css, &at, &job.imports, &mut need, &mut room, 0))
        })
        .collect();
    need.truncate(MAX_IMPORTS.saturating_sub(job.imports.len()));
    if need.is_empty() { page(&sheets::inline(&text, &links, &css)) } else { Answer::Imports(need) }
}

/// Have the worker at `program` do `job` with `body` (sandboxed unless `sandboxed` is
/// false, as on a Mac), and check what it says.
pub fn run(program: &Path, job: &Job, body: &[u8], sandboxed: bool) -> Result<Answer, String> {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).current_dir("/");
    if sandboxed {
        use sandbox::{Limit, Sandbox, Spec};
        let limits = vec![
            (Limit::Memory, WORKER_MEMORY),
            (Limit::FileSize, 0),
            (Limit::OpenFiles, 16),
            (Limit::CoreSize, 0),
        ];
        let sb =
            Sandbox::prepare(&Spec::for_helper(program, WORKER_USER, limits)).map_err(|e| e.to_string())?;
        use std::os::unix::process::CommandExt;
        // SAFETY: enter only makes system calls, between fork and exec.
        unsafe { cmd.pre_exec(move || sb.enter()) };
    }
    let (most, time) =
        if job.svg { (webimage::MAX_BYTES, SVG_TIME) } else { (MAX_OUTPUT_BYTES, WORKER_TIME) };
    let input = input(job, body)?;
    if input.len() > MAX_INPUT_BYTES {
        return Err("the page is too big to show".into());
    }
    let mut child = cmd.spawn().map_err(|e| format!("couldn't start weblite-worker: {e}"))?;
    let mut stdin = child.stdin.take().expect("piped");
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let mut stdout = child.stdout.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        (&mut stdout).take(most as u64 + 1).read_to_end(&mut out).map(|_| out)
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < time => std::thread::sleep(Duration::from_millis(2)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("reading it took over {} s", time.as_secs()));
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let _ = writer.join();
    let out = reader.join().map_err(|_| "weblite-worker's reader failed")?.map_err(|e| e.to_string())?;
    // Before the status: a worker cut off at the cap fails writing the rest.
    if out.len() > most {
        return Err("it's too big to show".into());
    }
    if !status.success() {
        return Err(format!("weblite-worker failed ({status})"));
    }
    if job.svg {
        webimage::check(&out).map_err(|e| format!("the SVG can't be drawn: {e}"))?;
        return Ok(Answer::Picture(out));
    }
    checked(&out)
}

/// The worker's answer, if it's one it may give: a valid tree of a web page
/// (never a first-party one), or no more sheets than allowed.
pub fn checked(out: &[u8]) -> Result<Answer, String> {
    let mut answer: Answer =
        serde_json::from_slice(out).map_err(|e| format!("weblite-worker said nonsense: {e}"))?;
    match &mut answer {
        Answer::Sheets(urls) if urls.len() > MAX_SHEETS => {
            return Err("weblite-worker asked for too much".into());
        }
        Answer::Sheets(_) => {}
        Answer::Imports(urls) if urls.is_empty() || urls.len() > MAX_IMPORTS => {
            return Err("weblite-worker asked for too much".into());
        }
        Answer::Imports(_) => {}
        Answer::Picture(_) => return Err("weblite-worker drew a page as a picture".into()),
        Answer::Page(doc) => {
            if doc.profile != simplehtml::Profile::Web {
                doc.demote();
            }
            doc.validate(&simplehtml::Limits::of(simplehtml::Profile::Web))
                .map_err(|e| format!("weblite-worker's tree: {e}"))?;
            if let Some(t) = &mut doc.title {
                *t = t.chars().filter(|c| !c.is_control()).take(MAX_TITLE).collect();
            }
        }
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job() -> Job {
        Job {
            url: "https://a.example/dir/page".into(),
            charset: None,
            plain: false,
            sheets: None,
            imports: Vec::new(),
            svg: false,
        }
    }

    fn doc(a: Answer) -> simplehtml::Doc {
        match a {
            Answer::Page(d) => *d,
            other => panic!("not a page: {other:?}"),
        }
    }

    #[test]
    fn a_page_resolves_its_links_and_has_a_title() {
        let d = doc(work(&job(), b"<title>Hi</title><a href='../x'>x</a>"));
        assert_eq!(d.links, ["https://a.example/x"]);
        assert_eq!(d.title.as_deref(), Some("Hi"));
    }

    #[test]
    fn a_page_with_sheets_asks_for_them_then_uses_them() {
        let html = b"<link rel=stylesheet href=s.css><p>red</p>";
        assert_eq!(work(&job(), html), Answer::Sheets(vec![Some("https://a.example/dir/s.css".into())]));
        let plain = doc(work(&Job { sheets: Some(vec![None]), ..job() }, html));
        let css = Some("p { color: #ff0000 }".to_string());
        let styled = doc(work(&Job { sheets: Some(vec![css]), ..job() }, html));
        assert_ne!(plain.styles, styled.styles);
    }

    #[test]
    fn sheets_linked_by_whole_addresses_are_asked_for() {
        let html = b"<link rel=stylesheet href=https://cdn.example/a.css><link rel=stylesheet href=data:text/css,p{}>";
        let asked = work(&job(), html);
        assert_eq!(asked, Answer::Sheets(vec![Some("https://cdn.example/a.css".into()), None]));
        let sheets = Some(vec![Some("@import 'https://cdn.example/b.css';".to_string()), None]);
        let asked = work(&Job { sheets, ..job() }, html);
        assert_eq!(asked, Answer::Imports(vec!["https://cdn.example/b.css".into()]));
    }

    #[test]
    fn a_page_split_into_many_sheets_gets_them_all() {
        let links = |n: usize| "<link rel=stylesheet href=s.css>".repeat(n);
        for (linked, asked) in [(30, 30), (MAX_SHEETS + 5, MAX_SHEETS)] {
            let Answer::Sheets(urls) = work(&job(), links(linked).as_bytes()) else {
                panic!("asked for nothing")
            };
            assert_eq!(urls.len(), asked);
        }
    }

    #[test]
    fn a_sheet_that_imports_asks_for_those_too() {
        let html = b"<link rel=stylesheet href=css/s.css><p>red</p>";
        let sheets = Some(vec![Some("@import url(more.css); p { margin: 0 }".to_string())]);
        let asked = work(&Job { sheets: sheets.clone(), ..job() }, html);
        assert_eq!(asked, Answer::Imports(vec!["https://a.example/dir/css/more.css".into()]));
        let with = |css: Option<&str>| {
            let imports = vec![("https://a.example/dir/css/more.css".to_string(), css.map(str::to_string))];
            doc(work(&Job { sheets: sheets.clone(), imports, ..job() }, html))
        };
        assert_ne!(with(None).styles, with(Some("p { color: #ff0000 }")).styles);
        // No more than the most there may be, however many are asked for.
        let many: String = (0..40).map(|i| format!("@import '{i}.css';")).collect();
        let Answer::Imports(asked) = work(&Job { sheets: Some(vec![Some(many)]), ..job() }, html) else {
            panic!("asked for nothing")
        };
        assert_eq!(asked.len(), MAX_IMPORTS);
    }

    #[test]
    fn plain_text_is_not_markup() {
        let d = doc(work(&Job { plain: true, ..job() }, b"<a href=x>1 & 2</a>"));
        assert!(d.links.is_empty());
    }

    #[test]
    fn pages_are_read_in_their_encoding() {
        assert_eq!(text("é".as_bytes(), None), "é");
        assert_eq!(text(b"caf\xe9", None), "café");
        assert_eq!(text(b"\xef\xe4", Some("koi8-r")), "ОД");
        assert_eq!(text(b"<meta charset='shift_jis'>\x82\xa0", None), "<meta charset='shift_jis'>あ");
        assert_eq!(text("é".as_bytes(), Some("nonsense")), "é");
    }

    #[test]
    fn the_input_comes_apart_as_it_was_made() {
        let j = Job { url: "https://a.example/\n".into(), ..job() };
        let made = input(&j, b"a\nb").unwrap();
        let (back, body) = parse_input(&made).unwrap();
        assert_eq!((back.url, body), (j.url, &b"a\nb"[..]));
        assert!(parse_input(b"no line").is_err());
    }

    #[test]
    fn an_answer_is_checked() {
        let json = |a: &Answer| serde_json::to_vec(a).unwrap();
        assert!(checked(&json(&work(&job(), b"<p>x"))).is_ok());
        assert!(checked(b"not json").is_err());
        assert!(checked(b"{\"page\":{\"nodes\":7}}").is_err());
        assert!(checked(&json(&Answer::Sheets(vec![None; MAX_SHEETS + 1]))).is_err());
        assert!(checked(&json(&Answer::Imports(vec![String::new(); MAX_IMPORTS + 1]))).is_err());
        assert!(checked(&json(&Answer::Imports(vec![]))).is_err());
        // A worker can't make a page first-party.
        let own = Answer::Page(Box::new(simplehtml::normalize_first_party("<p>x")));
        assert_eq!(doc(checked(&json(&own)).unwrap()).profile, simplehtml::Profile::Untrusted);
        // One it makes from a website stays a web page.
        let job = Job {
            url: "https://harbour.example/".into(),
            charset: None,
            plain: false,
            sheets: None,
            imports: Vec::new(),
            svg: false,
        };
        let web = work(&job, b"<div style='display: flex'><p>a<p>b</div>");
        assert_eq!(doc(checked(&json(&web)).unwrap()).profile, simplehtml::Profile::Web);
    }
}
