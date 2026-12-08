//! PDFs written byte by byte: a quick-start guide, a trail guide with a drawn
//! map, and an invoice. Text is in the standard Helvetica fonts, which every
//! reader has, so nothing is embedded.

use std::fmt::Write as _;
use std::path::Path;

use crate::raster::Rng;

/// Write the PDFs into `dir` (`Documents`).
pub fn write(dir: &Path) -> std::io::Result<usize> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("Ideal OS Quick Start.pdf"), quick_start())?;
    std::fs::write(dir.join("Ridge Loop Trail Guide.pdf"), trail_guide())?;
    std::fs::write(dir.join("Invoice 2026-0142.pdf"), invoice())?;
    Ok(3)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Font {
    Regular,
    Bold,
    Italic,
}

impl Font {
    fn name(self) -> &'static str {
        match self {
            Font::Regular => "F1",
            Font::Bold => "F2",
            Font::Italic => "F3",
        }
    }
}

/// Helvetica's advance widths for ' ' to '~', in thousandths of the size.
const REGULAR: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556, 556, 556,
    556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667, 611, 778, 722, 278,
    500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469,
    556, 333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500,
    278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];
/// Helvetica-Bold's.
const BOLD: [u16; 95] = [
    278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556, 556, 556,
    556, 556, 556, 556, 556, 333, 333, 584, 584, 584, 611, 975, 722, 722, 722, 722, 667, 611, 778, 722, 278,
    556, 722, 611, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 333, 278, 333, 584,
    556, 333, 556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556, 278, 889, 611, 611, 611, 611, 389, 556,
    333, 611, 556, 778, 556, 556, 500, 389, 280, 389, 584,
];

/// How wide `text` is in `font` at `size` points.
pub fn width(text: &str, font: Font, size: f32) -> f32 {
    let table = if font == Font::Bold { &BOLD } else { &REGULAR };
    text.chars()
        .map(|c| match c as u32 {
            32..=126 => table[c as usize - 32] as f32,
            _ => 556.0,
        })
        .sum::<f32>()
        * size
        / 1000.0
}

/// `text` as a PDF string in WinAnsiEncoding.
fn string(text: &str) -> String {
    let mut s = String::from("(");
    for c in text.chars() {
        match c {
            '(' | ')' | '\\' => {
                s.push('\\');
                s.push(c);
            }
            ' '..='~' => s.push(c),
            _ => {
                let code: u8 = match c {
                    '’' => 0o222,
                    '‘' => 0o221,
                    '“' => 0o223,
                    '”' => 0o224,
                    '•' => 0o225,
                    '–' => 0o226,
                    '—' => 0o227,
                    '·' => 0o267,
                    '©' => 0o251,
                    '°' => 0o260,
                    'é' => 0o351,
                    '×' => 0o327,
                    '€' => 0o200,
                    _ => b'?',
                };
                let _ = write!(s, "\\{code:03o}");
            }
        }
    }
    s.push(')');
    s
}

/// A page's content, drawn from the top left in points (the PDF's own origin
/// is the bottom left; [`Page`] turns y over).
pub struct Page {
    ops: String,
    pub height: f32,
}

pub type Color = (f32, f32, f32);

pub fn hex(c: u32) -> Color {
    (((c >> 16) & 0xff) as f32 / 255.0, ((c >> 8) & 0xff) as f32 / 255.0, (c & 0xff) as f32 / 255.0)
}

impl Page {
    fn new(height: f32) -> Page {
        Page { ops: String::new(), height }
    }

    pub fn text(&mut self, x: f32, y: f32, size: f32, font: Font, color: Color, text: &str) {
        let _ = writeln!(
            self.ops,
            "BT {:.3} {:.3} {:.3} rg /{} {size} Tf {x:.2} {:.2} Td {} Tj ET",
            color.0,
            color.1,
            color.2,
            font.name(),
            self.height - y,
            string(text)
        );
    }

    /// `text` broken into lines no wider than `w`, from `y` down. Returns the y
    /// below the last line.
    #[allow(clippy::too_many_arguments)]
    pub fn paragraph(
        &mut self,
        x: f32,
        mut y: f32,
        w: f32,
        size: f32,
        font: Font,
        color: Color,
        text: &str,
    ) -> f32 {
        let leading = size * 1.4;
        let mut line = String::new();
        for word in text.split_whitespace() {
            let candidate = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
            if width(&candidate, font, size) > w && !line.is_empty() {
                self.text(x, y + size, size, font, color, &line);
                y += leading;
                line = word.to_owned();
            } else {
                line = candidate;
            }
        }
        if !line.is_empty() {
            self.text(x, y + size, size, font, color, &line);
            y += leading;
        }
        y
    }

    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: Color) {
        let _ = writeln!(
            self.ops,
            "{:.3} {:.3} {:.3} rg {x:.2} {:.2} {w:.2} {h:.2} re f",
            color.0,
            color.1,
            color.2,
            self.height - y - h
        );
    }

    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, color: Color) {
        let _ = writeln!(
            self.ops,
            "{:.3} {:.3} {:.3} RG {width} w {x0:.2} {:.2} m {x1:.2} {:.2} l S",
            color.0,
            color.1,
            color.2,
            self.height - y0,
            self.height - y1
        );
    }

    /// A smooth path through `points` (closed if `closed`), stroked or filled.
    pub fn curve(
        &mut self,
        points: &[(f32, f32)],
        closed: bool,
        stroke: Option<(f32, Color)>,
        fill: Option<Color>,
        dash: Option<f32>,
    ) {
        if points.len() < 2 {
            return;
        }
        let p = |i: isize| {
            let n = points.len() as isize;
            let i = if closed { i.rem_euclid(n) } else { i.clamp(0, n - 1) };
            let (x, y) = points[i as usize];
            (x, self.height - y)
        };
        let mut s = String::new();
        if let Some((w, c)) = stroke {
            let _ = write!(s, "{:.3} {:.3} {:.3} RG {w} w 1 J 1 j ", c.0, c.1, c.2);
        }
        if let Some(c) = fill {
            let _ = write!(s, "{:.3} {:.3} {:.3} rg ", c.0, c.1, c.2);
        }
        match dash {
            Some(d) => {
                let _ = write!(s, "[{d} {d}] 0 d ");
            }
            None => s.push_str("[] 0 d "),
        }
        let (x, y) = p(0);
        let _ = write!(s, "{x:.2} {y:.2} m ");
        let segments = if closed { points.len() } else { points.len() - 1 } as isize;
        // Catmull-Rom through the points, as cubic Béziers.
        for i in 0..segments {
            let (p0, p1, p2, p3) = (p(i - 1), p(i), p(i + 1), p(i + 2));
            let c1 = (p1.0 + (p2.0 - p0.0) / 6.0, p1.1 + (p2.1 - p0.1) / 6.0);
            let c2 = (p2.0 - (p3.0 - p1.0) / 6.0, p2.1 - (p3.1 - p1.1) / 6.0);
            let _ = write!(s, "{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c ", c1.0, c1.1, c2.0, c2.1, p2.0, p2.1);
        }
        if closed {
            s.push_str("h ");
        }
        s.push_str(match (stroke.is_some(), fill.is_some()) {
            (true, true) => "B",
            (false, true) => "f",
            _ => "S",
        });
        s.push_str(" [] 0 d\n");
        self.ops.push_str(&s);
    }

    pub fn circle(&mut self, x: f32, y: f32, r: f32, fill: Color) {
        let pts: Vec<(f32, f32)> = (0..12)
            .map(|i| {
                let a = i as f32 / 12.0 * std::f32::consts::TAU;
                (x + r * a.cos(), y + r * a.sin())
            })
            .collect();
        self.curve(&pts, true, None, Some(fill), None);
    }
}

/// A document being put together: its pages, and an outline entry for each.
pub struct Doc {
    title: String,
    author: String,
    pages: Vec<(String, Page)>,
}

pub const LETTER: (f32, f32) = (612.0, 792.0);

impl Doc {
    pub fn new(title: &str, author: &str) -> Doc {
        Doc { title: title.into(), author: author.into(), pages: Vec::new() }
    }

    /// A new page, named `bookmark` in the outline.
    pub fn page(&mut self, bookmark: &str) -> &mut Page {
        self.pages.push((bookmark.into(), Page::new(LETTER.1)));
        &mut self.pages.last_mut().unwrap().1
    }

    pub fn bytes(&self) -> Vec<u8> {
        let n = self.pages.len();
        // 1 catalog, 2 pages, 3–5 fonts, 6 info, 7 outline root, then for each page:
        // the page, its contents and its outline entry.
        let page_obj = |i: usize| 8 + i * 3;
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R /Outlines 7 0 R /PageMode /UseOutlines >>".to_owned(),
            format!(
                "<< /Type /Pages /Kids [{}] /Count {n} /MediaBox [0 0 {} {}] \
                 /Resources << /Font << /F1 3 0 R /F2 4 0 R /F3 5 0 R >> >> >>",
                (0..n).map(|i| format!("{} 0 R", page_obj(i))).collect::<Vec<_>>().join(" "),
                LETTER.0,
                LETTER.1
            ),
        ];
        for base in ["Helvetica", "Helvetica-Bold", "Helvetica-Oblique"] {
            objects.push(format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /{base} /Encoding /WinAnsiEncoding >>"
            ));
        }
        objects.push(format!(
            "<< /Title {} /Author {} /Creator (idealos demo-content) /CreationDate (D:20261201090000Z) >>",
            string(&self.title),
            string(&self.author)
        ));
        objects.push(format!(
            "<< /Type /Outlines /First {} 0 R /Last {} 0 R /Count {n} >>",
            page_obj(0) + 2,
            page_obj(n - 1) + 2
        ));
        for (i, (bookmark, page)) in self.pages.iter().enumerate() {
            let me = page_obj(i);
            objects.push(format!("<< /Type /Page /Parent 2 0 R /Contents {} 0 R >>", me + 1));
            objects.push(format!("<< /Length {} >>\nstream\n{}endstream", page.ops.len(), page.ops));
            let mut entry = format!("<< /Title {} /Parent 7 0 R /Dest [{me} 0 R /Fit]", string(bookmark));
            if i > 0 {
                let _ = write!(entry, " /Prev {} 0 R", page_obj(i - 1) + 2);
            }
            if i + 1 < n {
                let _ = write!(entry, " /Next {} 0 R", page_obj(i + 1) + 2);
            }
            entry.push_str(" >>");
            objects.push(entry);
        }
        let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
        }
        let xref = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for at in offsets {
            out.extend(format!("{at:010} 00000 n \n").bytes());
        }
        out.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R /Info 6 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .bytes(),
        );
        out
    }
}

const INK: u32 = 0x1f2430;
const MUTED: u32 = 0x5b6270;
const ACCENT: u32 = 0x3a6df0;
const MARGIN: f32 = 64.0;

fn heading(p: &mut Page, y: f32, text: &str) -> f32 {
    p.text(MARGIN, y + 18.0, 18.0, Font::Bold, hex(INK), text);
    p.rect(MARGIN, y + 26.0, 40.0, 3.0, hex(ACCENT));
    y + 44.0
}

fn bullets(p: &mut Page, mut y: f32, items: &[(&str, &str)]) -> f32 {
    let w = LETTER.0 - 2.0 * MARGIN - 18.0;
    for (lead, rest) in items {
        p.circle(MARGIN + 4.0, y + 7.0, 2.5, hex(ACCENT));
        let lead_w = width(lead, Font::Bold, 11.0);
        p.text(MARGIN + 18.0, y + 11.0, 11.0, Font::Bold, hex(INK), lead);
        // The rest on the same line, wrapping under the lead.
        let first = rest.split_whitespace().fold(String::new(), |acc, word| {
            let next = if acc.is_empty() { word.to_owned() } else { format!("{acc} {word}") };
            if lead_w + 6.0 + width(&next, Font::Regular, 11.0) <= w { next } else { acc }
        });
        p.text(MARGIN + 18.0 + lead_w + 6.0, y + 11.0, 11.0, Font::Regular, hex(INK), &first);
        let remaining = rest[first.len()..].trim();
        y += 15.4;
        if !remaining.is_empty() {
            y = p.paragraph(MARGIN + 18.0, y, w, 11.0, Font::Regular, hex(INK), remaining);
        }
        y += 6.0;
    }
    y
}

fn footer(p: &mut Page, left: &str, page: usize) {
    p.line(MARGIN, LETTER.1 - 48.0, LETTER.0 - MARGIN, LETTER.1 - 48.0, 0.5, hex(0xd0d4dc));
    p.text(MARGIN, LETTER.1 - 32.0, 9.0, Font::Regular, hex(MUTED), left);
    let n = format!("{page}");
    p.text(
        LETTER.0 - MARGIN - width(&n, Font::Regular, 9.0),
        LETTER.1 - 32.0,
        9.0,
        Font::Regular,
        hex(MUTED),
        &n,
    );
}

pub fn quick_start() -> Vec<u8> {
    let mut doc = Doc::new("Ideal OS Quick Start", "Ideal OS demo library");
    let w = LETTER.0 - 2.0 * MARGIN;
    {
        let p = doc.page("Welcome");
        p.rect(0.0, 0.0, LETTER.0, 300.0, hex(0x1b1f4a));
        for (i, c) in [0xff7a59u32, 0x5ad1e6, 0x3a6df0].iter().enumerate() {
            p.circle(430.0 + i as f32 * 46.0, 120.0 + i as f32 * 30.0, 70.0 - i as f32 * 14.0, hex(*c));
        }
        p.text(MARGIN, 200.0, 40.0, Font::Bold, (1.0, 1.0, 1.0), "Ideal OS");
        p.text(MARGIN, 236.0, 18.0, Font::Regular, hex(0xc8cde8), "Quick Start Guide");
        let mut y = 350.0;
        y = heading(p, y, "Welcome");
        y = p.paragraph(
            MARGIN,
            y,
            w,
            12.0,
            Font::Regular,
            hex(INK),
            "This computer started in demo mode, with a small library already in place: music, photos, \
             documents and a mailbox. Everything here was made for the demo, so look around, open things, \
             and change whatever you like.",
        );
        y += 10.0;
        y = p.paragraph(
            MARGIN,
            y,
            w,
            12.0,
            Font::Regular,
            hex(INK),
            "The top bar’s app menu lists every app. Each app opens in its own window, which you can move, \
             resize and close like any other.",
        );
        y += 18.0;
        y = heading(p, y, "What’s in the library");
        bullets(
            p,
            y,
            &[
                ("Music:", "two albums, eight songs, composed and played by a program."),
                ("Photos:", "a dozen landscapes from four trips, each with the date it was “taken”."),
                (
                    "Documents:",
                    "notes, a recipe and plans in Markdown, and three PDFs, this guide among them.",
                ),
                ("Mail:", "a pretend inbox of conversations, newsletters and receipts."),
            ],
        );
        footer(p, "Ideal OS Quick Start", 1);
    }
    {
        let p = doc.page("Apps to try");
        let mut y = 72.0;
        y = heading(p, y, "Apps to try");
        y = bullets(
            p,
            y,
            &[
                (
                    "Music",
                    "plays the demo albums. Browse by artist or album, rate songs, and make playlists.",
                ),
                ("Photos", "shows the pictures by date. Open one to see it large."),
                (
                    "Reader",
                    "lists the PDFs in the library when started from the app menu. Click one to read it.",
                ),
                ("Editor", "opens the Markdown documents, styled as you type, with a preview."),
                (
                    "Mail",
                    "reads the pretend inbox: threads, labels, a starred message and an HTML newsletter.",
                ),
                ("Files", "imports more music, photos and documents from a USB drive or a shared folder."),
                ("Settings", "changes the desktop background, the display and the sound."),
            ],
        );
        y += 12.0;
        y = heading(p, y, "Tips");
        p.paragraph(MARGIN, y, w, 12.0, Font::Regular, hex(INK),
            "Nothing in demo mode reaches the internet on your behalf: the mailbox is pretend, and sending a \
             message only adds it to the pretend Sent folder. To start over, start the demo again with a fresh \
             data folder.");
        footer(p, "Ideal OS Quick Start", 2);
    }
    {
        let p = doc.page("About this demo");
        let mut y = 72.0;
        y = heading(p, y, "About this demo");
        y = p.paragraph(MARGIN, y, w, 12.0, Font::Regular, hex(INK),
            "Every file in the demo library was made by Ideal OS’s demo-content program: the songs are \
             synthesized, the photos are painted from noise, and the documents were written for it. None of it \
             is anyone’s real data.");
        y += 10.0;
        y = p.paragraph(MARGIN, y, w, 12.0, Font::Regular, hex(INK),
            "The library is dedicated to the public domain under CC0 1.0 Universal: copy it, change it and share \
             it, for any purpose, without asking.");
        y += 24.0;
        // A small table of what's where.
        let rows = [
            ("Folder", "What", "Files"),
            ("Music", "MP3, tagged, with covers", "8"),
            ("Photos", "JPEG, with EXIF dates", "12"),
            ("Documents", "Markdown and PDF", "10"),
        ];
        for (i, (a, b, c)) in rows.iter().enumerate() {
            let row_y = y + i as f32 * 26.0;
            if i == 0 {
                p.rect(MARGIN, row_y, w, 26.0, hex(0xe8ecf6));
            } else {
                p.line(MARGIN, row_y, MARGIN + w, row_y, 0.5, hex(0xd0d4dc));
            }
            let font = if i == 0 { Font::Bold } else { Font::Regular };
            p.text(MARGIN + 10.0, row_y + 17.0, 11.0, font, hex(INK), a);
            p.text(MARGIN + 130.0, row_y + 17.0, 11.0, font, hex(INK), b);
            p.text(MARGIN + w - 50.0, row_y + 17.0, 11.0, font, hex(INK), c);
        }
        footer(p, "Ideal OS Quick Start", 3);
    }
    doc.bytes()
}

pub fn trail_guide() -> Vec<u8> {
    let mut doc = Doc::new("Ridge Loop Trail Guide", "Cedar Hollow Hiking Club");
    let w = LETTER.0 - 2.0 * MARGIN;
    {
        let p = doc.page("Map");
        p.text(MARGIN, 80.0, 26.0, Font::Bold, hex(0x24442f), "Ridge Loop");
        p.text(
            MARGIN,
            104.0,
            12.0,
            Font::Regular,
            hex(MUTED),
            "7.4 mi loop · 1,450 ft of climbing · about 4 hours",
        );
        // The map: contour lines around two summits, a lake, the trail.
        let (mx, my, mw, mh) = (MARGIN, 130.0, w, 470.0);
        p.rect(mx, my, mw, mh, hex(0xf3f0e4));
        let mut rng = Rng::new(42);
        for (cx, cy, rings) in [(mx + 330.0, my + 170.0, 9), (mx + 150.0, my + 300.0, 6)] {
            for r in 1..=rings {
                let radius = r as f32 * 19.0;
                let wobble: Vec<f32> = (0..18).map(|_| rng.range(0.85, 1.15)).collect();
                let pts: Vec<(f32, f32)> = (0..18)
                    .map(|i| {
                        let a = i as f32 / 18.0 * std::f32::consts::TAU;
                        let k = radius * wobble[i];
                        (
                            (cx + k * 1.25 * a.cos()).clamp(mx + 2.0, mx + mw - 2.0),
                            (cy + k * a.sin()).clamp(my + 2.0, my + mh - 2.0),
                        )
                    })
                    .collect();
                let weight = if r % 5 == 0 { 1.1 } else { 0.5 };
                p.curve(&pts, true, Some((weight, hex(0xb59a6a))), None, None);
            }
        }
        let lake: Vec<(f32, f32)> =
            [(380.0, 380.0), (440.0, 360.0), (470.0, 400.0), (430.0, 440.0), (370.0, 430.0)]
                .iter()
                .map(|&(x, y)| (mx + x - 40.0, my + y - 10.0))
                .collect();
        p.curve(&lake, true, Some((0.8, hex(0x4a86c8))), Some(hex(0xb8d4ee)), None);
        let trail: Vec<(f32, f32)> = [
            (60.0, 430.0),
            (120.0, 380.0),
            (150.0, 300.0),
            (230.0, 230.0),
            (330.0, 170.0),
            (420.0, 230.0),
            (440.0, 320.0),
            (360.0, 400.0),
            (220.0, 440.0),
            (60.0, 430.0),
        ]
        .iter()
        .map(|&(x, y)| (mx + x, my + y))
        .collect();
        p.curve(&trail, false, Some((2.4, hex(0xd2452a))), None, Some(5.0));
        for (x, y, label) in [
            (60.0, 430.0, "Trailhead"),
            (330.0, 170.0, "Cedar Summit"),
            (150.0, 300.0, "Fern Knob"),
            (400.0, 400.0, "Mirror Lake"),
        ] {
            p.circle(mx + x, my + y, 5.0, hex(0x1f2430));
            p.text(mx + x + 9.0, my + y - 6.0, 10.0, Font::Bold, hex(0x1f2430), label);
        }
        // Scale bar and north arrow.
        p.rect(mx + 20.0, my + mh - 30.0, 80.0, 4.0, hex(0x1f2430));
        p.rect(mx + 60.0, my + mh - 30.0, 40.0, 4.0, hex(0xffffff));
        p.text(mx + 20.0, my + mh - 12.0, 9.0, Font::Regular, hex(INK), "0          0.5          1 mi");
        p.line(mx + mw - 30.0, my + 60.0, mx + mw - 30.0, my + 25.0, 1.5, hex(INK));
        p.text(mx + mw - 34.0, my + 20.0, 11.0, Font::Bold, hex(INK), "N");
        p.paragraph(MARGIN, my + mh + 20.0, w, 10.0, Font::Italic, hex(MUTED),
            "Contour interval 100 ft. The trail runs clockwise from the trailhead parking area; the dashed red line marks the route.");
        footer(p, "Ridge Loop Trail Guide · a fictional trail, drawn for the Ideal OS demo", 1);
    }
    {
        let p = doc.page("Trail notes");
        let mut y = 72.0;
        y = heading(p, y, "Trail notes");
        y = bullets(
            p,
            y,
            &[
                ("Mile 0.0:", "Trailhead. Water and restrooms; the last ones on the loop."),
                ("Mile 1.6:", "Fern Knob. A short spur leads to a bench with a view west."),
                (
                    "Mile 3.4:",
                    "Cedar Summit, the high point at 4,120 ft. Exposed: watch for afternoon storms.",
                ),
                ("Mile 5.2:", "Mirror Lake. A good place for lunch; swimming is allowed."),
                ("Mile 7.4:", "Back at the trailhead."),
            ],
        );
        y += 12.0;
        y = heading(p, y, "What to bring");
        y = p.paragraph(
            MARGIN,
            y,
            w,
            12.0,
            Font::Regular,
            hex(INK),
            "Two liters of water, a warm layer, a rain jacket, snacks, sun protection and this map. Phones \
             rarely have a signal past Fern Knob.",
        );
        y += 12.0;
        y = heading(p, y, "Leave no trace");
        p.paragraph(
            MARGIN,
            y,
            w,
            12.0,
            Font::Regular,
            hex(INK),
            "Stay on the trail, carry out everything you carry in, and give wildlife plenty of room.",
        );
        footer(p, "Ridge Loop Trail Guide · a fictional trail, drawn for the Ideal OS demo", 2);
    }
    doc.bytes()
}

pub fn invoice() -> Vec<u8> {
    let mut doc = Doc::new("Invoice 2026-0142", "Cobalt & Pine Design Co.");
    let w = LETTER.0 - 2.0 * MARGIN;
    let p = doc.page("Invoice");
    p.rect(MARGIN, 60.0, 34.0, 34.0, hex(0x2b4c7e));
    p.rect(MARGIN + 10.0, 70.0, 34.0, 34.0, hex(0x5a9a6a));
    p.text(MARGIN + 56.0, 82.0, 16.0, Font::Bold, hex(INK), "Cobalt & Pine Design Co.");
    p.text(
        MARGIN + 56.0,
        98.0,
        10.0,
        Font::Regular,
        hex(MUTED),
        "12 Example Lane · Springfield · hello@example.com",
    );
    p.text(
        LETTER.0 - MARGIN - width("INVOICE", Font::Bold, 24.0),
        90.0,
        24.0,
        Font::Bold,
        hex(ACCENT),
        "INVOICE",
    );
    let mut y = 150.0;
    for (label, value) in
        [("Invoice", "2026-0142"), ("Date", "December 1, 2026"), ("Due", "December 31, 2026")]
    {
        p.text(LETTER.0 - MARGIN - 180.0, y, 10.0, Font::Bold, hex(MUTED), label);
        p.text(LETTER.0 - MARGIN - 100.0, y, 10.0, Font::Regular, hex(INK), value);
        y += 16.0;
    }
    p.text(MARGIN, 150.0, 10.0, Font::Bold, hex(MUTED), "Bill to");
    p.text(MARGIN, 166.0, 11.0, Font::Regular, hex(INK), "Sample Customer");
    p.text(MARGIN, 182.0, 11.0, Font::Regular, hex(INK), "you@example.com");
    let items = [
        ("Brand workshop (half day)", "1", 900.0),
        ("Logo concepts", "3", 450.0),
        ("Business card layout", "1", 220.0),
        ("Website color palette", "1", 180.0),
    ];
    let mut y = 230.0;
    p.rect(MARGIN, y, w, 26.0, hex(0xe8ecf6));
    for (x, h) in [(10.0, "Description"), (300.0, "Qty"), (360.0, "Rate"), (w - 70.0, "Amount")] {
        p.text(MARGIN + x, y + 17.0, 10.0, Font::Bold, hex(INK), h);
    }
    y += 26.0;
    let mut total = 0.0;
    for (desc, qty, rate) in items {
        let amount = rate * qty.parse::<f32>().unwrap();
        total += amount;
        p.text(MARGIN + 10.0, y + 18.0, 11.0, Font::Regular, hex(INK), desc);
        p.text(MARGIN + 300.0, y + 18.0, 11.0, Font::Regular, hex(INK), qty);
        p.text(MARGIN + 360.0, y + 18.0, 11.0, Font::Regular, hex(INK), &format!("${rate:.2}"));
        let a = format!("${amount:.2}");
        p.text(
            MARGIN + w - 10.0 - width(&a, Font::Regular, 11.0),
            y + 18.0,
            11.0,
            Font::Regular,
            hex(INK),
            &a,
        );
        y += 28.0;
        p.line(MARGIN, y, MARGIN + w, y, 0.5, hex(0xd0d4dc));
    }
    y += 16.0;
    let tax = total * 0.08;
    for (label, value, font) in [
        ("Subtotal", total, Font::Regular),
        ("Tax (8%)", tax, Font::Regular),
        ("Total due", total + tax, Font::Bold),
    ] {
        let v = thousands(&format!("${value:.2}"));
        p.text(MARGIN + 300.0, y + 14.0, 11.0, font, hex(INK), label);
        p.text(MARGIN + w - 10.0 - width(&v, font, 11.0), y + 14.0, 11.0, font, hex(INK), &v);
        y += 20.0;
    }
    y += 40.0;
    y = heading(p, y, "Thank you");
    p.paragraph(MARGIN, y, w, 11.0, Font::Regular, hex(INK),
        "Payment is due within 30 days. Cobalt & Pine Design Co. and Sample Customer are made up for the Ideal OS demo; this invoice asks nobody for money.");
    footer(p, "Cobalt & Pine Design Co. · Invoice 2026-0142", 1);
    doc.bytes()
}

/// "$1234.56" as "$1,234.56".
fn thousands(s: &str) -> String {
    let (int, frac) = s.trim_start_matches('$').split_once('.').unwrap_or((s, "00"));
    let mut out = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    format!("${out}.{frac}")
}
