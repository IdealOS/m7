//! Reading a Word file.

use std::collections::{BTreeMap, HashMap};

use crate::look::{Fonts, Said, Theme};
use crate::package::{Links, Package};
use crate::page::{TWIPS, page};
use crate::styles::{Lists, Shape, Styles, heading, lined};
use crate::writing::{Cell, Column, Image, Look, Page, Para, Picture, Run, Table, Writing};
use crate::xml::Element;
use crate::{Error, MAX_DATA, look};

/// The largest picture, all of them, and how many.
const MAX_IMAGE: u64 = 25 * 1024 * 1024;
const MAX_IMAGES_BYTES: usize = 64 * 1024 * 1024;
const MAX_IMAGES: usize = 500;
/// The most cells and columns in one of Writer's tables (`tables.ts`).
const MAX_CELLS: usize = 2_000;
const MAX_COLUMNS: usize = 20;
/// How deep a list goes there, and how far in each level is, in twentieths of a point.
const MAX_LEVEL: usize = 8;
const STEP: f32 = 32.0 * TWIPS;
/// The character a picture's paragraph has there, which no text may.
const PICTURE: char = '\u{fffc}';
/// The most paragraphs: each is at least this much JSON.
const MAX_PARAS: usize = MAX_DATA / 20;

/// The Word file `bytes` as a document of Writer's.
pub fn read(bytes: &[u8]) -> Result<Writing, Error> {
    let file = Package::open(bytes)?;
    let links = file.links("")?;
    let name = links.of("officeDocument").ok_or(Error::NotWord)?.target.clone();
    let root = file.xml(&name)?.ok_or(Error::NotWord)?;
    let body = root.child("body").filter(|_| &*root.name == "document").ok_or(Error::NotWord)?;
    let links = file.links(&name)?;
    let part = |kind| links.of(kind).map_or(Ok(None), |l| file.extra(&l.target));
    let (styles, lists) = (part("styles")?, part("numbering")?);
    let (settings, fonts, theme) = (part("settings")?, part("fontTable")?, part("theme")?);
    let mut r = Reading {
        file: &file,
        links: &links,
        styles: Styles::of(styles.as_ref()),
        lists: Lists::of(lists.as_ref()),
        theme: Theme::of(theme.as_ref()),
        fonts: Fonts::of(fonts.as_ref()),
        facing: settings.is_some_and(|s| s.flag("mirrorMargins") == Some(true)),
        numbered: numbered(&file, &links)?,
        left_out: BTreeMap::new(),
        paras: Vec::new(),
        tables: BTreeMap::new(),
        images: Vec::new(),
        found: HashMap::new(),
        image_bytes: 0,
        fields: Vec::new(),
        cell: None,
        next: 0,
        breaks: false,
        page: None,
        section: 0,
    };
    r.blocks(&body.children)?;
    r.end_section(body.child("sectPr"));
    r.whole();
    r.number();
    let title = file.links("")?.of("core-properties").map_or(Ok(None), |l| file.extra(&l.target))?;
    let title = title.and_then(|c| c.child("title").map(|t| t.text.clone()));
    let title = title.map(|t| t.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|t| !t.is_empty());
    let written = Writing {
        title: title.map(|t| t.chars().filter(|c| !c.is_control()).take(200).collect()),
        page: r.page.take().unwrap_or_default(),
        paras: r.paras,
        tables: r.tables,
        images: r.images,
        left_out: r.left_out,
        fonts: r.fonts.changed,
    };
    // As it'll be kept: a blob's name is 64 letters.
    let blobs = vec!["0".repeat(64); written.images.len()];
    let long = serde_json::to_vec(&written.data(&blobs)).map_err(|_| Error::NotWord)?.len() > MAX_DATA;
    if long { Err(Error::TooLong) } else { Ok(written) }
}

/// Which headers and footers have a page number in them, and which have words too, by the
/// relationship that names them.
fn numbered(file: &Package, links: &Links) -> Result<HashMap<String, (bool, bool)>, Error> {
    let mut out = HashMap::new();
    for (id, l) in links.all().filter(|(_, l)| !l.outside && matches!(&*l.kind, "header" | "footer")) {
        let Some(root) = file.extra(&l.target)? else { continue };
        let (mut page, mut words) = (false, false);
        running(&root, &mut page, &mut words, &mut 0);
        out.insert(id.to_owned(), (page, words));
    }
    Ok(out)
}

/// What's in a header or footer, but for page numbers. `field` is how deep in one it is.
fn running(e: &Element, page: &mut bool, words: &mut bool, field: &mut i32) {
    let is_page = |t: &str| matches!(t.split_whitespace().next(), Some("PAGE" | "NUMPAGES" | "SECTIONPAGES"));
    match &*e.name {
        "fldSimple" if e.attr("instr").is_some_and(is_page) => *page = true,
        "instrText" => *page |= is_page(&e.text),
        "fldChar" => match e.attr("fldCharType") {
            Some("begin") => *field += 1,
            Some("end") => *field -= 1,
            _ => {}
        },
        "t" if *field <= 0 => {
            // "Page 3 of 10", in a few languages, is a page number too.
            let plain = e.text.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
            *words |= !matches!(&*plain, "" | "page" | "of" | "seite" | "von" | "sur" | "página" | "de");
        }
        "drawing" | "pict" => *words = true,
        _ => e.children.iter().for_each(|c| running(c, page, words, field)),
    }
}

/// A field that's begun: what it says, and whether its text has.
struct Field {
    says: String,
    shown: bool,
}

struct Reading<'a> {
    file: &'a Package<'a>,
    links: &'a Links,
    styles: Styles<'a>,
    lists: Lists<'a>,
    theme: Theme,
    fonts: Fonts,
    facing: bool,
    numbered: HashMap<String, (bool, bool)>,
    left_out: BTreeMap<String, u32>,
    paras: Vec<Para>,
    tables: BTreeMap<String, Table>,
    images: Vec<Image>,
    /// The number of each picture's part that's been read; None if it can't be shown.
    found: HashMap<String, Option<usize>>,
    image_bytes: usize,
    /// Those that text is in: one can go on over several paragraphs.
    fields: Vec<Field>,
    cell: Option<Cell>,
    next: usize,
    /// The next paragraph starts a page.
    breaks: bool,
    /// The first section's, once it's ended, and where the one being read starts.
    page: Option<Page>,
    section: usize,
}

/// A paragraph being read: what its pieces all are, and the runs of the one at hand.
struct Open<'e> {
    para: Para,
    said: Said,
    runs: Vec<Run>,
    /// Text boxes in it, which come after it.
    boxes: Vec<&'e Element>,
    /// How many of its paragraphs there are so far.
    pieces: usize,
}

impl<'a> Reading<'a> {
    fn left(&mut self, what: &str) {
        *self.left_out.entry(what.to_owned()).or_default() += 1;
    }

    fn id(&mut self, kind: char) -> String {
        self.next += 1;
        format!("{kind}{:x}", self.next)
    }

    fn blocks(&mut self, all: &[Element]) -> Result<(), Error> {
        for e in all {
            match &*e.name {
                "p" => self.para(e)?,
                "tbl" => self.table(e)?,
                "sdt" => self.blocks(e.child("sdtContent").map_or(&[], |c| &c.children))?,
                "ins" | "moveTo" | "customXml" | "smartTag" => self.blocks(&e.children)?,
                "AlternateContent" => self.blocks(choice(e))?,
                "oMathPara" | "oMath" => self.left("equation"),
                "altChunk" => self.left("object"),
                _ => {}
            }
        }
        Ok(())
    }

    fn push(&mut self, mut p: Para) -> Result<(), Error> {
        if self.paras.len() >= MAX_PARAS {
            return Err(Error::TooLong);
        }
        p.cell = self.cell.clone();
        // A page can't start in a table: the next paragraph after it does.
        if p.cell.is_none() && std::mem::take(&mut self.breaks) {
            p.breaks = true;
        }
        self.paras.push(p);
        Ok(())
    }

    fn para(&mut self, e: &Element) -> Result<(), Error> {
        let pr = e.child("pPr");
        let id = pr.and_then(|p| p.val("pStyle"));
        let shape = self.styles.shape(id).and(pr);
        let style = self.styles.kind(id).or_else(|| shape.outline.and_then(heading)).unwrap_or("body");
        self.breaks |= shape.breaks == Some(true);
        let said = self.styles.text(id, &self.theme);
        // What's after its last word, for one with none.
        let mark = said.clone().and(pr.and_then(|p| p.child("rPr")), &self.theme);
        let mut open =
            Open { para: self.shaped(style, &shape), said, runs: vec![], boxes: vec![], pieces: 0 };
        self.inline(&e.children, &mut open, None)?;
        if !open.runs.is_empty() || open.pieces == 0 {
            if open.runs.is_empty() {
                let look = mark.look(style, None, &mut self.fonts);
                open.para.end = Some(look).filter(|l| *l != Look::default());
            }
            self.piece(&mut open)?;
        }
        for b in std::mem::take(&mut open.boxes) {
            self.blocks(&b.children)?;
        }
        if let Some(sect) = pr.and_then(|p| p.child("sectPr")) {
            self.end_section(Some(sect));
        }
        Ok(())
    }

    fn shaped(&mut self, style: &str, shape: &Shape) -> Para {
        let level = shape.level.unwrap_or(0);
        let mark = shape.list.as_deref().filter(|id| *id != "0").and_then(|id| self.lists.next(id, level));
        if mark.as_ref().is_some_and(|m| !m.alike) {
            self.left("numbering");
        }
        let (list, number) = (mark.as_ref().map(|m| m.kind), mark.as_ref().and_then(|m| m.number));
        // How far in one that's in no list is, to the nearest level.
        let own = look::own_indent(style) as f32;
        let further =
            ((shape.indent.unwrap_or(0.0) - own) / STEP).round().clamp(0.0, MAX_LEVEL as f32) as usize;
        let level = if list.is_some() { level.min(MAX_LEVEL) } else { further };
        let align = match shape.align.as_deref() {
            Some("center") => Some("center"),
            Some("right" | "end") => Some("right"),
            Some("both" | "distribute") => Some("justify"),
            _ => None,
        };
        let line = shape.line.unwrap_or(1.0).clamp(0.5, 5.0);
        let line = (line * 100.0).round() / 100.0;
        Para {
            style: style.into(),
            align: align.map(str::to_owned),
            list: list.map(str::to_owned),
            number,
            level: Some(level as u8).filter(|n| *n > 0),
            line: ((line - look::line_of(style)).abs() > 0.05).then_some(line),
            ..Para::default()
        }
    }

    /// End the paragraph at hand, and go on with another like it.
    fn piece(&mut self, open: &mut Open) -> Result<(), Error> {
        let runs = tidy(std::mem::take(&mut open.runs));
        self.push(Para { runs, ..open.para.clone() })?;
        // Only the first has a list's mark.
        if open.para.list.take().is_some() {
            open.para.level = Some((open.para.level.unwrap_or(0) + 1).min(MAX_LEVEL as u8));
        }
        open.para.number = None;
        open.para.end = None;
        open.pieces += 1;
        Ok(())
    }

    /// Whether text here is what a field says, not what it shows.
    fn saying(&self) -> bool {
        self.fields.iter().any(|f| !f.shown)
    }

    fn field_link(&self) -> Option<String> {
        self.fields.iter().rev().find_map(|f| hyperlink(&f.says))
    }

    fn inline<'e>(
        &mut self,
        all: &'e [Element],
        open: &mut Open<'e>,
        link: Option<&str>,
    ) -> Result<(), Error> {
        for e in all {
            match &*e.name {
                "r" => self.run(e, open, link)?,
                "hyperlink" => {
                    let to = e.attr("id").and_then(|id| self.links.get(id)).filter(|l| l.outside);
                    let to = to.and_then(|l| address(&l.target));
                    self.inline(&e.children, open, to.as_deref().or(link))?;
                }
                "fldSimple" => {
                    let to = e.attr("instr").and_then(hyperlink);
                    self.inline(&e.children, open, to.as_deref().or(link))?;
                }
                "ins" | "moveTo" | "smartTag" | "customXml" | "dir" | "bdo" => {
                    self.inline(&e.children, open, link)?;
                }
                "sdt" => {
                    self.inline(e.child("sdtContent").map_or(&[], |c| &c.children), open, link)?;
                }
                "AlternateContent" => self.inline(choice(e), open, link)?,
                "oMath" | "oMathPara" => self.left("equation"),
                _ => {}
            }
        }
        Ok(())
    }

    fn run<'e>(&mut self, e: &'e Element, open: &mut Open<'e>, link: Option<&str>) -> Result<(), Error> {
        let pr = e.child("rPr");
        let said = self.styles.over(open.said.clone(), pr.and_then(|p| p.val("rStyle")), &self.theme);
        let said = said.and(pr, &self.theme);
        self.pieces(&e.children, open, &said, link)
    }

    fn pieces<'e>(
        &mut self,
        all: &'e [Element],
        open: &mut Open<'e>,
        said: &Said,
        link: Option<&str>,
    ) -> Result<(), Error> {
        for e in all {
            match &*e.name {
                "fldChar" => match e.attr("fldCharType") {
                    Some("begin") if self.fields.len() < 100 => {
                        self.fields.push(Field { says: String::new(), shown: false });
                    }
                    Some("separate") => {
                        if let Some(f) = self.fields.last_mut() {
                            f.shown = true;
                        }
                    }
                    Some("end") => {
                        self.fields.pop();
                    }
                    _ => {}
                },
                "instrText" => {
                    if let Some(f) = self.fields.last_mut().filter(|f| f.says.len() < 4_000) {
                        f.says += &e.text;
                    }
                }
                _ if self.saying() => {}
                "t" => self.text(&e.text, open, said, link),
                "tab" | "ptab" => self.text("\t", open, said, link),
                "noBreakHyphen" => self.text("\u{2011}", open, said, link),
                "softHyphen" => self.text("\u{ad}", open, said, link),
                "sym" => {
                    let c =
                        e.attr("char").and_then(|c| u32::from_str_radix(c, 16).ok()).and_then(char::from_u32);
                    // One of a symbol font's own means nothing in another.
                    match c.filter(|c| !('\u{e000}'..='\u{f8ff}').contains(c)) {
                        Some(c) => self.text(c.encode_utf8(&mut [0; 4]), open, said, link),
                        None => self.left("symbol"),
                    }
                }
                "br" | "cr" => {
                    if e.attr("type") == Some("column") {
                        continue;
                    }
                    let page = e.attr("type") == Some("page");
                    // A page that ends before the paragraph has any words needs no line.
                    if !page || !open.runs.is_empty() {
                        self.piece(open)?;
                    }
                    self.breaks |= page;
                }
                "drawing" | "pict" => self.drawing(e, open)?,
                "object" => self.left("object"),
                "footnoteReference" => self.left("footnote"),
                "endnoteReference" => self.left("endnote"),
                "commentReference" => self.left("comment"),
                "AlternateContent" => self.pieces(choice(e), open, said, link)?,
                _ => {}
            }
        }
        Ok(())
    }

    fn text(&mut self, text: &str, open: &mut Open, said: &Said, link: Option<&str>) {
        if said.hidden == Some(true) {
            return self.left("hidden");
        }
        if said.raised == Some(true) {
            self.left("raised");
        }
        let one = |c: char| if matches!(c, '\r' | '\n') { ' ' } else { c };
        let text: String =
            text.chars().filter(|&c| c != PICTURE && (c >= ' ' || c.is_whitespace())).map(one).collect();
        if text.is_empty() {
            return;
        }
        let from_field = self.field_link();
        let look = said.look(&open.para.style, link.or(from_field.as_deref()), &mut self.fonts);
        open.runs.push(Run { text, look });
    }

    /// The pictures in `e`, each a paragraph here, and the words in its boxes.
    fn drawing<'e>(&mut self, e: &'e Element, open: &mut Open<'e>) -> Result<(), Error> {
        let mut inside = Inside::default();
        inside.look(e);
        for (id, w, h) in &inside.pictures {
            let Some(image) = self.image(id)? else {
                self.left("picture");
                continue;
            };
            if !open.runs.is_empty() {
                self.piece(open)?;
            }
            let picture = Some(Picture { image, w: *w, h: *h });
            let align = open.para.align.clone();
            self.push(Para { style: "body".into(), align, picture, ..Para::default() })?;
            open.pieces += 1;
        }
        open.boxes.append(&mut inside.boxes.clone());
        if let Some(what) = inside.other {
            self.left(what);
        } else if inside.pictures.is_empty() && inside.boxes.is_empty() {
            self.left("shape");
        }
        Ok(())
    }

    /// The number of the picture relationship `id` names, if it can be shown.
    fn image(&mut self, id: &str) -> Result<Option<usize>, Error> {
        let Some(link) = self.links.get(id).filter(|l| !l.outside) else { return Ok(None) };
        if let Some(n) = self.found.get(&link.target) {
            return Ok(*n);
        }
        let room = (MAX_IMAGES_BYTES - self.image_bytes) as u64;
        let read = if self.images.len() < MAX_IMAGES {
            // One that's too big is left out, not the whole document.
            self.file.bytes(&link.target, MAX_IMAGE.min(room)).unwrap_or_default()
        } else {
            None
        };
        let image = read.and_then(Image::of);
        let n = image.map(|i| {
            self.image_bytes += i.bytes.len();
            self.images.push(i);
            self.images.len() - 1
        });
        self.found.insert(link.target.clone(), n);
        Ok(n)
    }

    fn table(&mut self, e: &Element) -> Result<(), Error> {
        let rows: Vec<&Element> = rows(e);
        let grid: Vec<f32> = e
            .child("tblGrid")
            .iter()
            .flat_map(|g| g.all("gridCol"))
            .map(|c| c.number("w").unwrap_or(0.0))
            .collect();
        let cells = |r: &Element| -> Vec<(usize, usize, bool)> {
            let mut at = r.child("trPr").and_then(|p| p.child("gridBefore")).and_then(|g| g.number("val"));
            let mut at = at.take().unwrap_or(0.0).clamp(0.0, 1_000.0) as usize;
            let all = cells(r).into_iter().enumerate().map(|(i, c)| {
                let pr = c.child("tcPr");
                let span = pr.and_then(|p| p.child("gridSpan")).and_then(|g| g.number("val"));
                let from = at;
                at += span.unwrap_or(1.0).clamp(1.0, 1_000.0) as usize;
                // Under one that's merged with it.
                let under =
                    pr.and_then(|p| p.child("vMerge")).is_some_and(|m| m.attr("val") != Some("restart"));
                (i, from, under)
            });
            all.collect()
        };
        // Where cells start: a line of the grid that none does is none of Writer's.
        let mut starts: Vec<usize> = rows.iter().flat_map(|r| cells(r)).map(|c| c.1).collect();
        starts.sort_unstable();
        starts.dedup();
        let fits = self.cell.is_none()
            && !starts.is_empty()
            && starts.len() <= MAX_COLUMNS
            && starts.len() * rows.len() <= MAX_CELLS;
        if !fits {
            if self.cell.is_none() && !starts.is_empty() {
                self.left("table");
            }
            for c in rows.iter().flat_map(|r| self::cells(r)) {
                self.blocks(&c.children)?;
            }
            return Ok(());
        }
        // Two with nothing between them are two.
        if self.paras.last().is_some_and(|p| p.cell.is_some()) {
            self.push(Para { style: "body".into(), ..Para::default() })?;
        }
        let id = self.id('t');
        let end = grid.len().max(starts.last().map_or(0, |s| s + 1));
        let columns: Vec<Column> = starts
            .iter()
            .enumerate()
            .map(|(i, &from)| {
                let to = starts.get(i + 1).copied().unwrap_or(end);
                let w: f32 = grid.iter().take(to).skip(from).sum::<f32>() / TWIPS;
                Column { id: self.id('c'), w: if (1.0..=8_000.0).contains(&w) { w.round() } else { 96.0 } }
            })
            .collect();
        for r in &rows {
            let (row, places) = (self.id('r'), cells(r));
            let all = self::cells(r);
            for (k, column) in columns.iter().enumerate() {
                self.cell = Some(Cell { table: id.clone(), row: row.clone(), column: column.id.clone() });
                let before = self.paras.len();
                if let Some(&(i, _, under)) = places.iter().find(|c| c.1 == starts[k])
                    && !under
                {
                    self.blocks(&all[i].children)?;
                }
                if self.paras.len() == before {
                    self.push(Para { style: "body".into(), ..Para::default() })?;
                }
            }
        }
        self.cell = None;
        let pr = e.child("tblPr");
        let own = pr.and_then(|p| p.child("tblBorders")).and_then(lined);
        let of_cells = || {
            let mut all = rows.iter().flat_map(|r| self::cells(r));
            all.any(|c| c.child("tcPr").and_then(|p| p.child("tcBorders")).and_then(lined) == Some(true))
        };
        let lines =
            own.or_else(|| self.styles.lines(pr.and_then(|p| p.val("tblStyle")))) == Some(true) || of_cells();
        let head = rows.first().and_then(|r| r.child("trPr")).and_then(|p| p.flag("tblHeader")) == Some(true);
        self.tables.insert(id, Table { columns, head, bare: !lines });
        Ok(())
    }

    /// End the section that started at paragraph `self.section`, whose paper `sect` says.
    fn end_section(&mut self, sect: Option<&Element>) {
        let (mut numbers, mut words) = (false, 0);
        for r in sect.iter().flat_map(|s| s.children.iter()) {
            if matches!(&*r.name, "headerReference" | "footerReference")
                && let Some((n, w)) = r.attr("id").and_then(|id| self.numbered.get(id))
            {
                numbers |= *n;
                if *w {
                    words += 1;
                }
            }
        }
        for _ in 0..words {
            self.left("header");
        }
        if sect.and_then(|s| s.child("cols")).and_then(|c| c.number("num")).is_some_and(|n| n > 1.0) {
            self.left("columns");
        }
        // One that says nothing of its headers has those of the one before.
        let says = sect.is_some_and(|s| s.children.iter().any(|c| c.name.ends_with("Reference")));
        let from = std::mem::replace(&mut self.section, self.paras.len());
        let last = self.paras[..from].iter().rev().find_map(|p| p.section.as_ref()).or(self.page.as_ref());
        let numbers = if says { numbers } else { last.is_some_and(|p| p.numbers) };
        let page = page(sect, numbers, self.facing && self.page.is_none());
        let Some(last) = last else {
            self.page = Some(page);
            return;
        };
        let same = Page { facing: false, ..last.clone() } == page;
        let on = sect.and_then(|s| s.val("type")) == Some("continuous");
        if from >= self.paras.len() || (same && on) {
            return;
        }
        // A section can't start in a table: a line before it does.
        if self.paras[from].cell.is_some() {
            self.paras.insert(from, Para { style: "body".into(), ..Para::default() });
            self.section += 1;
        }
        let first = &mut self.paras[from];
        if same {
            first.breaks = true;
        } else {
            first.section = Some(page);
            first.breaks = false;
        }
    }

    /// Have lists whose numbers go on past what isn't in them say so, as Writer's start again.
    fn number(&mut self) {
        // Each level's list and the number it's at, as Writer counts (`markers` in `mirror.ts`).
        let mut open: Vec<(bool, u32)> = Vec::new();
        let mut wrong = 0;
        for i in 0..self.paras.len() {
            let (before, rest) = self.paras.split_at_mut(i);
            let p = &mut rest[0];
            let Some(list) = &p.list else { continue };
            let (numbers, level) = (list == "number", p.level.unwrap_or(0) as usize);
            let next = |open: &[(bool, u32)]| {
                open.get(level).filter(|(is, _)| *is == numbers).map_or(1, |(_, n)| n + 1)
            };
            let apart = before.last().is_none_or(|w| w.list.is_none() || w.cell != p.cell);
            // One that starts deeper leaves those above it where they were.
            let on = |n| n == next(&open) && !open.is_empty() && (n > 1 || level > 0);
            if apart && p.number.is_some_and(on) {
                p.goes_on = true;
            } else if apart {
                open.clear();
            }
            let n = next(&open);
            open.resize(level + 1, (false, 0));
            open[level] = (numbers, n);
            if p.number.is_some_and(|said| said != n) {
                wrong += 1;
            }
        }
        for _ in 0..wrong {
            self.left("numbering");
        }
    }

    /// There's always a paragraph to write in, and one after a table.
    fn whole(&mut self) {
        if self.paras.last().is_none_or(|p| p.cell.is_some()) {
            self.paras.push(Para { style: "body".into(), ..Para::default() });
        }
        // Nothing comes before the first page.
        self.paras[0].breaks = false;
    }
}

/// `t`'s rows, and `r`'s cells, in or out of a content control.
fn rows(t: &Element) -> Vec<&Element> {
    held(t, "tr")
}
fn cells(r: &Element) -> Vec<&Element> {
    held(r, "tc")
}
fn held<'e>(e: &'e Element, name: &str) -> Vec<&'e Element> {
    let of = |c: &'e Element| match &*c.name {
        n if n == name => vec![c],
        "sdt" | "sdtContent" | "ins" | "customXml" => held(c, name),
        _ => vec![],
    };
    e.children.iter().flat_map(of).collect()
}

/// The first way of showing something that the file offers.
fn choice(e: &Element) -> &[Element] {
    let first = e.child("Choice").or_else(|| e.child("Fallback"));
    first.map_or(&[], |c| &c.children)
}

/// What a drawing has in it.
#[derive(Default)]
struct Inside<'e> {
    /// Each picture's relationship and size, in px.
    pictures: Vec<(String, f32, f32)>,
    boxes: Vec<&'e Element>,
    other: Option<&'static str>,
}

impl<'e> Inside<'e> {
    fn look(&mut self, e: &'e Element) {
        // The size of all of it, which a picture alone in it has.
        let extent = e.find("extent").and_then(|x| Some((x.number("cx")? / EMU, x.number("cy")? / EMU)));
        self.walk(e, extent.unwrap_or((0.0, 0.0)));
    }

    fn walk(&mut self, e: &'e Element, size: (f32, f32)) {
        let fits =
            |n: f32| if (1.0..=4_000.0).contains(&n) { n.round() } else { n.round().clamp(1.0, 4_000.0) };
        match &*e.name {
            "txbxContent" => self.boxes.push(e),
            "AlternateContent" => choice(e).iter().for_each(|c| self.walk(c, size)),
            "pic" => {
                let own = e.child("spPr").and_then(|s| s.child("xfrm")).and_then(|x| x.child("ext"));
                let own = own.and_then(|x| Some((x.number("cx")? / EMU, x.number("cy")? / EMU)));
                let (w, h) = if size.0 >= 1.0 { size } else { own.unwrap_or((400.0, 400.0)) };
                if let Some(id) = e.find("blip").and_then(|b| b.attr("embed").or_else(|| b.attr("link"))) {
                    self.pictures.push((id.to_owned(), fits(w), fits(h)));
                }
            }
            "imagedata" => {
                if let Some(id) = e.attr("id") {
                    self.pictures.push((id.to_owned(), fits(size.0), fits(size.1)));
                }
            }
            // Several shapes together: each has a size of its own.
            "wgp" | "wpc" | "group" => e.children.iter().for_each(|c| self.walk(c, (0.0, 0.0))),
            "chart" => self.other = Some("chart"),
            "relIds" => self.other = Some("diagram"),
            _ => {
                let size = e.attr("style").and_then(css_size).unwrap_or(size);
                e.children.iter().for_each(|c| self.walk(c, size));
            }
        }
    }
}

/// English Metric Units in a px.
const EMU: f32 = 9525.0;

/// The size an old drawing's `style` says, in px.
fn css_size(style: &str) -> Option<(f32, f32)> {
    let side = |name: &str| {
        let v = style.split(';').find_map(|s| s.trim().strip_prefix(name)?.trim().strip_prefix(':'))?.trim();
        let (n, px) =
            [("pt", 96.0 / 72.0), ("in", 96.0), ("cm", 96.0 / 2.54), ("mm", 96.0 / 25.4), ("px", 1.0)]
                .iter()
                .find_map(|(unit, px)| Some((v.strip_suffix(unit)?, px)))?;
        n.parse::<f32>().ok().map(|n| n * px)
    };
    Some((side("width")?, side("height")?))
}

/// The address a field saying `says` goes to, if it's a link.
fn hyperlink(says: &str) -> Option<String> {
    let rest = says.trim().strip_prefix("HYPERLINK")?.trim_start();
    // One that starts with a switch goes to a place in the file.
    address(rest.strip_prefix('"')?.split('"').next()?)
}

/// `to`, if it's an address Writer opens (`links.ts`): of the web, or of someone's mail.
fn address(to: &str) -> Option<String> {
    let to = to.trim();
    let lower = to.to_lowercase();
    let web = ["http://", "https://"].iter().any(|s| {
        lower.strip_prefix(s).and_then(|r| r.chars().next()).is_some_and(|c| !matches!(c, '/' | '?' | '#'))
    });
    let mail = lower
        .strip_prefix("mailto:")
        .and_then(|r| r.split('?').next())
        .is_some_and(|r| r.split_once('@').is_some_and(|(who, at)| !who.is_empty() && !at.is_empty()));
    let plain = to.chars().all(|c| !c.is_whitespace() && !c.is_control()) && to.chars().count() <= 2_000;
    ((web || mail) && plain).then(|| to.to_owned())
}

/// `runs` with those that look the same together.
fn tidy(runs: Vec<Run>) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    for r in runs {
        match out.last_mut().filter(|l| l.look == r.look) {
            Some(l) => l.text += &r.text,
            None => out.push(r),
        }
    }
    out
}
