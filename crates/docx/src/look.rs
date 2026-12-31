//! How text looks: what `rPr`s say, one over another, and Writer's fonts for the file's.

use std::collections::{BTreeMap, HashMap};

use crate::writing::Look;
use crate::xml::Element;

/// Writer's ink (`styles.ts`), which text with no colour of its own is.
const INK: &str = "#1f2328";
const TEXT: &str = "Carlito";

/// What each of Writer's styles looks like (`STYLES` in `styles.ts`): font, size, bold,
/// italic, colour and line height.
pub const STYLES: [(&str, &str, f32, bool, bool, &str, f32); 8] = [
    ("title", TEXT, 28.0, true, false, INK, 1.0),
    ("subtitle", TEXT, 15.0, false, false, "#59636e", 1.0),
    ("h1", TEXT, 20.0, true, false, "#1a4f8b", 1.0),
    ("h2", TEXT, 15.0, true, false, "#1a4f8b", 1.0),
    ("h3", TEXT, 12.0, true, false, INK, 1.0),
    ("body", TEXT, 11.5, false, false, INK, 1.1),
    ("quote", "Gelasio", 11.5, false, true, "#59636e", 1.15),
    ("code", "Liberation Mono", 10.0, false, false, INK, 1.05),
];

/// How tall `style`'s lines are.
pub fn line_of(style: &str) -> f32 {
    STYLES.iter().find(|s| s.0 == style).map_or(1.1, |s| s.6)
}

/// How far in `style`'s paragraphs are by themselves, in twentieths of a point.
pub fn own_indent(style: &str) -> u32 {
    match style {
        "quote" => 480,
        "code" => 240,
        _ => 0,
    }
}

/// The font Word has that one of Writer's is made to match, or the same one.
pub fn word_font(name: &str) -> &str {
    match name {
        "Carlito" => "Calibri",
        "Caladea" => "Cambria",
        "Gelasio" => "Georgia",
        "Liberation Sans" => "Arial",
        "Liberation Serif" => "Times New Roman",
        "Liberation Mono" => "Courier New",
        "Inter Variable" => "Inter",
        other => other,
    }
}

/// All a run's properties, as far as they're said.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Said {
    pub font: Option<String>,
    size: Option<f32>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    color: Option<String>,
    highlight: Option<String>,
    pub hidden: Option<bool>,
    /// The name of its character style.
    pub raised: Option<bool>,
}

fn hex(v: &str) -> Option<String> {
    (v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("#{}", v.to_ascii_lowercase()))
}

fn marker(name: &str) -> Option<&'static str> {
    Some(match name {
        "yellow" => "#ffff00",
        "green" => "#00ff00",
        "cyan" => "#00ffff",
        "magenta" => "#ff00ff",
        "blue" => "#0000ff",
        "red" => "#ff0000",
        "darkBlue" => "#000080",
        "darkCyan" => "#008080",
        "darkGreen" => "#008000",
        "darkMagenta" => "#800080",
        "darkRed" => "#800000",
        "darkYellow" => "#808000",
        "darkGray" => "#808080",
        "lightGray" => "#c0c0c0",
        "black" => "#000000",
        "white" => "#ffffff",
        _ => return None,
    })
}

impl Said {
    /// It with what `pr`, an `rPr`, says over it.
    pub fn and(mut self, pr: Option<&Element>, theme: &Theme) -> Said {
        let Some(pr) = pr else { return self };
        if let Some(f) = pr.child("rFonts").and_then(|f| theme.font(f)) {
            self.font = Some(f);
        }
        if let Some(n) = pr.child("sz").and_then(|s| s.number("val")) {
            self.size = Some((n / 2.0).clamp(6.0, 75.0));
        }
        for (to, name) in [
            (&mut self.bold, "b"),
            (&mut self.italic, "i"),
            (&mut self.underline, "u"),
            (&mut self.hidden, "vanish"),
        ] {
            *to = pr.flag(name).or(*to);
        }
        self.strike = pr.flag("strike").or_else(|| pr.flag("dstrike")).or(self.strike);
        if let Some(v) = pr.val("vertAlign") {
            self.raised = Some(v != "baseline");
        }
        if let Some(c) = pr.val("color") {
            self.color = hex(c);
        }
        if let Some(fill) = pr.child("shd").and_then(|s| s.attr("fill")) {
            self.highlight = hex(fill).filter(|c| c != "#ffffff");
        }
        if let Some(h) = pr.val("highlight") {
            self.highlight = marker(h).map(str::to_owned);
        }
        self
    }

    /// It in a paragraph of Writer's `style`: only what's unlike it.
    pub fn look(&self, style: &str, link: Option<&str>, fonts: &mut Fonts) -> Look {
        let base = STYLES.iter().find(|s| s.0 == style).unwrap_or(&STYLES[5]);
        // Word's own, for a file that doesn't say.
        let font = fonts.like(self.font.as_deref().unwrap_or("Times New Roman"));
        let size = self.size.unwrap_or(10.0);
        // A link looks like one without saying so.
        let color = self.color.as_deref().filter(|_| link.is_none()).unwrap_or(INK);
        let flag = |is: Option<bool>, usual: bool| (is == Some(true)) != usual;
        let said = |is: Option<bool>, usual: bool| flag(is, usual).then_some(!usual);
        Look {
            font: (font != base.1).then(|| font.to_owned()),
            size: (size != base.2).then_some(size),
            bold: said(self.bold, base.3),
            italic: said(self.italic, base.4),
            underline: said(self.underline.filter(|_| link.is_none()), false),
            strike: said(self.strike, false),
            color: (color != base.5 && link.is_none()).then(|| color.to_owned()),
            highlight: self.highlight.clone(),
            link: link.map(str::to_owned),
        }
    }
}

/// The two fonts a file's theme names.
#[derive(Default)]
pub struct Theme {
    major: Option<String>,
    minor: Option<String>,
}

impl Theme {
    pub fn of(root: Option<&Element>) -> Theme {
        let latin = |which: &str| {
            let face = root?.find(which)?.child("latin")?.attr("typeface")?;
            (!face.is_empty()).then(|| face.to_owned())
        };
        Theme { major: latin("majorFont"), minor: latin("minorFont") }
    }

    /// The font an `rFonts` says, if it does.
    fn font(&self, f: &Element) -> Option<String> {
        let themed = |name| {
            f.attr(name)
                .and_then(|t| if t.starts_with("major") { self.major.clone() } else { self.minor.clone() })
        };
        let named = |name| f.attr(name).filter(|n| !n.is_empty()).map(str::to_owned);
        themed("asciiTheme")
            .or_else(|| named("ascii"))
            .or_else(|| themed("hAnsiTheme"))
            .or_else(|| named("hAnsi"))
    }
}

/// Writer's fonts for those files ask for.
#[derive(Default)]
pub struct Fonts {
    /// What the file says each font is like: `roman`, `swiss` or `modern`.
    families: HashMap<String, String>,
    /// Those there's nothing made to match, with what's used instead.
    pub changed: BTreeMap<String, String>,
}

/// The most fonts told of, and the longest name.
const MOST_FONTS: usize = 50;
const LONGEST_FONT: usize = 100;

impl Fonts {
    pub fn of(table: Option<&Element>) -> Fonts {
        let all = table.into_iter().flat_map(|t| t.all("font"));
        let family = |f: &Element| Some((f.attr("name")?.to_owned(), f.val("family")?.to_owned()));
        Fonts { families: all.filter_map(family).collect(), changed: BTreeMap::new() }
    }

    pub fn like(&mut self, name: &str) -> &'static str {
        match name {
            "Calibri" | "Calibri Light" | "Carlito" => return "Carlito",
            "Cambria" | "Caladea" => return "Caladea",
            "Georgia" | "Gelasio" => return "Gelasio",
            "Arial" | "Helvetica" | "Liberation Sans" => return "Liberation Sans",
            "Times New Roman" | "Times" | "Liberation Serif" => return "Liberation Serif",
            "Courier New" | "Courier" | "Liberation Mono" => return "Liberation Mono",
            "Inter" | "Inter Variable" => return "Inter Variable",
            "Space Grotesk" => return "Space Grotesk",
            "Space Mono" => return "Space Mono",
            _ => {}
        }
        let lower = name.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
        let to = match self.families.get(name).map(String::as_str) {
            _ if has(&["mono", "consol", "courier", "menlo", "code"]) => "Liberation Mono",
            Some("roman") => "Liberation Serif",
            Some("modern") => "Liberation Mono",
            Some("swiss") => "Liberation Sans",
            _ if has(&["sans", "aptos", "grotesk", "gothic"]) => "Liberation Sans",
            _ if has(&[
                "serif",
                "garamond",
                "palatino",
                "antiqua",
                "bookman",
                "century",
                "baskerville",
                "roman",
            ]) =>
            {
                "Liberation Serif"
            }
            _ => "Liberation Sans",
        };
        if self.changed.len() < MOST_FONTS {
            let name = name.chars().filter(|c| !c.is_control()).take(LONGEST_FONT).collect();
            self.changed.insert(name, to.to_owned());
        }
        to
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writer's own table, which the one here has to be the same as.
    #[test]
    fn styles_are_writers() {
        let ts =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/writer/src/styles.ts"))
                .unwrap();
        for (id, font, size, bold, italic, color, line) in STYLES {
            let row = ts.lines().find(|l| l.starts_with(&format!("  {id}: {{ name:"))).unwrap();
            let font = if font == TEXT { "font: TEXT".into() } else { format!("font: \"{font}\"") };
            let color = if color == INK { "color: INK".into() } else { format!("color: \"{color}\"") };
            for part in [font, color, format!("size: {size}"), format!("line: {line}")] {
                assert!(row.contains(&part), "{id}: {part}");
            }
            assert_eq!((row.contains("bold: true"), row.contains("italic: true")), (bold, italic), "{id}");
        }
    }

    #[test]
    fn fonts_are_the_nearest_there_are() {
        let table = Element::parse(b"<f><font name='Sabon'><family val='roman'/></font></f>").unwrap();
        let mut f = Fonts::of(Some(&table));
        let got = ["Calibri", "Sabon", "Consolas", "EB Garamond", "Aptos"].map(|n| f.like(n));
        assert_eq!(
            got,
            ["Carlito", "Liberation Serif", "Liberation Mono", "Liberation Serif", "Liberation Sans"]
        );
        assert_eq!(f.changed.len(), 4, "Calibri's is made to match it");
    }
}
