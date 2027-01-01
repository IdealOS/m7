//! A [`Workbook`] as a file.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use crate::chart;
use crate::look::Look;
use crate::read::{Cell, POINTS, Sheet, Value, WIDTH, Workbook, letters, place};

pub(crate) const HEAD: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;
const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
pub(crate) const LINK: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub(crate) const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006";
const TYPE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml";
const DRAWN: &str = "application/vnd.openxmlformats-officedocument.drawing";
/// Functions newer than the format, which Excel knows only by a longer name.
const NEWER: [&str; 6] = ["CONCAT", "TEXTJOIN", "IFS", "IFNA", "XLOOKUP", "DAYS"];

/// How wide a column is unless it says, in characters: 96 pixels, as in Sheets.
const USUAL: u32 = 13;

/// `book` as an Excel file.
pub fn write(book: &Workbook) -> Vec<u8> {
    // A file has one sheet at least.
    let none = [Sheet::default()];
    let parts = parts(if book.sheets.is_empty() { &none } else { &book.sheets });
    ooxml::packed(parts.iter().map(|(name, text)| (&**name, text.as_bytes())))
}

/// The parts of the file `sheets` make, each with its name, in the order they go in it.
fn parts(sheets: &[Sheet]) -> Vec<(String, String)> {
    let mut looks = Looks::default();
    let pages: Vec<String> = sheets.iter().map(|s| page(s, &mut looks)).collect();
    let (mut types, mut links, mut tabs) = (String::new(), String::new(), String::new());
    let mut taken = HashSet::new();
    // What's drawn on them: the parts, and how many charts there are so far.
    let (mut drawn, mut charts) = (Vec::new(), 1);
    for (i, s) in sheets.iter().enumerate() {
        let n = i + 1;
        let mut name = sheet_name(&s.name);
        // No two can be the same, in capitals or not.
        for more in n.. {
            if taken.insert(name.to_lowercase()) {
                break;
            }
            name = format!("Sheet{more}");
        }
        let _ = write!(
            types,
            r#"<Override PartName="/xl/worksheets/sheet{n}.xml" ContentType="{TYPE}.worksheet+xml"/>"#
        );
        let _ = write!(
            links,
            r#"<Relationship Id="rId{n}" Type="{LINK}/worksheet" Target="worksheets/sheet{n}.xml"/>"#
        );
        let _ = write!(tabs, r#"<sheet name="{}" sheetId="{n}" r:id="rId{n}"/>"#, escaped(&name));
        if s.charts.is_empty() {
            continue;
        }
        let _ =
            write!(types, r#"<Override PartName="/xl/drawings/drawing{n}.xml" ContentType="{DRAWN}+xml"/>"#);
        drawn.push((
            format!("xl/worksheets/_rels/sheet{n}.xml.rels"),
            format!(
                r#"{HEAD}<Relationships xmlns="{PACKAGE}/relationships"><Relationship Id="rId1" Type="{LINK}/drawing" Target="../drawings/drawing{n}.xml"/></Relationships>"#
            ),
        ));
        drawn.push((format!("xl/drawings/drawing{n}.xml"), chart::drawing(&s.charts, charts)));
        drawn.push((format!("xl/drawings/_rels/drawing{n}.xml.rels"), chart::links(s.charts.len(), charts)));
        for c in &s.charts {
            let _ = write!(
                types,
                r#"<Override PartName="/xl/charts/chart{charts}.xml" ContentType="{DRAWN}ml.chart+xml"/>"#
            );
            drawn.push((format!("xl/charts/chart{charts}.xml"), chart::part(c, s, &name)));
            charts += 1;
        }
    }
    let last = sheets.len() + 1;
    let mut out = vec![
        (
            "[Content_Types].xml".to_owned(),
            format!(
                r#"{HEAD}<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="{TYPE}.sheet.main+xml"/>{types}<Override PartName="/xl/styles.xml" ContentType="{TYPE}.styles+xml"/></Types>"#
            ),
        ),
        (
            "_rels/.rels".to_owned(),
            format!(
                r#"{HEAD}<Relationships xmlns="{PACKAGE}/relationships"><Relationship Id="rId1" Type="{LINK}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
            ),
        ),
        (
            "xl/workbook.xml".to_owned(),
            // Excel works everything out again when it opens it.
            format!(
                r#"{HEAD}<workbook xmlns="{MAIN}" xmlns:r="{LINK}"><bookViews><workbookView/></bookViews><sheets>{tabs}</sheets><calcPr fullCalcOnLoad="1"/></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels".to_owned(),
            format!(
                r#"{HEAD}<Relationships xmlns="{PACKAGE}/relationships">{links}<Relationship Id="rId{last}" Type="{LINK}/styles" Target="styles.xml"/></Relationships>"#
            ),
        ),
        ("xl/styles.xml".to_owned(), styles(&looks.all)),
    ];
    out.extend(pages.into_iter().enumerate().map(|(i, p)| (format!("xl/worksheets/sheet{}.xml", i + 1), p)));
    out.extend(drawn);
    out
}

/// The looks of all the sheets' cells, each once.
struct Looks {
    all: Vec<Look>,
    /// Where each is in `all`, by all it says.
    found: HashMap<String, usize>,
}

impl Looks {
    /// The number of `look`, which is put in if it isn't there.
    fn number(&mut self, look: &Look) -> usize {
        *self.found.entry(format!("{look:?}")).or_insert_with(|| {
            self.all.push(look.clone());
            self.all.len() - 1
        })
    }
}

impl Default for Looks {
    fn default() -> Looks {
        // The first is how a cell usually looks.
        Looks { all: vec![Look::default()], found: HashMap::new() }
    }
}

/// `s`'s own part.
fn page(s: &Sheet, looks: &mut Looks) -> String {
    let rows = rows(s, looks);
    let mut cols = String::new();
    let named = s.widths.keys().chain(s.columns.keys());
    let mut all: Vec<(u32, &String)> =
        named.filter_map(|name| Some((place(&format!("{name}1"))?.1, name))).collect();
    all.sort_unstable();
    all.dedup();
    for (col, name) in all {
        let w = s.widths.get(name).copied().unwrap_or(WIDTH);
        let (n, w) = (col + 1, f64::from(w.saturating_sub(5)) / 7.0);
        let style = s.columns.get(name).map(|l| format!(r#" style="{}""#, looks.number(l)));
        let style = style.unwrap_or_default();
        let _ = write!(cols, r#"<col min="{n}" max="{n}" width="{w:.4}"{style} customWidth="1"/>"#);
    }
    if !cols.is_empty() {
        cols = format!("<cols>{cols}</cols>");
    }
    format!(
        r#"{HEAD}<worksheet xmlns="{MAIN}" xmlns:r="{LINK}">{}<sheetFormatPr defaultColWidth="{USUAL}" defaultRowHeight="15"/>{cols}<sheetData>{rows}</sheetData>{}{}</worksheet>"#,
        frozen(s),
        merged(s),
        if s.charts.is_empty() { "" } else { r#"<drawing r:id="rId1"/>"# }
    )
}

/// The blocks of `s` that are merged.
fn merged(s: &Sheet) -> String {
    let all = s.merged.iter().filter(|(a, b)| place(a).is_some() && place(b).is_some());
    let all: Vec<String> = all.map(|(a, b)| format!(r#"<mergeCell ref="{a}:{b}"/>"#)).collect();
    if all.is_empty() {
        return String::new();
    }
    format!(r#"<mergeCells count="{}">{}</mergeCells>"#, all.len(), all.concat())
}

/// The view of `s`, if some of it stays in view while the rest scrolls.
fn frozen(s: &Sheet) -> String {
    let of = |kind: &str| s.frozen.get(kind).copied().unwrap_or(0);
    let (rows, cols) = (of("rows"), of("cols"));
    let (mut splits, mut pane) = (String::new(), "bottomRight");
    if cols > 0 {
        let _ = write!(splits, r#" xSplit="{cols}""#);
    } else {
        pane = "bottomLeft";
    }
    if rows > 0 {
        let _ = write!(splits, r#" ySplit="{rows}""#);
    } else {
        pane = "topRight";
    }
    if splits.is_empty() {
        return String::new();
    }
    let first = format!("{}{}", letters(cols), rows + 1);
    format!(
        r#"<sheetViews><sheetView workbookViewId="0"><pane{splits} topLeftCell="{first}" activePane="{pane}" state="frozen"/><selection pane="{pane}"/></sheetView></sheetViews>"#
    )
}

/// The rows, with each look they use put in `looks`.
fn rows(s: &Sheet, looks: &mut Looks) -> String {
    let mut all: Vec<((u32, u32), &str)> =
        s.cells.keys().chain(s.looks.keys()).filter_map(|n| Some((place(n)?, n.as_str()))).collect();
    // A row that's only as tall as it's set to be has none.
    all.extend(s.heights.keys().filter_map(|n| Some(((n.checked_sub(1)?, 0), ""))));
    all.sort_unstable();
    all.dedup();
    let mut out = String::new();
    let mut open = None;
    for ((row, col), name) in all {
        if open != Some(row) {
            out += if open.is_some() { "</row>" } else { "" };
            let _ = write!(out, r#"<row r="{}""#, row + 1);
            if let Some(h) = s.heights.get(&(row + 1)) {
                let _ = write!(out, r#" ht="{}" customHeight="1""#, f64::from(*h) * POINTS);
            }
            out.push('>');
            open = Some(row);
        }
        if name.is_empty() {
            continue;
        }
        let _ = write!(out, r#"<c r="{}{}""#, letters(col), row + 1);
        // One that doesn't say has the usual look, whatever its column's is.
        if let Some(look) = s.looks.get(name).or_else(|| s.columns.get(&letters(col))) {
            let _ = write!(out, r#" s="{}""#, looks.number(look));
        }
        out += &s.cells.get(name).map_or("/>".to_owned(), cell);
    }
    out + if open.is_some() { "</row>" } else { "" }
}

/// The rest of a `c` with `cell` in it.
fn cell(cell: &Cell) -> String {
    let formula = cell.formula.as_deref().and_then(|f| f.strip_prefix('='));
    let f = formula.map(|f| format!("<f>{}</f>", escaped(&excels(f)))).unwrap_or_default();
    match &cell.value {
        None if f.is_empty() => "/>".to_owned(),
        None => format!(">{f}</c>"),
        Some(Value::Yes(b)) => format!(r#" t="b">{f}<v>{}</v></c>"#, u8::from(*b)),
        Some(Value::Number(n)) => format!(">{f}<v>{n}</v></c>"),
        Some(Value::Text(t)) if f.is_empty() => {
            format!(r#" t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#, escaped(t))
        }
        Some(Value::Text(t)) if is_error(t) => format!(r#" t="e">{f}<v>{t}</v></c>"#),
        Some(Value::Text(t)) => format!(r#" t="str">{f}<v>{}</v></c>"#, escaped(t)),
    }
}

fn is_error(t: &str) -> bool {
    ["#DIV/0!", "#N/A", "#NAME?", "#NULL!", "#NUM!", "#REF!", "#VALUE!"].contains(&t)
}

/// `f` with newer functions by the names files have for them.
fn excels(f: &str) -> String {
    let mut out = String::new();
    // Every other part is in quotes, and only text.
    for (i, part) in f.split('"').enumerate() {
        if i > 0 {
            out.push('"');
        }
        if i % 2 == 1 {
            out += part;
            continue;
        }
        let mut word = String::new();
        for c in part.chars() {
            if c.is_ascii_alphanumeric() || c == '.' || c == '_' {
                word.push(c);
                continue;
            }
            if c == '(' && NEWER.contains(&word.to_ascii_uppercase().as_str()) {
                out += "_xlfn.";
            }
            out += &word;
            word.clear();
            // Between arguments, files always have a comma.
            out.push(if c == ';' { ',' } else { c });
        }
        out += &word;
    }
    out
}

/// A name a sheet may have: 31 characters at most, and none of a few.
fn sheet_name(title: &str) -> String {
    let good: String =
        title.chars().map(|c| if r"[]:*?/\".contains(c) || c.is_control() { ' ' } else { c }).collect();
    // Excel counts them as UTF-16 does.
    let mut long = 0;
    let short: String = good
        .trim_matches([' ', '\''])
        .chars()
        .take_while(|c| {
            long += c.len_utf16();
            long <= 31
        })
        .collect();
    let short = short.trim_matches([' ', '\'']);
    if short.is_empty() || short.eq_ignore_ascii_case("history") {
        "Sheet1".to_owned()
    } else {
        short.to_owned()
    }
}

fn styles(looks: &[Look]) -> String {
    let (mut codes, mut fonts, mut fills, mut borders, mut cells) =
        (String::new(), String::new(), String::new(), String::new(), String::new());
    let mut filled = 2;
    for (i, l) in looks.iter().enumerate() {
        let mut font = String::new();
        font += if l.bold { "<b/>" } else { "" };
        font += if l.italic { "<i/>" } else { "" };
        font += r#"<sz val="11"/>"#;
        if let Some(c) = l.color.as_deref().and_then(argb) {
            let _ = write!(font, r#"<color rgb="{c}"/>"#);
        }
        let _ = write!(fonts, r#"<font>{font}<name val="Calibri"/></font>"#);
        let sides = [("left", &l.left), ("right", &l.right), ("top", &l.top), ("bottom", &l.bottom)];
        let sides: String = sides.iter().map(|(side, line)| border(side, line.as_deref())).collect();
        let _ = write!(borders, "<border>{sides}<diagonal/></border>");
        // Excel has the first two fills to itself.
        let fill = l.fill.as_deref().and_then(argb).map_or(0, |c| {
            let _ = write!(
                fills,
                r#"<fill><patternFill patternType="solid"><fgColor rgb="{c}"/><bgColor indexed="64"/></patternFill></fill>"#
            );
            filled += 1;
            filled - 1
        });
        let format = code_of(l).map_or(0, |code| {
            let id = 164 + i;
            let _ = write!(codes, r#"<numFmt numFmtId="{id}" formatCode="{}"/>"#, escaped(&code));
            id
        });
        let _ = write!(
            cells,
            r#"<xf numFmtId="{format}" fontId="{i}" fillId="{fill}" borderId="{i}" xfId="0" applyNumberFormat="1" applyFont="1" applyFill="1" applyBorder="1""#
        );
        let across = l.align.as_deref().filter(|a| ["left", "center", "right"].contains(a));
        let across = across.map(|a| format!(r#" horizontal="{a}""#)).unwrap_or_default();
        let wrap = if l.wrap { r#" wrapText="1""# } else { "" };
        cells += &if across.is_empty() && !l.wrap {
            "/>".to_owned()
        } else {
            format!(r#" applyAlignment="1"><alignment{across}{wrap}/></xf>"#)
        };
    }
    let codes = if codes.is_empty() {
        codes
    } else {
        format!(r#"<numFmts count="{}">{codes}</numFmts>"#, codes.matches("<numFmt ").count())
    };
    let n = looks.len();
    format!(
        r#"{HEAD}<styleSheet xmlns="{MAIN}">{codes}<fonts count="{n}">{fonts}</fonts><fills count="{filled}"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill>{fills}</fills><borders count="{n}">{borders}</borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="{n}">{cells}</cellXfs></styleSheet>"#
    )
}

/// The `side` of a border: `line` is a look's, `2` or `1 #rrggbb`.
fn border(side: &str, line: Option<&str>) -> String {
    let (width, color) =
        line.map_or(("", None), |l| l.split_once(' ').map_or((l, None), |(w, c)| (w, argb(c))));
    let style = match width {
        "1" => "thin",
        "2" => "medium",
        "3" => "thick",
        _ => return format!("<{side}/>"),
    };
    let color = color.map_or(r#"auto="1""#.to_owned(), |c| format!(r#"rgb="{c}""#));
    format!(r#"<{side} style="{style}"><color {color}/></{side}>"#)
}

/// The number format that shows what `l` does, None for the usual.
pub(crate) fn code_of(l: &Look) -> Option<String> {
    let f = &l.format;
    let to = |whole: &str, usual: u32| match f.places.unwrap_or(usual).min(10) as usize {
        0 => whole.to_owned(),
        n => format!("{whole}.{}", "0".repeat(n)),
    };
    Some(match f.format.as_deref() {
        Some("number") => to("#,##0", 0),
        Some("percent") => to("0", 0) + "%",
        Some("date") => "yyyy-mm-dd".to_owned(),
        Some("money") => {
            let sign: String = f.symbol.as_deref().unwrap_or("$").chars().filter(|&c| c != '"').collect();
            let number = to("#,##0", 2);
            format!("\"{sign}\"{number};-\"{sign}\"{number}")
        }
        _ => {
            f.places?;
            to("0", 0)
        }
    })
}

/// `#rrggbb` as files have it.
fn argb(color: &str) -> Option<String> {
    let hex = color.strip_prefix('#').filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))?;
    Some(format!("FF{}", hex.to_ascii_uppercase()))
}

/// `s` as XML has it. A character it can't have is written `_x0001_`, and so is the `_` of
/// text that already looks like that.
pub(crate) fn escaped(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, c) in s.char_indices() {
        match c {
            '&' => out += "&amp;",
            '<' => out += "&lt;",
            '>' => out += "&gt;",
            '"' => out += "&quot;",
            '_' if matches!(s.as_bytes()[i..], [_, b'x', a, b, c, d, b'_', ..] if [a, b, c, d].iter().all(u8::is_ascii_hexdigit)) =>
            {
                out += "_x005F_";
            }
            '\n' | '\t' => out.push(c),
            c if c < ' ' || c == '\u{fffe}' || c == '\u{ffff}' => {
                let _ = write!(out, "_x{:04X}_", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out
}
