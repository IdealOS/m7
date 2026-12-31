//! What the file's styles and lists say.

use std::collections::{HashMap, HashSet};

use crate::look::{Said, Theme};
use crate::xml::Element;

/// How many styles one may be based on, in a row.
const DEEPEST: usize = 20;

/// What `pPr`s say of a paragraph, one over another.
#[derive(Debug, Clone, Default)]
pub struct Shape {
    pub align: Option<String>,
    /// Its lines' height, as a share of a line's; None said another way.
    pub line: Option<f32>,
    /// How far in it is, in twentieths of a point.
    pub indent: Option<f32>,
    pub list: Option<String>,
    pub level: Option<usize>,
    pub outline: Option<usize>,
    pub breaks: Option<bool>,
}

impl Shape {
    pub fn and(mut self, pr: Option<&Element>) -> Shape {
        let Some(pr) = pr else { return self };
        let own = |v: Option<&str>| v.map(str::to_owned);
        self.align = own(pr.val("jc")).or(self.align);
        if let Some(s) = pr.child("spacing")
            && let Some(n) = s.number("line")
        {
            let whole = matches!(s.attr("lineRule"), None | Some("auto"));
            self.line = whole.then_some(n / 240.0);
        }
        if let Some(i) = pr.child("ind") {
            self.indent = i.number("left").or_else(|| i.number("start")).or(self.indent);
        }
        if let Some(n) = pr.child("numPr") {
            self.list = own(n.val("numId")).or(self.list);
            self.level = n.val("ilvl").and_then(|v| v.parse().ok()).or(self.level);
        }
        self.outline = pr.val("outlineLvl").and_then(|v| v.parse().ok()).or(self.outline);
        self.breaks = pr.flag("pageBreakBefore").or(self.breaks);
        self
    }
}

#[derive(Default)]
pub struct Styles<'a> {
    by_id: HashMap<&'a str, &'a Element>,
    /// The style of paragraphs that say none.
    usual: Option<&'a str>,
    defaults: Option<&'a Element>,
}

impl<'a> Styles<'a> {
    pub fn of(root: Option<&'a Element>) -> Styles<'a> {
        let Some(root) = root else { return Styles::default() };
        let is_usual = |s: &&Element| {
            s.attr("type") == Some("paragraph") && matches!(s.attr("default"), Some("1" | "true" | "on"))
        };
        Styles {
            by_id: root.all("style").filter_map(|s| Some((s.attr("styleId")?, s))).collect(),
            usual: root.all("style").find(is_usual).and_then(|s| s.attr("styleId")),
            defaults: root.child("docDefaults"),
        }
    }

    /// Style `id` and those it's based on, itself first.
    fn chain(&self, id: Option<&str>) -> Vec<&'a Element> {
        let next = |s: &&'a Element| self.by_id.get(s.val("basedOn")?).copied();
        std::iter::successors(id.and_then(|i| self.by_id.get(i)).copied(), next).take(DEEPEST).collect()
    }

    fn para(&self, id: Option<&str>) -> Vec<&'a Element> {
        self.chain(id.filter(|i| self.by_id.contains_key(i)).or(self.usual))
    }

    /// How text in paragraph style `id` looks, and what its paragraphs are like.
    pub fn text(&self, id: Option<&str>, theme: &Theme) -> Said {
        let base = self.defaults.and_then(|d| d.child("rPrDefault")).and_then(|d| d.child("rPr"));
        let said = Said::default().and(base, theme);
        self.para(id).iter().rev().fold(said, |s, e| s.and(e.child("rPr"), theme))
    }
    pub fn shape(&self, id: Option<&str>) -> Shape {
        let base = self.defaults.and_then(|d| d.child("pPrDefault")).and_then(|d| d.child("pPr"));
        let shape = Shape::default().and(base);
        self.para(id).iter().rev().fold(shape, |s, e| s.and(e.child("pPr")))
    }

    /// `said` with character style `id` over it.
    pub fn over(&self, said: Said, id: Option<&str>, theme: &Theme) -> Said {
        self.chain(id).iter().rev().fold(said, |s, e| s.and(e.child("rPr"), theme))
    }

    /// Writer's style for paragraph style `id`, if there's one.
    pub fn kind(&self, id: Option<&str>) -> Option<&'static str> {
        self.para(id).iter().find_map(|s| {
            let name = s.val("name")?.to_lowercase();
            Some(match name.as_str() {
                "title" => "title",
                "subtitle" => "subtitle",
                "quote" | "intense quote" | "quotations" => "quote",
                "code" | "html preformatted" | "preformatted text" | "source code" => "code",
                _ => heading(name.strip_prefix("heading ")?.trim().parse::<usize>().ok()?.checked_sub(1)?)?,
            })
        })
    }

    /// Whether tables of style `id` have lines: None if it doesn't say.
    pub fn lines(&self, id: Option<&str>) -> Option<bool> {
        self.chain(id).iter().find_map(|s| lined(s.child("tblPr")?.child("tblBorders")?))
    }
}

/// The heading for outline level `n`, from 0.
pub fn heading(n: usize) -> Option<&'static str> {
    Some(match n {
        0 => "h1",
        1 => "h2",
        2..=8 => "h3",
        _ => return None,
    })
}

/// Whether any of `borders` is a line. None if it names none.
pub fn lined(borders: &Element) -> Option<bool> {
    let all = &borders.children;
    let line = |b: &Element| !matches!(b.attr("val"), None | Some("nil" | "none"));
    (!all.is_empty()).then(|| all.iter().any(line))
}

/// The levels a list has.
const LEVELS: usize = 9;

/// The file's lists, and how far each has got.
#[derive(Default)]
pub struct Lists<'a> {
    /// Each list's own element and the one that says what its levels are, by its number.
    all: HashMap<&'a str, (&'a Element, &'a Element)>,
    /// The number each level is at. Lists of one kind count together.
    at: HashMap<&'a str, [Option<u32>; LEVELS]>,
    begun: HashSet<&'a str>,
}

/// What one paragraph of a list has.
pub struct Mark {
    /// `bullet` or `number`.
    pub kind: &'static str,
    pub number: Option<u32>,
    /// Whether it's written as Writer writes it.
    pub alike: bool,
}

impl<'a> Lists<'a> {
    pub fn of(root: Option<&'a Element>) -> Lists<'a> {
        let Some(root) = root else { return Lists::default() };
        let kinds: HashMap<&str, &Element> =
            root.all("abstractNum").filter_map(|a| Some((a.attr("abstractNumId")?, a))).collect();
        let of = |n: &'a Element| Some((n.attr("numId")?, (n, *kinds.get(n.val("abstractNumId")?)?)));
        Lists { all: root.all("num").filter_map(of).collect(), ..Lists::default() }
    }

    /// The mark of the next paragraph of list `id`, at `level`; None if it has none.
    pub fn next(&mut self, id: &str, level: usize) -> Option<Mark> {
        let (&id, &(own, kind)) = self.all.get_key_value(id)?;
        let level = level.min(LEVELS - 1);
        let name = level.to_string();
        let is = |l: &&Element| l.attr("ilvl") == Some(&name);
        let over = own.all("lvlOverride").find(is);
        let says = over.and_then(|o| o.child("lvl")).or_else(|| kind.all("lvl").find(is));
        let number = |e: Option<&Element>, name| e?.val(name)?.parse::<u32>().ok().filter(|n| *n < 100_000);
        let at = self.at.entry(kind.attr("abstractNumId").unwrap_or_default()).or_default();
        // A list that says where it starts does, the first time it's come to.
        if self.begun.insert(id) && number(over, "startOverride").is_some() {
            at[level] = None;
        }
        let start = number(over, "startOverride").or_else(|| number(says, "start")).unwrap_or(1);
        let n = at[level].map_or(start, |n| n + 1);
        at[level] = Some(n);
        at[level + 1..].fill(None);
        let format = says.and_then(|l| l.val("numFmt")).unwrap_or("decimal");
        let text = says.and_then(|l| l.val("lvlText")).unwrap_or_default();
        match format {
            "none" => None,
            "bullet" => Some(Mark { kind: "bullet", number: None, alike: true }),
            _ => Some(Mark {
                kind: "number",
                number: Some(n),
                alike: format == ["decimal", "lowerLetter", "lowerRoman"][level % 3]
                    && text.matches('%').count() < 2,
            }),
        }
    }
}
