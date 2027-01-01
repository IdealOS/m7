//! Charts, in and out: the kinds Sheets has, of cells on their own sheet.

use std::fmt::Write;

use ooxml::{Element, Links, Package};
use serde::{Deserialize, Serialize};

use crate::look::Look;
use crate::read::{Sheet, Value, letters, place};
use crate::write::{HEAD, LINK, PACKAGE, code_of, escaped};
use crate::{COLUMNS, Error, ROWS};

const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006";
/// How many of a file's units there are to a pixel.
const UNITS: f64 = 9525.0;
/// The most charts read on one sheet.
const MOST: usize = 200;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chart {
    /// `column`, `line` or `pie`.
    pub kind: String,
    /// None for the usual, which is the name of its series if it has one. Empty for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The cells that name what's along it: `A4:A10`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub names: Option<String>,
    pub series: Vec<Series>,
    /// Where its top left is.
    pub from: Corner,
    /// Where its bottom right is, if it goes by that and not by `size`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<Corner>,
    /// Its width and height in pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<(u32, u32)>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Series {
    /// The cell its name is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Its name, if that's not in a cell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub called: Option<String>,
    pub values: String,
}

/// So many pixels into a cell.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Corner {
    pub cell: String,
    pub x: u32,
    pub y: u32,
}

/// The charts of `drawing`, and how many more there are that aren't any of ours. `links` are
/// the drawing's, and `sheet` is the name of the one it's on.
pub(crate) fn charts(
    file: &Package,
    links: &Links,
    drawing: &Element,
    sheet: &str,
) -> Result<(Vec<Chart>, usize), Error> {
    let (mut out, mut lost) = (Vec::new(), 0);
    for anchor in &drawing.children {
        for frame in anchor.all("graphicFrame") {
            let link = frame.find("chart").and_then(|c| links.get(c.attr("id")?));
            let part = match link.filter(|l| l.kind == "chart" && !l.outside && out.len() < MOST) {
                Some(l) => file.extra(&l.target)?,
                None => None,
            };
            match part.and_then(|p| chart(&p, anchor, sheet)) {
                Some(c) => out.push(c),
                None => lost += 1,
            }
        }
    }
    Ok((out, lost))
}

fn chart(part: &Element, anchor: &Element, sheet: &str) -> Option<Chart> {
    let chart = part.child("chart")?;
    // Several kinds over each other are several of these.
    let mut plots = chart.child("plotArea")?.children.iter().filter(|c| c.name.ends_with("Chart"));
    let (plot, None) = (plots.next()?, plots.next()) else { return None };
    // Ones on top of each other are of sums, which ours aren't.
    let apart = matches!(plot.val("grouping"), None | Some("clustered" | "standard"));
    let kind = match &*plot.name {
        "barChart" | "bar3DChart" if apart => "column",
        "lineChart" | "line3DChart" if apart => "line",
        "pieChart" | "pie3DChart" | "doughnutChart" => "pie",
        _ => return None,
    };
    let cells = |of: &Element| cells_of(&of.find("f")?.text, sheet);
    let mut names = None;
    let mut series = Vec::new();
    for s in plot.all("ser").take(if kind == "pie" { 1 } else { usize::MAX }) {
        if let Some(cat) = s.child("cat").filter(|c| !c.children.is_empty()) {
            let these = cells(cat)?;
            if names.get_or_insert_with(|| these.clone()) != &these {
                return None;
            }
        }
        let tx = s.child("tx");
        let name = match tx.and_then(|t| t.find("f")) {
            Some(f) => Some(cells_of(&f.text, sheet)?),
            None => None,
        };
        let called = tx.filter(|_| name.is_none()).and_then(|t| t.find("v")).map(|v| v.text.clone());
        series.push(Series { name, called, values: cells(s.child("val")?)? });
    }
    if series.is_empty() {
        return None;
    }
    let title = match chart.child("title") {
        Some(t) => t.child("tx").map(words),
        None if chart.flag("autoTitleDeleted") == Some(true) && series.len() == 1 => Some(String::new()),
        None => None,
    };
    let size = anchor.child("ext").and_then(|e| {
        let px = |name| Some((f64::from(e.number(name)?) / UNITS).round().clamp(1.0, 10_000.0) as u32);
        Some((px("cx")?, px("cy")?))
    });
    let to = anchor.child("to").and_then(corner);
    if to.is_none() && size.is_none() {
        return None;
    }
    let from = corner(anchor.child("from")?)?;
    Some(Chart { kind: kind.into(), title, names, series, from, to, size })
}

/// The text of a title, or what a cell it's from had.
fn words(tx: &Element) -> String {
    fn all(e: &Element, out: &mut String) {
        for c in &e.children {
            match &*c.name {
                "t" | "v" => *out += &c.text,
                "br" => out.push(' '),
                "p" if !out.is_empty() => {
                    out.push(' ');
                    all(c, out);
                }
                _ => all(c, out),
            }
        }
    }
    let mut out = String::new();
    all(tx, &mut out);
    out.trim().to_owned()
}

fn corner(e: &Element) -> Option<Corner> {
    let whole = |name| e.child(name)?.text.trim().parse::<f64>().ok().filter(|n| *n >= 0.0);
    let (row, col) = (whole("row")?, whole("col")?);
    if row >= f64::from(ROWS) || col >= f64::from(COLUMNS) {
        return None;
    }
    let px = |name| (whole(name).unwrap_or(0.0) / UNITS).round().min(10_000.0) as u32;
    let cell = format!("{}{}", letters(col as u32), row as u32 + 1);
    Some(Corner { cell, x: px("colOff"), y: px("rowOff") })
}

/// The cells `f` says, if they're one block on `sheet`: `'My sheet'!$A$1:$A$6` is `A1:A6`.
fn cells_of(f: &str, sheet: &str) -> Option<String> {
    let (on, cells) = f.trim().rsplit_once('!')?;
    let on = match on.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        Some(quoted) => quoted.replace("''", "'"),
        None => on.to_owned(),
    };
    let cells = cells.replace('$', "");
    let (a, b) = cells.split_once(':').unwrap_or((&cells, &cells));
    let (from, to) = (place(a)?, place(b)?);
    let good = from.0 <= to.0 && from.1 <= to.1 && to.0 < ROWS && to.1 < COLUMNS;
    (good && on.to_lowercase() == sheet.to_lowercase()).then_some(cells)
}

// --- Out ----------------------------------------------------------------------------------

/// The drawing that has `charts`, the first of which is the file's number `first`.
pub(crate) fn drawing(charts: &[Chart], first: usize) -> String {
    let mut all = String::new();
    for (i, c) in charts.iter().enumerate() {
        let (row, col) = place(&c.from.cell).unwrap_or_default();
        let units = |px: u32| (f64::from(px) * UNITS) as u64;
        let (w, h) = c.size.unwrap_or((480, 288));
        let _ = write!(
            all,
            r#"<xdr:oneCellAnchor><xdr:from><xdr:col>{col}</xdr:col><xdr:colOff>{}</xdr:colOff><xdr:row>{row}</xdr:row><xdr:rowOff>{}</xdr:rowOff></xdr:from><xdr:ext cx="{}" cy="{}"/><xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="{}" name="Chart {}"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></xdr:xfrm><a:graphic><a:graphicData uri="{DRAWING}/chart"><c:chart xmlns:c="{DRAWING}/chart" r:id="rId{}"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:oneCellAnchor>"#,
            units(c.from.x),
            units(c.from.y),
            units(w),
            units(h),
            i + 2,
            first + i,
            i + 1,
        );
    }
    format!(
        r#"{HEAD}<xdr:wsDr xmlns:xdr="{DRAWING}/spreadsheetDrawing" xmlns:a="{DRAWING}/main" xmlns:r="{LINK}">{all}</xdr:wsDr>"#
    )
}

/// The drawing's links to them.
pub(crate) fn links(count: usize, first: usize) -> String {
    let link = |i| {
        let n = first + i;
        format!(r#"<Relationship Id="rId{}" Type="{LINK}/chart" Target="../charts/chart{n}.xml"/>"#, i + 1)
    };
    let all: String = (0..count).map(link).collect();
    format!(r#"{HEAD}<Relationships xmlns="{PACKAGE}/relationships">{all}</Relationships>"#)
}

/// `c`'s own part, of cells of `s`, which is called `name` in the file.
pub(crate) fn part(c: &Chart, s: &Sheet, name: &str) -> String {
    let mut series = String::new();
    for (i, one) in c.series.iter().enumerate() {
        let _ = write!(series, r#"<c:ser><c:idx val="{i}"/><c:order val="{i}"/>"#);
        match (&one.name, &one.called) {
            (Some(cell), _) => {
                let _ = write!(series, "<c:tx>{}</c:tx>", text(s, name, cell));
            }
            (None, Some(called)) => {
                let _ = write!(series, "<c:tx><c:v>{}</c:v></c:tx>", escaped(called));
            }
            _ => {}
        }
        series += match c.kind.as_str() {
            "column" => r#"<c:invertIfNegative val="0"/>"#,
            "line" => r#"<c:marker><c:symbol val="circle"/><c:size val="6"/></c:marker>"#,
            _ => "",
        };
        if let Some(names) = &c.names {
            let all = cells(names);
            let numbers = all.iter().any(|n| matches!(value(s, n), Some(Value::Number(_))));
            let these = if numbers { amounts(s, name, names) } else { text(s, name, names) };
            let _ = write!(series, "<c:cat>{these}</c:cat>");
        }
        let _ = write!(series, "<c:val>{}</c:val>", amounts(s, name, &one.values));
        series += if c.kind == "line" { r#"<c:smooth val="0"/>"# } else { "" };
        series += "</c:ser>";
    }
    let axes = r#"<c:axId val="1"/><c:axId val="2"/>"#;
    let plot = match c.kind.as_str() {
        "line" => format!(
            r#"<c:lineChart><c:grouping val="standard"/><c:varyColors val="0"/>{series}<c:marker val="1"/>{axes}</c:lineChart>"#
        ),
        "pie" => {
            format!(r#"<c:pieChart><c:varyColors val="1"/>{series}<c:firstSliceAng val="0"/></c:pieChart>"#)
        }
        _ => format!(
            r#"<c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:varyColors val="0"/>{series}<c:gapWidth val="60"/>{axes}</c:barChart>"#
        ),
    };
    let axis = |kind: &str, id: u8, other: u8, side: &str, grid: &str| {
        format!(
            r#"<c:{kind}><c:axId val="{id}"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="{side}"/>{grid}<c:numFmt formatCode="General" sourceLinked="1"/><c:majorTickMark val="none"/><c:minorTickMark val="none"/><c:tickLblPos val="low"/><c:crossAx val="{other}"/><c:crosses val="autoZero"/></c:{kind}>"#
        )
    };
    let axes = if c.kind == "pie" {
        String::new()
    } else {
        axis("catAx", 1, 2, "b", "") + &axis("valAx", 2, 1, "l", "<c:majorGridlines/>")
    };
    let title = match &c.title {
        Some(t) if !t.is_empty() => format!(
            r#"<c:title><c:tx><c:rich><a:bodyPr/><a:p><a:r><a:t>{}</a:t></a:r></a:p></c:rich></c:tx><c:overlay val="0"/></c:title><c:autoTitleDeleted val="0"/>"#,
            escaped(t)
        ),
        None if c.series.len() == 1 => {
            r#"<c:title><c:overlay val="0"/></c:title><c:autoTitleDeleted val="0"/>"#.to_owned()
        }
        _ => r#"<c:autoTitleDeleted val="1"/>"#.to_owned(),
    };
    let side = if c.kind == "pie" { "r" } else { "t" };
    let legend = if c.kind == "pie" || c.series.len() > 1 {
        format!(r#"<c:legend><c:legendPos val="{side}"/><c:overlay val="0"/></c:legend>"#)
    } else {
        String::new()
    };
    format!(
        r#"{HEAD}<c:chartSpace xmlns:c="{DRAWING}/chart" xmlns:a="{DRAWING}/main" xmlns:r="{LINK}"><c:roundedCorners val="0"/><c:chart>{title}<c:plotArea><c:layout/>{plot}{axes}</c:plotArea>{legend}<c:plotVisOnly val="1"/><c:dispBlanksAs val="gap"/></c:chart></c:chartSpace>"#
    )
}

/// The names of the cells in `A4:A10`.
fn cells(block: &str) -> Vec<String> {
    let (a, b) = block.split_once(':').unwrap_or((block, block));
    let (Some(a), Some(b)) = (place(a), place(b)) else { return Vec::new() };
    let (rows, cols) = (a.0..=b.0.min(ROWS - 1), a.1..=b.1.min(COLUMNS - 1));
    rows.flat_map(|r| cols.clone().map(move |c| format!("{}{}", letters(c), r + 1))).collect()
}

fn value<'a>(s: &'a Sheet, cell: &str) -> Option<&'a Value> {
    s.cells.get(cell)?.value.as_ref()
}

/// `block` of the sheet called `name`, as a formula has it.
fn formula(name: &str, block: &str) -> String {
    let fixed = |cell: &str| {
        let at = cell.find(|c: char| c.is_ascii_digit()).unwrap_or(cell.len());
        format!("${}${}", &cell[..at], &cell[at..])
    };
    let block = block.split(':').map(fixed).collect::<Vec<_>>().join(":");
    format!("<c:f>{}</c:f>", escaped(&format!("'{}'!{block}", name.replace('\'', "''"))))
}

/// What's in some cells, for programs that don't look there.
fn points(s: &Sheet, block: &str, said: impl Fn(&Value) -> Option<String>) -> String {
    let all = cells(block);
    let mut out = format!(r#"<c:ptCount val="{}"/>"#, all.len());
    for (i, cell) in all.iter().enumerate() {
        if let Some(v) = value(s, cell).and_then(&said) {
            let _ = write!(out, r#"<c:pt idx="{i}"><c:v>{v}</c:v></c:pt>"#);
        }
    }
    out
}

fn text(s: &Sheet, name: &str, block: &str) -> String {
    let said = |v: &Value| match v {
        Value::Text(t) => Some(escaped(t)),
        Value::Number(n) => Some(n.to_string()),
        Value::Yes(b) => Some(if *b { "TRUE" } else { "FALSE" }.to_owned()),
    };
    let points = points(s, block, said);
    format!("<c:strRef>{}<c:strCache>{points}</c:strCache></c:strRef>", formula(name, block))
}

fn amounts(s: &Sheet, name: &str, block: &str) -> String {
    let said = |v: &Value| match v {
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    };
    let look = |cell: &String| -> Option<&Look> {
        let column = cell.trim_end_matches(|c: char| c.is_ascii_digit());
        s.looks.get(cell).or_else(|| s.columns.get(column))
    };
    let first = cells(block).into_iter().find(|c| matches!(value(s, c), Some(Value::Number(_))));
    let code = first.as_ref().and_then(look).and_then(code_of).unwrap_or_else(|| "General".into());
    let points = points(s, block, said);
    format!(
        "<c:numRef>{}<c:numCache><c:formatCode>{}</c:formatCode>{points}</c:numCache></c:numRef>",
        formula(name, block),
        escaped(&code)
    )
}
