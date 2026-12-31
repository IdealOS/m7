//! A workbook's parts as a [`Sheet`].

use std::collections::BTreeMap;

use ooxml::{Element, Link, Package};
use serde::{Deserialize, Serialize};

use crate::look::{Look, looks, theme_colors};
use crate::names::Names;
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

/// The one sheet of a workbook that's read, by cells' and columns' names.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sheet {
    pub name: String,
    pub cells: BTreeMap<String, Cell>,
    pub looks: BTreeMap<String, Look>,
    /// In pixels.
    pub widths: BTreeMap<String, u32>,
    /// What isn't here, by kind (`sheet`, `row`, `column`, `merged`, `picture`, `chart`,
    /// `shape`, `comment`),
    /// and how many of each there were.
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

/// The Excel file `bytes`: its first sheet that shows.
pub fn read(bytes: &[u8]) -> Result<Sheet, Error> {
    let file = Package::open(bytes)?;
    let links = file.links("")?;
    let name = links.of("officeDocument").ok_or(Error::NotExcel)?.target.clone();
    let book = file.xml(&name)?.filter(|b| &*b.name == "workbook").ok_or(Error::NotExcel)?;
    let links = file.links(&name)?;
    let late =
        book.child("workbookPr").and_then(|p| p.attr("date1904")).is_some_and(|v| v == "1" || v == "true");

    let all: Vec<&Element> = book.child("sheets").ok_or(Error::NotExcel)?.all("sheet").collect();
    let shows = |s: &&&Element| matches!(s.attr("state"), None | Some("visible"));
    let index = all.iter().position(|s| shows(&s)).unwrap_or(0);
    let first = all.get(index).ok_or(Error::NotExcel)?;
    let link = first.attr("id").and_then(|id| links.get(id)).filter(|l| l.kind == "worksheet" && !l.outside);
    let part = &link.ok_or(Error::NotExcel)?.target;
    let sheet = file.xml(part)?.ok_or(Error::NotExcel)?;
    let near = file.links(part)?;
    let beside = |kind| near.of(kind).map_or(Ok(None), |l| file.extra(&l.target));

    let some = |kind| links.of(kind).map_or(Ok(None), |l| file.extra(&l.target));
    let strings = some("sharedStrings")?;
    let strings: Vec<String> = strings.iter().flat_map(|s| s.all("si")).map(text_of).collect();
    let looks = looks(some("styles")?.as_ref(), &theme_colors(some("theme")?.as_ref()));

    let mut out = Sheet { name: first.attr("name").unwrap_or_default().to_owned(), ..Sheet::default() };
    let mut count = |kind: &str, n: usize| {
        if n > 0 {
            out.left_out.insert(kind.to_owned(), n as u32);
        }
    };
    let others = all.iter().enumerate().filter(|(i, _)| *i != index).map(|(_, s)| s);
    let link = |s: &Element| s.attr("id").and_then(|id| links.get(id));
    count("sheet", others.filter(|s| link(s).is_none_or(|l| !blank(&file, l))).count());
    count("merged", sheet.child("mergeCells").map_or(0, |m| m.children.len()));
    let drawn: Vec<Element> = beside("drawing")?.map_or(Vec::new(), |d| d.children);
    let drawn =
        |kinds: &[&str]| drawn.iter().flat_map(|a| &a.children).filter(|c| kinds.contains(&&*c.name)).count();
    count("picture", drawn(&["pic"]));
    count("chart", drawn(&["graphicFrame"]));
    count("shape", drawn(&["sp", "grpSp", "cxnSp"]));
    count(
        "comment",
        beside("comments")?.and_then(|c| c.child("commentList").map(|l| l.children.len())).unwrap_or(0),
    );

    let mut tables = Vec::new();
    for (_, l) in near.all().filter(|(_, l)| l.kind == "table" && !l.outside) {
        tables.extend(file.extra(&l.target)?);
    }
    let names = Names::of(&book, index, &out.name, &tables);

    for c in sheet.child("cols").iter().flat_map(|c| c.all("col")) {
        let (Some(from), Some(to), Some(w)) = (c.number("min"), c.number("max"), c.number("width")) else {
            continue;
        };
        // In characters of the usual font, 7 pixels wide, and 5 for the edges.
        let w = (w * 7.0 + 5.0).round().clamp(24.0, 800.0) as u32;
        for col in (from as u32).max(1)..=(to as u32).min(COLUMNS) {
            out.widths.insert(letters(col - 1), w);
        }
    }

    // Where each formula that others copy is, by its number.
    let mut shared: BTreeMap<String, String> = BTreeMap::new();
    let (mut last_row, mut lost_rows, mut lost_cols) = (None::<u32>, 0, 0);
    for r in sheet.child("sheetData").iter().flat_map(|d| d.all("row")) {
        let said = r.attr("r").and_then(|v| v.parse::<u32>().ok()).and_then(|n| n.checked_sub(1));
        let row = said.unwrap_or_else(|| last_row.map_or(0, |n| n.saturating_add(1)));
        last_row = Some(row);
        let mut last_col = None::<u32>;
        let mut lost = false;
        for c in r.all("c") {
            let col = match c.attr("r").and_then(place) {
                Some((_, col)) => col,
                None => last_col.map_or(0, |n| n.saturating_add(1)),
            };
            last_col = Some(col);
            let mut cell = cell_of(c, &strings);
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
                && late
            {
                // Its days are counted from 1904, not 1900.
                *n += 1462.0;
            }
            cell.formula = cell.formula.map(|f| names.plain(&f, row));
            let empty = cell == Cell::default();
            // An empty cell's look is kept only if it shows.
            if look != Look::default() && (!empty || look.fill.is_some()) {
                out.looks.insert(name.clone(), look);
            }
            if !empty {
                out.cells.insert(name, cell);
            }
        }
        lost_rows += usize::from(lost);
    }
    for (kind, n) in [("row", lost_rows), ("column", lost_cols as usize)] {
        if n > 0 {
            out.left_out.insert(kind.to_owned(), n as u32);
        }
    }
    let long = serde_json::to_vec(&out).map_or(usize::MAX, |v| v.len());
    if long > MAX_DATA { Err(Error::TooLong) } else { Ok(out) }
}

/// Whether there's nothing on the sheet at `link`, as on the two more Excel used to start with.
fn blank(file: &Package, link: &Link) -> bool {
    /// More than one with nothing on it takes.
    const MOST: u64 = 64 * 1024;
    let sheet = file.bytes(&link.target, MOST).ok().flatten().and_then(|b| Element::parse(&b).ok());
    let bare = |s: Element| {
        let mut cells = s.child("sheetData").into_iter().flat_map(|d| &d.children).flat_map(|r| &r.children);
        !cells.any(|c| !c.children.is_empty()) && s.child("drawing").is_none()
    };
    link.kind == "worksheet" && sheet.is_some_and(bare)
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
