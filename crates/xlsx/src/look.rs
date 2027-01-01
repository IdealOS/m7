//! How cells look: what `styles.xml` says, by the number a cell gives, with the theme's
//! colours worked out.

use std::collections::HashMap;

use ooxml::Element;
use serde::{Deserialize, Serialize};

use crate::format::{Format, built_in, format_of};

/// Sheets' `Look`. What it doesn't say is as usual.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Look {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bold: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
    /// Its text goes on as many lines as it needs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wrap: bool,
    /// `#rrggbb`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
    /// The lines round it, each how thick, 1 to 3, and its colour if it's not the usual:
    /// `1 #rrggbb`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bottom: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left: Option<String>,
    #[serde(flatten)]
    pub format: Format,
}

impl Look {
    /// Whether there's something to see of it in an empty cell.
    pub fn shows(&self) -> bool {
        [&self.fill, &self.top, &self.right, &self.bottom, &self.left].iter().any(|l| l.is_some())
    }
}

type Rgb = [u8; 3];

/// The theme's colours, in the order styles number them, which isn't the theme's own.
pub fn theme_colors(theme: Option<&Element>) -> Vec<Rgb> {
    let Some(scheme) = theme.and_then(|t| t.find("clrScheme")) else { return Vec::new() };
    [
        "lt1", "dk1", "lt2", "dk2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6",
        "hlink", "folHlink",
    ]
    .iter()
    .map(|name| {
        let said = scheme.child(name).and_then(|c| c.children.first());
        let hex = said.and_then(|c| c.attr("lastClr").or(c.attr("val")));
        hex.and_then(rgb).unwrap_or(if name.starts_with("lt") { [255; 3] } else { [0; 3] })
    })
    .collect()
}

/// `rrggbb`, or `aarrggbb`, whose first part Excel doesn't heed either.
fn rgb(hex: &str) -> Option<Rgb> {
    let hex = if hex.len() == 8 { hex.get(2..)? } else { hex };
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(hex, 16).ok()?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

/// The 56 colours files had before any others (`indexed` 8 to 63), the ones still used.
fn indexed(i: u32) -> Option<Rgb> {
    const FROM_8: [u32; 56] = [
        0x000000, 0xffffff, 0xff0000, 0x00ff00, 0x0000ff, 0xffff00, 0xff00ff, 0x00ffff, 0x800000, 0x008000,
        0x000080, 0x808000, 0x800080, 0x008080, 0xc0c0c0, 0x808080, 0x9999ff, 0x993366, 0xffffcc, 0xccffff,
        0x660066, 0xff8080, 0x0066cc, 0xccccff, 0x000080, 0xff00ff, 0xffff00, 0x00ffff, 0x800080, 0x800000,
        0x008080, 0x0000ff, 0x00ccff, 0xccffff, 0xccffcc, 0xffff99, 0x99ccff, 0xff99cc, 0xcc99ff, 0xffcc99,
        0x3366ff, 0x33cccc, 0x99cc00, 0xffcc00, 0xff9900, 0xff6600, 0x666699, 0x969696, 0x003366, 0x339966,
        0x003300, 0x333300, 0x993300, 0x993366, 0x333399, 0x333333,
    ];
    let n = match i {
        0..8 => FROM_8[i as usize],
        8..64 => FROM_8[i as usize - 8],
        _ => return None,
    };
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

/// Colour `e` (a `color` or `fgColor`), None if it's the usual one.
fn color_of(e: &Element, theme: &[Rgb]) -> Option<Rgb> {
    if e.attr("auto").is_some_and(|v| v == "1" || v == "true") {
        return None;
    }
    let base = if let Some(hex) = e.attr("rgb") {
        rgb(hex)?
    } else if let Some(i) = e.attr("theme") {
        *theme.get(i.parse::<usize>().ok()?)?
    } else {
        indexed(e.attr("indexed")?.parse().ok()?)?
    };
    let tint = e.number("tint").unwrap_or(0.0).clamp(-1.0, 1.0);
    // Lighter goes that much of the way to white, darker to black.
    Some(base.map(|c| {
        let c = f32::from(c);
        (if tint < 0.0 { c * (1.0 + tint) } else { c + (255.0 - c) * tint }).round() as u8
    }))
}

fn hex([r, g, b]: Rgb) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// The line `side` of `border` is, None if there isn't one. Dashed and double ones are plain.
fn line(border: Option<&Element>, side: &str, theme: &[Rgb]) -> Option<String> {
    let e = border?.child(side)?;
    let width = match e.attr("style")? {
        "none" => return None,
        "medium" | "mediumDashed" | "mediumDashDot" | "mediumDashDotDot" | "slantDashDot" => 2,
        "thick" | "double" => 3,
        _ => 1,
    };
    let color = e.child("color").and_then(|c| color_of(c, theme)).filter(|&c| c != [0; 3]);
    Some(color.map_or(width.to_string(), |c| format!("{width} {}", hex(c))))
}

/// The look each cell style number stands for.
pub fn looks(styles: Option<&Element>, theme: &[Rgb]) -> Vec<Look> {
    let Some(styles) = styles else { return Vec::new() };
    let list = |name: &str| styles.child(name).map_or(&[][..], |l| &l.children);
    let codes: HashMap<u32, &str> = list("numFmts")
        .iter()
        .filter_map(|f| Some((f.attr("numFmtId")?.parse().ok()?, f.attr("formatCode")?)))
        .collect();
    let (fonts, fills, borders) = (list("fonts"), list("fills"), list("borders"));
    let nth = |of: &'_ [Element], x: &Element, name: &str| -> Option<usize> {
        x.attr(name)?.parse().ok().filter(|&i: &usize| i < of.len())
    };
    list("cellXfs")
        .iter()
        .map(|x| {
            let font = nth(fonts, x, "fontId").map(|i| &fonts[i]);
            let pattern = nth(fills, x, "fillId").and_then(|i| fills[i].child("patternFill"));
            let solid = pattern.filter(|p| p.attr("patternType") == Some("solid"));
            let id: u32 = x.attr("numFmtId").and_then(|v| v.parse().ok()).unwrap_or(0);
            let border = nth(borders, x, "borderId").map(|i| &borders[i]);
            let side = |name: &str| line(border, name, theme);
            let alignment = x.child("alignment");
            let align = alignment.and_then(|a| a.attr("horizontal"));
            Look {
                bold: font.and_then(|f| f.flag("b")).unwrap_or(false),
                italic: font.and_then(|f| f.flag("i")).unwrap_or(false),
                align: align.filter(|a| ["left", "center", "right"].contains(a)).map(str::to_owned),
                wrap: alignment.and_then(|a| a.attr("wrapText")).is_some_and(|v| v == "1" || v == "true"),
                // Black on white is as usual, whichever the theme is here.
                color: font
                    .and_then(|f| f.child("color"))
                    .and_then(|c| color_of(c, theme))
                    .filter(|&c| c != [0; 3])
                    .map(hex),
                fill: solid
                    .and_then(|p| p.child("fgColor"))
                    .and_then(|c| color_of(c, theme))
                    .filter(|&c| c != [255; 3])
                    .map(hex),
                top: side("top"),
                right: side("right"),
                bottom: side("bottom"),
                left: side("left"),
                format: codes.get(&id).copied().or(built_in(id)).map(format_of).unwrap_or_default(),
            }
        })
        .collect()
}
