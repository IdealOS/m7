//! What a printer says about itself (the answer to IPP's Get-Printer-Attributes), as
//! far as printing needs it.

use ipp::attribute::IppAttributes;
use ipp::model::DelimiterTag;
use ipp::value::IppValue;

/// The format every printer here is sent.
pub const PWG_RASTER: &str = "image/pwg-raster";

/// What to ask a printer for.
pub const ATTRIBUTES: &[&str] = &[
    "printer-make-and-model",
    "printer-state",
    "printer-state-reasons",
    "operations-supported",
    "copies-supported",
    "printer-resolution-supported",
    "document-format-supported",
    "pwg-raster-document-type-supported",
    "pwg-raster-document-resolution-supported",
    "pwg-raster-document-sheet-back",
    "media-default",
    "media-ready",
    "media-supported",
    "media-top-margin-supported",
    "media-bottom-margin-supported",
    "media-left-margin-supported",
    "media-right-margin-supported",
    "sides-supported",
    "job-creation-attributes-supported",
];

/// IPP operations a printer may offer, by number.
const CREATE_JOB: i32 = 0x05;
const SEND_DOCUMENT: i32 = 0x06;
/// The most paper sizes read. The Brothers here list about 30.
const MAX_MEDIA: usize = 200;

/// How the back of a two-sided sheet must be sent, for the printer to put it the
/// right way up (`pwg-raster-document-sheet-back`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SheetBack {
    #[default]
    Normal,
    /// Mirrored over one axis.
    Flipped,
    /// Turned half round when the sheet turns over its long edge.
    Rotated,
    /// Turned half round when the sheet turns over its short edge.
    ManualTumble,
}

/// A paper size. Lengths are hundredths of a millimetre, as IPP has them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Media {
    /// Its PWG name: "na_letter_8.5x11in".
    pub name: String,
    pub width: u32,
    pub height: u32,
}

impl Media {
    /// Read a size from its PWG name (PWG 5101.1), which ends in it: "iso_a4_210x297mm".
    pub fn named(name: &str) -> Option<Media> {
        let (_, size) = name.rsplit_once('_')?;
        let (size, unit) = match (size.strip_suffix("in"), size.strip_suffix("mm")) {
            (Some(s), _) => (s, 2540.0),
            (_, Some(s)) => (s, 100.0),
            _ => return None,
        };
        let (w, h) = size.split_once('x')?;
        let length = |s: &str| {
            let v = s.parse::<f64>().ok()? * unit;
            // Up to 2 m: longer than any sheet.
            (100.0..=200_000.0).contains(&v).then(|| v.round() as u32)
        };
        Some(Media { name: name.to_owned(), width: length(w)?, height: length(h)? })
    }
}

/// What a printer takes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Printer {
    /// Its make and model.
    pub name: String,
    pub formats: Vec<String>,
    /// The raster it takes: `sgray_8`, `srgb_8`, and others not used here.
    pub raster_types: Vec<String>,
    /// The resolutions it takes raster at, the same both ways, in dots an inch.
    pub dpi: Vec<u32>,
    /// The resolutions a job may name. Not always all of `dpi`.
    pub job_dpi: Vec<u32>,
    pub sheet_back: SheetBack,
    pub media_default: Option<Media>,
    /// The paper loaded, if it knows.
    pub media_ready: Vec<Media>,
    /// Every size it takes, besides custom ones.
    pub media: Vec<Media>,
    /// The widest margin it can't print in, on any side.
    pub margin: u32,
    /// "one-sided", "two-sided-long-edge", "two-sided-short-edge".
    pub sides: Vec<String>,
    /// The attributes a job may set.
    pub job_attributes: Vec<String>,
    /// The most copies it makes of a job itself: 1 if it doesn't.
    pub copies: u32,
    /// Whether a job can be made before it's sent, so its number is known from the
    /// start (Create-Job and Send-Document).
    pub makes_jobs: bool,
    /// Whether it has stopped, and needs someone to see to it.
    pub stopped: bool,
    /// What it says about itself ("media-empty-error", "toner-low-warning").
    pub reasons: Vec<String>,
}

/// What a printer's reason means, in words.
pub fn problem(reason: &str) -> String {
    let what = ["-error", "-warning", "-report"].iter().find_map(|end| reason.strip_suffix(end));
    match what.unwrap_or(reason) {
        "media-empty" | "media-needed" | "input-tray-missing" => "out of paper".into(),
        "media-low" => "paper is low".into(),
        "media-jam" => "paper is jammed".into(),
        "door-open" | "cover-open" | "interlock-open" => "a door is open".into(),
        "toner-empty" | "marker-supply-empty" => "out of toner or ink".into(),
        "toner-low" | "marker-supply-low" => "toner or ink is low".into(),
        "output-area-full" | "output-tray-missing" => "the output tray is full".into(),
        "paused" | "moving-to-paused" => "paused".into(),
        "shutdown" => "off".into(),
        // Its own word, cut short: it's shown to people.
        other => other.replace('-', " ").chars().take(60).collect(),
    }
}

/// Whether a reason keeps it from printing, and isn't just something to know.
pub fn stops(reason: &str) -> bool {
    let minor = reason.ends_with("-warning") || reason.ends_with("-report");
    !(minor || reason.contains("low") || reason.contains("almost"))
}

impl Printer {
    /// Read a printer's answer.
    pub fn read(answer: &IppAttributes) -> Printer {
        let get = |name: &str| -> Vec<&IppValue> {
            let group = answer.first_of(DelimiterTag::PrinterAttributes);
            match group.and_then(|g| g.get(name)).map(|a| a.value()) {
                Some(IppValue::Array(all)) => all.iter().collect(),
                Some(one) => vec![one],
                None => Vec::new(),
            }
        };
        let words = |name: &str| -> Vec<String> { get(name).into_iter().filter_map(text).collect() };
        let media = |name: &str| {
            let names = words(name).into_iter().filter(|m| !m.starts_with("custom_"));
            names.filter_map(|m| Media::named(&m)).take(MAX_MEDIA).collect::<Vec<_>>()
        };
        let operations: Vec<i32> = get("operations-supported").into_iter().filter_map(code).collect();
        let resolutions = |name: &str| get(name).into_iter().filter_map(dpi).collect::<Vec<_>>();
        let margins = ["top", "bottom", "left", "right"].map(|side| {
            // A printer that can print without margins lists 0 beside what it does usually.
            let all = get(&format!("media-{side}-margin-supported"));
            all.into_iter().filter_map(number).max().unwrap_or(0)
        });
        Printer {
            name: words("printer-make-and-model").into_iter().next().unwrap_or("the printer".into()),
            formats: words("document-format-supported"),
            raster_types: words("pwg-raster-document-type-supported"),
            dpi: resolutions("pwg-raster-document-resolution-supported"),
            job_dpi: resolutions("printer-resolution-supported"),
            sheet_back: match words("pwg-raster-document-sheet-back").first().map(String::as_str) {
                Some("flipped") => SheetBack::Flipped,
                Some("rotated") => SheetBack::Rotated,
                Some("manual-tumble") => SheetBack::ManualTumble,
                _ => SheetBack::Normal,
            },
            media_default: media("media-default").into_iter().next(),
            media_ready: media("media-ready"),
            media: media("media-supported"),
            copies: match get("copies-supported").first() {
                Some(IppValue::RangeOfInteger { max, .. }) => u32::try_from(*max).unwrap_or(1).clamp(1, 999),
                _ => 1,
            },
            makes_jobs: [CREATE_JOB, SEND_DOCUMENT].iter().all(|o| operations.contains(o)),
            stopped: get("printer-state").first().and_then(|v| code(v)) == Some(5),
            margin: margins.into_iter().max().unwrap_or(0).min(5000),
            sides: words("sides-supported"),
            job_attributes: words("job-creation-attributes-supported"),
            reasons: words("printer-state-reasons").into_iter().filter(|r| r != "none").collect(),
        }
    }
}

fn text(v: &IppValue) -> Option<String> {
    let s = match v {
        IppValue::Keyword(s) => s.as_str(),
        IppValue::MimeMediaType(s) => s.as_str(),
        IppValue::NameWithoutLanguage(s) => s.as_str(),
        IppValue::TextWithoutLanguage(s) => s.as_ref(),
        _ => return None,
    };
    // Shown to people: nothing that could steer a terminal.
    Some(s.chars().filter(|c| !c.is_control()).collect())
}

fn code(v: &IppValue) -> Option<i32> {
    match v {
        IppValue::Enum(n) => Some(*n),
        _ => None,
    }
}

fn number(v: &IppValue) -> Option<u32> {
    match v {
        IppValue::Integer(n) => u32::try_from(*n).ok(),
        _ => None,
    }
}

fn dpi(v: &IppValue) -> Option<u32> {
    match v {
        // Units 3 is dots an inch; 4, dots a centimetre, isn't used by any printer.
        IppValue::Resolution { cross_feed, feed, units: 3 } if cross_feed == feed => {
            u32::try_from(*feed).ok().filter(|d| (72..=2400).contains(d))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_printers_reasons_are_put_in_words() {
        assert_eq!(problem("media-empty-error"), "out of paper");
        assert_eq!(problem("marker-waste-almost-full-report"), "marker waste almost full");
        assert_eq!(problem("toner-low-warning"), "toner or ink is low");
        for (reason, does) in [
            ("media-empty-error", true),
            ("media-jam", true),
            ("door-open-report", false),
            ("toner-low-warning", false),
            ("toner-low", false),
        ] {
            assert_eq!(stops(reason), does, "{reason}");
        }
    }

    #[test]
    fn a_papers_size_is_in_its_name() {
        let letter = Media::named("na_letter_8.5x11in").unwrap();
        assert_eq!((letter.width, letter.height), (21590, 27940));
        let a4 = Media::named("iso_a4_210x297mm").unwrap();
        assert_eq!((a4.width, a4.height), (21000, 29700));
        assert_eq!(Media::named("na_index-4x6_4x6in").unwrap().height, 15240);
        for bad in ["letter", "auto", "x_y", "a_0x0mm", "a_1e9x2in", "a_nanxnanmm", "a_-5x5in"] {
            assert_eq!(Media::named(bad), None, "{bad}");
        }
    }
}
