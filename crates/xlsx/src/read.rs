//! A workbook's parts as a [`Workbook`].

use std::collections::BTreeMap;

use ooxml::{Element, Links, Package};
use serde::{Deserialize, Serialize};

use crate::chart::{Chart, charts};
use crate::look::{Look, looks, theme_colors};
use crate::names::{Names, Table};
use crate::{COLUMNS, Error, MAX_DATA, ROWS};

/// What's in a cell, or what its formula came to. An error is text such as `#DIV/0!`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Yes(bool),
    Number(f64),
    Text(String),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Cell {
    /// What it has, or its formula's answer when Excel last saved it.
    #[serde(rename = "v", default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    /// Its formula, with its `=`.
    #[serde(rename = "f", default, skip_serializing_if = "Option::is_none")]
    pub formula: Option<String>,
    /// The cell whose formula it has a copy of, moved along as copying does.
    #[serde(rename = "of", default, skip_serializing_if = "Option::is_none")]
    pub copy_of: Option<String>,
}

/// A sheet, by cells' and columns' names.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sheet {
    pub name: String,
    pub cells: BTreeMap<String, Cell>,
    /// Those that aren't as their columns are.
    pub looks: BTreeMap<String, Look>,
    /// How whole columns look, by their letters.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub columns: BTreeMap<String, Look>,
    /// In pixels.
    pub widths: BTreeMap<String, u32>,
    /// How tall rows are that were set to be, in pixels, by their numbers from 1. Others are
    /// as tall as their text needs.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub heights: BTreeMap<u32, u32>,
    /// How many `rows` and `cols`, from the first, stay in view while the rest scroll.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub frozen: BTreeMap<String, u32>,
    /// The last cell of each block that's merged, by its first.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub merged: BTreeMap<String, String>,
    /// From the one at the back to the one in front.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub charts: Vec<Chart>,
}

/// How many points a pixel is.
pub(crate) const POINTS: f32 = 0.75;

/// How wide a column is unless it says, in pixels.
pub(crate) const WIDTH: u32 = 96;

/// An Excel file's sheets, in the order of their tabs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workbook {
    pub sheets: Vec<Sheet>,
    /// What isn't here, by kind (`sheet`, `row`, `column`, `merged`, `picture`, `chart`,
    /// `shape`, `comment`), and how many of each there were. `hidden` sheets are here, but
    /// aren't hidden.
    #[serde(default)]
    pub left_out: BTreeMap<String, u32>,
}

/// The name of the column numbered `col` from 0.
pub(crate) fn letters(mut col: u32) -> String {
    let mut out = Vec::new();
    loop {
        out.push(b'A' + (col % 26) as u8);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    out.iter().rev().map(|&b| b as char).collect()
}

/// The row and column `name` says, from 0.
pub(crate) fn place(name: &str) -> Option<(u32, u32)> {
    let digits = name.find(|c: char| c.is_ascii_digit())?;
    let (col, row) = name.split_at(digits);
    if col.is_empty() || col.len() > 3 || !col.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    let col = col.bytes().fold(0, |n, b| n * 26 + u32::from(b - b'A') + 1) - 1;
    Some((row.parse::<u32>().ok()?.checked_sub(1)?, col))
}

/// The text of a string item, without the reading help some languages put over it.
fn text_of(si: &Element) -> String {
    let mut out = String::new();
    for c in &si.children {
        match &*c.name {
            "t" => out += &c.text,
            "r" => c.all("t").for_each(|t| out += &t.text),
            _ => {}
        }
    }
    unescaped(&out)
}

/// Characters XML can't have are written `_x000D_`.
fn unescaped(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("_x") {
        out += &rest[..i];
        let code = rest.get(i + 2..i + 6).filter(|_| rest.as_bytes().get(i + 6) == Some(&b'_'));
        match code.and_then(|h| u32::from_str_radix(h, 16).ok()).and_then(char::from_u32) {
            Some(c) => {
                // A line's end is one character here.
                if c != '\r' {
                    out.push(c);
                }
                rest = &rest[i + 7..];
            }
            None => {
                out += "_x";
                rest = &rest[i + 2..];
            }
        }
    }
    out + rest
}

/// What all the sheets of a file share.
struct Shared<'a> {
    file: Package<'a>,
    strings: Vec<String>,
    looks: Vec<Look>,
    /// Whether days are counted from 1904, not 1900.
    late: bool,
}

/// A sheet to be read.
struct Part {
    name: String,
    path: String,
    links: Links,
    hidden: bool,
}

fn count(left_out: &mut BTreeMap<String, u32>, kind: &str, n: usize) {
    if n > 0 {
        *left_out.entry(kind.to_owned()).or_default() += n as u32;
    }
}

/// The Excel file `bytes`: all of its sheets that fit in one of Sheets' spreadsheets.
pub fn read(bytes: &[u8]) -> Result<Workbook, Error> {
    let file = Package::open(bytes)?;
    let links = file.links("")?;
    let name = links.of("officeDocument").ok_or(Error::NotExcel)?.target.clone();
    let book = file.xml(&name)?.filter(|b| &*b.name == "workbook").ok_or(Error::NotExcel)?;
    let links = file.links(&name)?;
    let late =
        book.child("workbookPr").and_then(|p| p.attr("date1904")).is_some_and(|v| v == "1" || v == "true");

    let some = |kind| links.of(kind).map_or(Ok(None), |l| file.extra(&l.target));
    let strings = some("sharedStrings")?;
    let strings = strings.iter().flat_map(|s| s.all("si")).map(text_of).collect();
    let looks = looks(some("styles")?.as_ref(), &theme_colors(some("theme")?.as_ref()));

    // Where each sheet is, and the tables on it, which formulas on any can use. One that's
    // only a chart has nothing Sheets does.
    let (mut parts, mut tables, mut missing) = (Vec::new(), Vec::new(), 0);
    for (i, s) in book.child("sheets").ok_or(Error::NotExcel)?.all("sheet").enumerate() {
        let link = s.attr("id").and_then(|id| links.get(id));
        let Some(link) = link.filter(|l| l.kind == "worksheet" && !l.outside) else {
            missing += 1;
            continue;
        };
        let name = s.attr("name").unwrap_or_default().to_owned();
        let near = file.links(&link.target)?;
        for (_, l) in near.all().filter(|(_, l)| l.kind == "table" && !l.outside) {
            tables.extend(file.extra(&l.target)?.and_then(|t| Table::named(&t, &name)));
        }
        let hidden = !matches!(s.attr("state"), None | Some("visible"));
        parts.push((i, Part { name, path: link.target.clone(), links: near, hidden }));
    }
    let tables = tables.into_iter().collect();

    // The first that shows is what there's room for first.
    let first = parts.iter().find(|(_, p)| !p.hidden).or(parts.first()).ok_or(Error::NotExcel)?.0;
    parts.sort_by_key(|(i, _)| (*i != first, *i));
    let shared = Shared { file, strings, looks, late };
    let mut room = MAX_DATA;
    let mut sheets = Vec::new();
    let mut left_out = BTreeMap::new();
    for (i, part) in &parts {
        let names = Names::of(&book, *i, &part.name, &tables);
        let mut left = BTreeMap::new();
        let read = sheet_of(&shared, part, &names, &mut left).and_then(|s| {
            let long = serde_json::to_vec(&s).map_or(usize::MAX, |v| v.len());
            room = room.checked_sub(long).ok_or(Error::TooLong)?;
            Ok(s)
        });
        match read {
            Ok(s) => sheets.push((*i, s)),
            Err(e) if *i == first => return Err(e),
            Err(_) => {
                missing += 1;
                continue;
            }
        }
        left.into_iter().for_each(|(kind, n)| count(&mut left_out, &kind, n as usize));
        count(&mut left_out, "hidden", usize::from(part.hidden));
    }
    count(&mut left_out, "sheet", missing);
    sheets.sort_by_key(|(i, _)| *i);
    Ok(Workbook { sheets: sheets.into_iter().map(|(_, s)| s).collect(), left_out })
}

/// The sheet `part` is, with what of it isn't here counted in `left_out`.
fn sheet_of(
    Shared { file, strings, looks, late }: &Shared,
    part: &Part,
    names: &Names,
    left_out: &mut BTreeMap<String, u32>,
) -> Result<Sheet, Error> {
    let sheet = file.xml(&part.path)?.ok_or(Error::NotExcel)?;
    let beside = |kind| part.links.of(kind).map_or(Ok(None), |l| file.extra(&l.target));
    let mut out = Sheet { name: part.name.clone(), ..Sheet::default() };
    let mut count = |kind: &str, n: usize| count(left_out, kind, n);
    for m in sheet.child("mergeCells").iter().flat_map(|m| m.all("mergeCell")) {
        let ends = m.attr("ref").and_then(|r| r.split_once(':'));
        let good = ends.filter(|(first, last)| {
            let (Some(a), Some(b)) = (place(first), place(last)) else { return false };
            a.0 <= b.0 && a.1 <= b.1 && b.0 < ROWS && b.1 < COLUMNS
        });
        match good {
            Some((first, last)) => drop(out.merged.insert(first.to_owned(), last.to_owned())),
            None => count("merged", 1),
        }
    }
    let drawing = beside("drawing")?.unwrap_or_default();
    if let Some(link) = part.links.of("drawing") {
        let lost;
        (out.charts, lost) = charts(file, &file.links(&link.target)?, &drawing, &part.name)?;
        count("chart", lost);
    }
    let drawn = drawing.children;
    let drawn =
        |kinds: &[&str]| drawn.iter().flat_map(|a| &a.children).filter(|c| kinds.contains(&&*c.name)).count();
    count("picture", drawn(&["pic"]));
    count("shape", drawn(&["sp", "grpSp", "cxnSp"]));
    count(
        "comment",
        beside("comments")?.and_then(|c| c.child("commentList").map(|l| l.children.len())).unwrap_or(0),
    );

    for c in sheet.child("cols").iter().flat_map(|c| c.all("col")) {
        let (Some(from), Some(to)) = (c.number("min"), c.number("max")) else { continue };
        // In characters of the usual font, 7 pixels wide, and 5 for the edges.
        let w = c.number("width").map(|w| (w * 7.0 + 5.0).round().clamp(24.0, 800.0) as u32);
        let look = c.attr("style").and_then(|s| looks.get(s.parse::<usize>().ok()?));
        for col in (from as u32).max(1)..=(to as u32).min(COLUMNS) {
            if let Some(w) = w.filter(|w| *w != WIDTH) {
                out.widths.insert(letters(col - 1), w);
            }
            if let Some(look) = look.filter(|l| **l != Look::default()) {
                out.columns.insert(letters(col - 1), look.clone());
            }
        }
    }

    let view = sheet.child("sheetViews").and_then(|v| v.child("sheetView"));
    // Others only split the window in two.
    let pane = view
        .and_then(|v| v.child("pane"))
        .filter(|p| matches!(p.attr("state"), Some("frozen" | "frozenSplit")));
    if let (Some(view), Some(pane)) = (view, pane) {
        // They're counted from the first in sight. Those before it are out of reach there,
        // and are kept in view here.
        let (row, col) = view.attr("topLeftCell").and_then(place).unwrap_or_default();
        for (kind, split, first, most) in [("rows", "ySplit", row, ROWS), ("cols", "xSplit", col, COLUMNS)] {
            let n = pane.number(split).unwrap_or(0.0) as u32;
            if n > 0 {
                out.frozen.insert(kind.to_owned(), n.saturating_add(first).min(most - 1));
            }
        }
    }

    // Where each formula that others copy is, by its number.
    let mut shared: BTreeMap<String, String> = BTreeMap::new();
    let (mut last_row, mut lost_rows, mut lost_cols) = (None::<u32>, 0, 0);
    for r in sheet.child("sheetData").iter().flat_map(|d| d.all("row")) {
        let said = r.attr("r").and_then(|v| v.parse::<u32>().ok()).and_then(|n| n.checked_sub(1));
        let row = said.unwrap_or_else(|| last_row.map_or(0, |n| n.saturating_add(1)));
        last_row = Some(row);
        // In points, and it's said of every row, but only some were set.
        let set = matches!(r.attr("customHeight"), Some("1" | "true"));
        if let Some(h) = r.number("ht").filter(|_| set && row < ROWS) {
            out.heights.insert(row + 1, (h / POINTS).round().clamp(12.0, 600.0) as u32);
        }
        let mut last_col = None::<u32>;
        let mut lost = false;
        for c in r.all("c") {
            let col = match c.attr("r").and_then(place) {
                Some((_, col)) => col,
                None => last_col.map_or(0, |n| n.saturating_add(1)),
            };
            last_col = Some(col);
            let mut cell = cell_of(c, strings);
            let look =
                c.attr("s").and_then(|s| looks.get(s.parse::<usize>().ok()?)).cloned().unwrap_or_default();
            if row >= ROWS || col >= COLUMNS {
                if cell != Cell::default() {
                    lost |= row >= ROWS;
                    lost_cols = lost_cols.max((col + 1).saturating_sub(COLUMNS));
                }
                continue;
            }
            let name = format!("{}{}", letters(col), row + 1);
            if let Some(f) = c.child("f") {
                match (f.attr("t"), f.attr("si")) {
                    (Some("shared"), Some(si)) if f.text.trim().is_empty() => {
                        cell.copy_of = shared.get(si).cloned()
                    }
                    (Some("shared"), Some(si)) => drop(shared.insert(si.to_owned(), name.clone())),
                    _ => {}
                }
            }
            if let (Some(Value::Number(n)), Some("date")) = (&mut cell.value, look.format.format.as_deref())
                && *late
            {
                // Its days are counted from 1904, not 1900.
                *n += 1462.0;
            }
            cell.formula = cell.formula.map(|f| names.plain(&f, row));
            let empty = cell == Cell::default();
            // An empty cell's look is kept only if it shows, or isn't its column's.
            let keeps = match out.columns.get(&letters(col)) {
                Some(column) => look != *column,
                None => look != Look::default() && (!empty || look.shows()),
            };
            if keeps {
                out.looks.insert(name.clone(), look);
            }
            if !empty {
                out.cells.insert(name, cell);
            }
        }
        lost_rows += usize::from(lost);
    }
    count("row", lost_rows);
    count("column", lost_cols as usize);
    Ok(out)
}

fn cell_of(c: &Element, strings: &[String]) -> Cell {
    let v = c.child("v").map(|v| v.text.trim());
    let value = match c.attr("t") {
        Some("s") => v.and_then(|v| strings.get(v.parse::<usize>().ok()?)).cloned().map(Value::Text),
        Some("inlineStr") => c.child("is").map(text_of).map(Value::Text),
        Some("str") => c.child("v").map(|v| Value::Text(unescaped(&v.text))),
        Some("b") => v.map(|v| Value::Yes(v == "1" || v == "true")),
        // An error, or a date written out: `2026-03-21T00:00:00`.
        Some("e") => v.map(|v| Value::Text(v.to_owned())),
        Some("d") => v.map(|v| Value::Text(v.trim_end_matches("T00:00:00").to_owned())),
        _ => v.and_then(|v| v.parse::<f64>().ok()).filter(|n| n.is_finite()).map(Value::Number),
    };
    let formula = c.child("f").map(|f| f.text.trim()).filter(|f| !f.is_empty()).map(plain_formula);
    Cell { value: value.filter(|v| *v != Value::Text(String::new())), formula, copy_of: None }
}

/// `f` with its `=`, and without the marks newer functions are saved with: `_xlfn.CONCAT`.
fn plain_formula(f: &str) -> String {
    format!("={}", f.replace("_xlfn.", "").replace("_xlws.", ""))
}
