//! Writing a Word file: what [`crate::read`] reads back as the same document.

use std::fmt::Write as _;
use std::io::{Cursor, Write as _};

use zip::write::SimpleFileOptions;

use crate::look::{STYLES, own_indent, word_font};
use crate::page::{TWIPS, margins, paper_size};
use crate::writing::{Look, Page, Para, Writing};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006";
const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006";
const TYPE: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";
const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
/// How far in each level is, in twentieths of a point.
const STEP: u32 = 480;
const LEVELS: usize = 9;

/// `w` as a Word file, its pictures `w.images`.
pub fn write(w: &Writing) -> Vec<u8> {
    let mut d =
        Doc { out: String::new(), rels: Vec::new(), lists: Vec::new(), pictures: 0, room: room(&w.page) };
    d.body(w);
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let mut add = |name: &str, bytes: &[u8]| {
        z.start_file(name, SimpleFileOptions::default()).expect("a name of our own");
        z.write_all(bytes).expect("memory");
    };
    add("[Content_Types].xml", types().as_bytes());
    let own = [
        ("d", format!("{REL}/officeDocument"), "word/document.xml".to_owned(), false),
        (
            "c",
            format!("{PACKAGE}/relationships/metadata/core-properties"),
            "docProps/core.xml".to_owned(),
            false,
        ),
    ];
    add("_rels/.rels", rels(own.iter().map(|(i, k, t, o)| (*i, &**k, &**t, *o))).as_bytes());
    let title = escaped(w.title.as_deref().unwrap_or_default());
    let core = format!(
        "{HEAD}<cp:coreProperties xmlns:cp=\"{PACKAGE}/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title>{title}</dc:title></cp:coreProperties>"
    );
    add("docProps/core.xml", core.as_bytes());
    add("word/document.xml", d.out.as_bytes());
    add("word/styles.xml", styles().as_bytes());
    add("word/numbering.xml", numbering(&d.lists).as_bytes());
    let mirror = if w.page.facing { "<w:mirrorMargins/>" } else { "" };
    add("word/settings.xml", part("settings", mirror).as_bytes());
    let number = "<w:p><w:pPr><w:jc w:val=\"center\"/></w:pPr><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>";
    add("word/footer1.xml", part("ftr", number).as_bytes());
    // One that says nothing: without it, a section would have the one before's.
    add("word/footer2.xml", part("ftr", "<w:p/>").as_bytes());
    let parts = ["styles", "numbering", "settings"].map(|k| (k.to_owned(), format!("{k}.xml"), false));
    let feet = [1, 2].map(|n| ("footer".to_owned(), format!("footer{n}.xml"), false));
    let ids = ["styles", "numbering", "settings", "footer1", "footer2"].map(str::to_owned);
    let mut all: Vec<(String, String, String, bool)> = ids
        .into_iter()
        .zip(parts.into_iter().chain(feet))
        .map(|(id, (kind, to, out))| (id, format!("{REL}/{kind}"), to, out))
        .collect();
    all.extend(d.rels.iter().map(|l| (l.id.clone(), format!("{REL}/{}", l.kind), l.to.clone(), l.outside)));
    let all = rels(all.iter().map(|(i, k, t, o)| (&**i, &**k, &**t, *o)));
    add("word/_rels/document.xml.rels", all.as_bytes());
    for (n, image) in w.images.iter().enumerate() {
        add(&format!("word/{}", media(n, image.mime)), &image.bytes);
    }
    z.finish().expect("memory").into_inner()
}

fn media(n: usize, mime: &str) -> String {
    format!("media/image{}.{}", n + 1, if mime == "image/png" { "png" } else { "jpeg" })
}

struct Rel {
    id: String,
    kind: &'static str,
    to: String,
    outside: bool,
}

struct Doc {
    out: String,
    rels: Vec<Rel>,
    /// Each list's levels: whether they're numbers, where any is used.
    lists: Vec<[Option<bool>; LEVELS]>,
    pictures: usize,
    /// The room for text on the paper it's on, in px.
    room: (f32, f32),
}

impl Doc {
    fn body(&mut self, w: &Writing) {
        let _ = write!(
            self.out,
            "{HEAD}<w:document xmlns:w=\"{W}\" xmlns:r=\"{REL}\" xmlns:wp=\"{DRAWING}/wordprocessingDrawing\" xmlns:a=\"{DRAWING}/main\" xmlns:pic=\"{DRAWING}/picture\"><w:body>"
        );
        let lists = self.numbered(&w.paras);
        let mut page = &w.page;
        let mut i = 0;
        while i < w.paras.len() {
            let table =
                w.paras[i].cell.as_ref().and_then(|c| w.tables.get(&c.table).map(|t| (c.table.clone(), t)));
            let end = match table {
                Some((id, table)) => {
                    let is = |p: &Para| p.cell.as_ref().is_some_and(|c| c.table == id);
                    let end = i + w.paras[i..].iter().take_while(|p| is(p)).count();
                    self.table(w, table, i..end, &lists);
                    end
                }
                None => i + 1,
            };
            // Word's sections end in their last paragraph; Writer's start in their first.
            let next = w.paras.get(end).and_then(|p| p.section.as_ref());
            let ends = next.map(|_| section(page));
            if w.paras[i].cell.is_none() || !w.tables.contains_key(&w.paras[i].cell.as_ref().unwrap().table) {
                self.para(w, &w.paras[i], lists[i], ends.as_deref().unwrap_or_default());
            } else if let Some(ends) = ends {
                let _ = write!(self.out, "<w:p><w:pPr>{ends}</w:pPr></w:p>");
            }
            page = next.unwrap_or(page);
            self.room = room(page);
            i = end;
        }
        let _ = write!(self.out, "{}</w:body></w:document>", section(page));
    }

    /// Which list each paragraph is in, as Writer counts (`markers` in `mirror.ts`): a new
    /// one wherever its numbers start again, or a level's marks change under one that goes on.
    fn numbered(&mut self, paras: &[Para]) -> Vec<usize> {
        // Whether each level that's begun has numbers, and its list.
        let mut open: Vec<Option<(bool, usize)>> = Vec::new();
        let mut before: Option<&Para> = None;
        let mut out = Vec::new();
        for p in paras {
            let mut list = 0;
            if let Some(kind) = &p.list {
                let (number, level) = (kind == "number", usize::from(p.level.unwrap_or(0)).min(LEVELS - 1));
                let on = before.is_some_and(|b| b.list.is_some() && b.cell == p.cell);
                if !on && !p.goes_on {
                    open.clear();
                }
                let here = open.get(level).copied().flatten();
                let near = open.iter().flatten().next_back().map(|o| o.1);
                list = match (here, near) {
                    (Some((is, list)), _) if is == number => list,
                    // Numbers that start again need a list that hasn't counted this level.
                    (here, Some(list))
                        if self.lists[list - 1][level].is_none_or(|is| is == number)
                            && (here.is_none() || !number) =>
                    {
                        list
                    }
                    _ => {
                        self.lists.push([None; LEVELS]);
                        self.lists.len()
                    }
                };
                self.lists[list - 1][level] = Some(number);
                open.resize(level + 1, None);
                open[level] = Some((number, list));
            }
            before = Some(p);
            out.push(list);
        }
        out
    }

    fn table(&mut self, w: &Writing, t: &crate::Table, at: std::ops::Range<usize>, lists: &[usize]) {
        let line = |side: &str| {
            let kind = if t.bare { "nil" } else { "single" };
            format!("<w:{side} w:val=\"{kind}\" w:sz=\"4\" w:space=\"0\" w:color=\"BFBFBF\"/>")
        };
        let lines: String = ["top", "left", "bottom", "right", "insideH", "insideV"].map(line).concat();
        let _ = write!(
            self.out,
            "<w:tbl><w:tblPr><w:tblW w:w=\"0\" w:type=\"auto\"/><w:tblBorders>{lines}</w:tblBorders><w:tblLayout w:type=\"fixed\"/></w:tblPr><w:tblGrid>"
        );
        // Widths there are shares of the width there is; here they're lengths.
        let (room, all) = (self.room.0, t.columns.iter().map(|c| c.w).sum::<f32>().max(1.0));
        let wide: Vec<i32> = t.columns.iter().map(|c| (c.w / all * room * TWIPS).round() as i32).collect();
        for w in &wide {
            let _ = write!(self.out, "<w:gridCol w:w=\"{w}\"/>");
        }
        self.out += "</w:tblGrid>";
        let mut i = at.start;
        while i < at.end {
            let row = w.paras[i].cell.as_ref().map(|c| c.row.clone()).unwrap_or_default();
            let end = i + w.paras[i..at.end]
                .iter()
                .take_while(|p| p.cell.as_ref().is_some_and(|c| c.row == row))
                .count();
            let head = if t.head && i == at.start { "<w:trPr><w:tblHeader/></w:trPr>" } else { "" };
            let _ = write!(self.out, "<w:tr>{head}");
            for (c, wide) in t.columns.iter().zip(&wide) {
                let _ = write!(self.out, "<w:tc><w:tcPr><w:tcW w:w=\"{wide}\" w:type=\"dxa\"/></w:tcPr>");
                let mut any = false;
                for (p, list) in w.paras[i..end].iter().zip(&lists[i..end]) {
                    if p.cell.as_ref().is_some_and(|x| x.column == c.id) {
                        self.para(w, p, *list, "");
                        any = true;
                    }
                }
                self.out += if any { "</w:tc>" } else { "<w:p/></w:tc>" };
            }
            self.out += "</w:tr>";
            i = end.max(i + 1);
        }
        self.out += "</w:tbl>";
    }

    fn para(&mut self, w: &Writing, p: &Para, list: usize, ends: &str) {
        let style = STYLES.iter().find(|s| s.0 == p.style).unwrap_or(&STYLES[5]).0;
        self.out += "<w:p><w:pPr>";
        if style != "body" {
            let _ = write!(self.out, "<w:pStyle w:val=\"{}\"/>", word_style(style).0);
        }
        // In the order Word wants them.
        if p.breaks {
            self.out += "<w:pageBreakBefore/>";
        }
        let level = u32::from(p.level.unwrap_or(0)).min(LEVELS as u32 - 1);
        if p.list.is_some() {
            let _ =
                write!(self.out, "<w:numPr><w:ilvl w:val=\"{level}\"/><w:numId w:val=\"{list}\"/></w:numPr>");
        }
        if let Some(line) = p.line {
            let _ =
                write!(self.out, "<w:spacing w:line=\"{}\" w:lineRule=\"auto\"/>", (line * 240.0).round());
        }
        let own = own_indent(style);
        if p.list.is_none() && level > 0 {
            let _ = write!(self.out, "<w:ind w:left=\"{}\"/>", own + level * STEP);
        } else if p.list.is_some() && own > 0 {
            let _ = write!(self.out, "<w:ind w:left=\"{}\" w:hanging=\"{STEP}\"/>", own + (level + 1) * STEP);
        }
        if p.list.is_some() {
            // Close together, as they are in Writer.
            self.out += "<w:contextualSpacing/>";
        }
        match p.align.as_deref() {
            Some("center") => self.out += "<w:jc w:val=\"center\"/>",
            Some("right") => self.out += "<w:jc w:val=\"right\"/>",
            Some("justify") => self.out += "<w:jc w:val=\"both\"/>",
            _ => {}
        }
        if let Some(end) = p.end.as_ref().or(p.runs.last().map(|r| &r.look)) {
            look(&mut self.out, end);
        }
        let _ = write!(self.out, "{ends}</w:pPr>");
        if let Some(pic) = &p.picture {
            self.picture(w, pic);
        }
        for r in &p.runs {
            let link = r.look.link.as_ref().map(|to| self.link(to));
            if let Some(id) = &link {
                let _ = write!(self.out, "<w:hyperlink r:id=\"{id}\">");
            }
            self.out += "<w:r>";
            look(&mut self.out, &r.look);
            for (i, bit) in r.text.split('\t').enumerate() {
                if i > 0 {
                    self.out += "<w:tab/>";
                }
                if !bit.is_empty() {
                    let _ = write!(self.out, "<w:t xml:space=\"preserve\">{}</w:t>", escaped(bit));
                }
            }
            self.out += "</w:r>";
            if link.is_some() {
                self.out += "</w:hyperlink>";
            }
        }
        self.out += "</w:p>";
    }

    /// The relationship that goes to address `to`.
    fn link(&mut self, to: &str) -> String {
        self.rel("hyperlink", to, true)
    }

    fn rel(&mut self, kind: &'static str, to: &str, outside: bool) -> String {
        if let Some(l) = self.rels.iter().find(|l| l.kind == kind && l.to == to) {
            return l.id.clone();
        }
        let id = format!("r{}", self.rels.len() + 1);
        self.rels.push(Rel { id: id.clone(), kind, to: to.to_owned(), outside });
        id
    }

    fn picture(&mut self, w: &Writing, p: &crate::Picture) {
        let Some(image) = w.images.get(p.image) else { return };
        let id = self.rel("image", &media(p.image, image.mime), false);
        self.pictures += 1;
        let (n, emu) = (self.pictures, |px: f32| (px * 9525.0).round() as i64);
        // As Writer shows it: no larger than there's room for.
        let k = (self.room.0 / p.w).min(self.room.1 / p.h).min(1.0);
        let (across, down) = (emu(p.w * k), emu(p.h * k));
        let _ = write!(
            self.out,
            "<w:r><w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\"><wp:extent cx=\"{across}\" cy=\"{down}\"/><wp:docPr id=\"{n}\" name=\"Picture {n}\"/><a:graphic><a:graphicData uri=\"{DRAWING}/picture\"><pic:pic><pic:nvPicPr><pic:cNvPr id=\"{n}\" name=\"Picture {n}\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed=\"{id}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{across}\" cy=\"{down}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"
        );
    }
}

/// A run's `rPr`: what's unlike its paragraph's style.
fn look(out: &mut String, l: &Look) {
    if *l == Look::default() {
        return;
    }
    *out += "<w:rPr>";
    // Again though its look says so: Word shows a link as one only if it's told to.
    if l.link.is_some() {
        *out += "<w:rStyle w:val=\"Hyperlink\"/>";
    }
    if let Some(f) = &l.font {
        *out += &font(f);
    }
    for (name, on) in [("b", l.bold), ("i", l.italic), ("strike", l.strike)] {
        if let Some(on) = on {
            let _ = write!(out, "<w:{name}{}/>", if on { "" } else { " w:val=\"0\"" });
        }
    }
    if let Some(c) = l.color.as_deref().and_then(hex) {
        let _ = write!(out, "<w:color w:val=\"{c}\"/>");
    }
    if let Some(s) = l.size {
        let _ = write!(out, "<w:sz w:val=\"{}\"/>", (s * 2.0).round());
    }
    if let Some(on) = l.underline {
        let _ = write!(out, "<w:u w:val=\"{}\"/>", if on { "single" } else { "none" });
    }
    if let Some(c) = l.highlight.as_deref().and_then(hex) {
        let _ = write!(out, "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{c}\"/>");
    }
    *out += "</w:rPr>";
}

fn font(name: &str) -> String {
    let f = escaped(word_font(name));
    format!("<w:rFonts w:ascii=\"{f}\" w:hAnsi=\"{f}\" w:cs=\"{f}\"/>")
}

/// `#rrggbb`, and maybe how solid, as Word has it.
fn hex(c: &str) -> Option<String> {
    let rgb = c.strip_prefix('#')?.get(..6)?;
    rgb.bytes().all(|b| b.is_ascii_hexdigit()).then(|| rgb.to_ascii_uppercase())
}

/// `s` in XML: without what it can't have.
fn escaped(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out += "&amp;",
            '<' => out += "&lt;",
            '>' => out += "&gt;",
            '"' => out += "&quot;",
            c if (c < ' ' && c != '\t') || matches!(c, '\u{fffe}' | '\u{ffff}') => {}
            c => out.push(c),
        }
    }
    out
}

fn part(name: &str, inside: &str) -> String {
    format!("{HEAD}<w:{name} xmlns:w=\"{W}\">{inside}</w:{name}>")
}

fn types() -> String {
    let all = [
        ("document", "document.main"),
        ("styles", "styles"),
        ("numbering", "numbering"),
        ("settings", "settings"),
        ("footer1", "footer"),
        ("footer2", "footer"),
    ];
    let parts: String = all
        .iter()
        .map(|(p, k)| format!("<Override PartName=\"/word/{p}.xml\" ContentType=\"{TYPE}.{k}+xml\"/>"))
        .collect();
    format!(
        "{HEAD}<Types xmlns=\"{PACKAGE}/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Default Extension=\"png\" ContentType=\"image/png\"/><Default Extension=\"jpeg\" ContentType=\"image/jpeg\"/>{parts}<Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/></Types>"
    )
}

/// Relationships: each its id, type, target, and whether that's outside the file.
fn rels<'a>(all: impl Iterator<Item = (&'a str, &'a str, &'a str, bool)>) -> String {
    let one = |(id, kind, to, outside): (&str, &str, &str, bool)| {
        let mode = if outside { " TargetMode=\"External\"" } else { "" };
        format!("<Relationship Id=\"{id}\" Type=\"{kind}\" Target=\"{}\"{mode}/>", escaped(to))
    };
    format!(
        "{HEAD}<Relationships xmlns=\"{PACKAGE}/relationships\">{}</Relationships>",
        all.map(one).collect::<String>()
    )
}

/// The room for text on `p`, in px.
fn room(p: &Page) -> (f32, f32) {
    let ((w, h), [top, right, bottom, left]) = (paper_size(p), margins(p));
    (w - left - right, h - top - bottom)
}

/// A section's `sectPr`.
fn section(p: &Page) -> String {
    let (w, h) = paper_size(p);
    let [top, right, bottom, left] = margins(p).map(|m| (m * TWIPS).round());
    let turned = if p.landscape { " w:orient=\"landscape\"" } else { "" };
    let foot = if p.numbers { 1 } else { 2 };
    format!(
        "<w:sectPr><w:footerReference w:type=\"default\" r:id=\"footer{foot}\"/><w:pgSz w:w=\"{}\" w:h=\"{}\"{turned}/><w:pgMar w:top=\"{top}\" w:right=\"{right}\" w:bottom=\"{bottom}\" w:left=\"{left}\" w:header=\"480\" w:footer=\"480\" w:gutter=\"0\"/></w:sectPr>",
        (w * TWIPS).round(),
        (h * TWIPS).round(),
    )
}

/// The id and name Word knows one of Writer's styles by.
fn word_style(style: &str) -> (&'static str, &'static str) {
    match style {
        "title" => ("Title", "Title"),
        "subtitle" => ("Subtitle", "Subtitle"),
        "h1" => ("Heading1", "heading 1"),
        "h2" => ("Heading2", "heading 2"),
        "h3" => ("Heading3", "heading 3"),
        "quote" => ("Quote", "Quote"),
        "code" => ("Code", "Code"),
        _ => ("Normal", "Normal"),
    }
}

/// Writer's styles, as Word's.
fn styles() -> String {
    let one = |&(id, face, size, bold, italic, color, line): &(&str, &str, f32, bool, bool, &str, f32)| {
        let (word, name) = word_style(id);
        let (before, after) = spaces(id);
        let usual = if id == "body" { " w:default=\"1\"" } else { "" };
        let based = if id == "body" { "" } else { "<w:basedOn w:val=\"Normal\"/>" };
        let next = if matches!(id, "body" | "quote" | "code") { "" } else { "<w:next w:val=\"Normal\"/>" };
        let keep = if next.is_empty() { "" } else { "<w:keepNext/>" };
        let own = own_indent(id);
        let indent = if own > 0 { format!("<w:ind w:left=\"{own}\"/>") } else { String::new() };
        let level = match id {
            "h1" => "<w:outlineLvl w:val=\"0\"/>",
            "h2" => "<w:outlineLvl w:val=\"1\"/>",
            "h3" => "<w:outlineLvl w:val=\"2\"/>",
            _ => "",
        };
        let (b, i) = (if bold { "<w:b/>" } else { "" }, if italic { "<w:i/>" } else { "" });
        format!(
            "<w:style w:type=\"paragraph\"{usual} w:styleId=\"{word}\"><w:name w:val=\"{name}\"/>{based}{next}<w:qFormat/><w:pPr>{keep}<w:spacing w:before=\"{}\" w:after=\"{}\" w:line=\"{}\" w:lineRule=\"auto\"/>{indent}{level}</w:pPr><w:rPr>{}{b}{i}<w:color w:val=\"{}\"/><w:sz w:val=\"{}\"/></w:rPr></w:style>",
            before * 20,
            after * 20,
            (line * 240.0).round(),
            font(face),
            hex(color).unwrap_or_default(),
            (size * 2.0).round(),
        )
    };
    let all: String = STYLES.iter().map(one).collect();
    part(
        "styles",
        &format!(
            "{all}<w:style w:type=\"character\" w:styleId=\"Hyperlink\"><w:name w:val=\"Hyperlink\"/><w:rPr><w:color w:val=\"0B57D0\"/><w:u w:val=\"single\"/></w:rPr></w:style>"
        ),
    )
}

/// The space over and under paragraphs of `style`, in points (`styles.ts`).
fn spaces(style: &str) -> (u32, u32) {
    match style {
        "title" => (0, 6),
        "subtitle" => (0, 16),
        "h1" => (20, 6),
        "h2" => (14, 4),
        "h3" => (10, 3),
        "quote" => (4, 10),
        "code" => (0, 0),
        _ => (0, 8),
    }
}

/// `lists`, each with a kind of its own, so that none goes on from another.
fn numbering(lists: &[[Option<bool>; LEVELS]]) -> String {
    let level = |(n, number): (usize, &Option<bool>)| {
        let (format, text) = if number.unwrap_or(true) {
            (["decimal", "lowerLetter", "lowerRoman"][n % 3], format!("%{}.", n + 1))
        } else {
            ("bullet", ["•", "◦", "▪"][n % 3].to_owned())
        };
        let left = (n as u32 + 1) * STEP;
        format!(
            "<w:lvl w:ilvl=\"{n}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{format}\"/><w:lvlText w:val=\"{text}\"/><w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{left}\" w:hanging=\"360\"/></w:pPr></w:lvl>"
        )
    };
    let mut out = String::new();
    for (i, l) in lists.iter().enumerate() {
        let levels: String = l.iter().enumerate().map(level).collect();
        let _ = write!(
            out,
            "<w:abstractNum w:abstractNumId=\"{}\"><w:multiLevelType w:val=\"hybridMultilevel\"/>{levels}</w:abstractNum>",
            i + 1
        );
    }
    for i in 1..=lists.len() {
        let _ = write!(out, "<w:num w:numId=\"{i}\"><w:abstractNumId w:val=\"{i}\"/></w:num>");
    }
    part("numbering", &out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rest of Writer's table, which `look` has the start of.
    #[test]
    fn spaces_are_writers() {
        let ts =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/writer/src/styles.ts"))
                .unwrap();
        for (id, ..) in STYLES {
            let row = ts.lines().find(|l| l.starts_with(&format!("  {id}: {{ name:"))).unwrap();
            let (before, after) = spaces(id);
            assert!(row.contains(&format!("before: {before}, after: {after}, ")), "{id}");
            let indent = row.split("indent: ").nth(1).map_or(0, |r| r[..2].parse::<u32>().unwrap() * 20);
            assert_eq!(own_indent(id), indent, "{id}");
        }
    }
}
