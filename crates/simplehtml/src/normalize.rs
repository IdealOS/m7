//! Untrusted HTML to a simple HTML tree.
//!
//! html5ever parses the markup as a browser would, repairing what's broken.
//! Then one walk keeps the elements the renderer supports, drops scripts,
//! forms and embedded content, resolves the cascade (the browser's defaults,
//! legacy attributes such as `bgcolor` and `<font>`, `<style>` rules and
//! `style` attributes) into computed styles, and writes the tree within its
//! [`Limits`]. Nothing here runs, fetches or re-serializes HTML.

use std::collections::HashMap;

use html5ever::{LocalName, local_name};

use crate::css::{self, Media, Rule, Selector};
use crate::dom::{DOCUMENT, Data, Dom};
use crate::style::{self, Display, Length, Style, TextAlign, WhiteSpace};
use crate::tree::{Command, Doc, Image, ImageSrc, Kind, Limits, Node, NodeId, Profile, Role, VERSION};

/// Something normalizing a page left out, for the dropped-feature census.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
pub enum Dropped {
    /// A CSS property the renderer doesn't read (`position`).
    Property(String),
    /// A property it reads, with a kind of value it can't use (`display:
    /// flex`, `width: calc()`): see [`style::value_class`].
    Value(String, String),
    /// A value it uses as something simpler (`display: flex`, laid out as a block).
    Approximated(String, String),
    /// An element with content that isn't shown, or is shown only as a card
    /// or its label (`form` controls, `iframe`, `svg`).
    Element(String),
}

impl std::fmt::Display for Dropped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Dropped::Property(p) => write!(f, "property `{p}`"),
            Dropped::Value(p, v) => write!(f, "value `{p}: {v}`"),
            Dropped::Approximated(p, v) => write!(f, "value `{p}: {v}`, approximated"),
            Dropped::Element(e) => write!(f, "element `{e}`"),
        }
    }
}

/// What a page lost to normalizing: each [`Dropped`] thing, and how many
/// times (declarations are counted for each element they apply to).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Census {
    pub dropped: std::collections::BTreeMap<Dropped, u32>,
}

/// The census as it's taken: what's counted, and each declaration's verdict
/// once worked out.
#[derive(Default)]
struct Counting {
    census: Census,
    verdicts: HashMap<(String, String), Option<Dropped>>,
}

impl Counting {
    fn add(&mut self, d: Dropped) {
        *self.census.dropped.entry(d).or_default() += 1;
    }

    fn declaration(&mut self, name: &str, value: &str) {
        let key = (name.to_string(), value.to_string());
        let d = self
            .verdicts
            .entry(key)
            .or_insert_with(|| match style::verdict(name, value) {
                style::Verdict::Applied => None,
                style::Verdict::UnknownProperty => Some(Dropped::Property(name.to_string())),
                style::Verdict::UnusedValue => {
                    Some(Dropped::Value(name.to_string(), style::value_class(value)))
                }
                style::Verdict::Approximated => {
                    Some(Dropped::Approximated(name.to_string(), style::value_class(value)))
                }
            })
            .clone();
        if let Some(d) = d {
            self.add(d);
        }
    }
}

/// [`normalize_with`], counting what it leaves out: CSS properties it doesn't
/// read, values it can't use, and elements whose content isn't shown. Slower
/// than normalizing alone; for the census tool (`make html-census`), which
/// ranks them over many pages so the renderer's next features follow what
/// real mail loses.
pub fn normalize_census(html: &str, limits: &Limits) -> (Doc, Census) {
    let dom = Dom::parse(html);
    let mut rules = Vec::new();
    collect_sheets(&dom, DOCUMENT, Profile::Untrusted, &mut rules);
    let bands = bands(&rules, limits.bands);
    let mut b = Builder::new(&dom, rules, bands, limits);
    b.counting = Some(std::cell::RefCell::new(Counting::default()));
    b.build();
    let counting = b.counting.take().expect("set above").into_inner();
    (b.finish(), counting.census)
}

/// Normalizes a document within the default limits.
pub fn normalize(html: &str) -> Doc {
    normalize_with(html, &Limits::default())
}

pub fn normalize_with(html: &str, limits: &Limits) -> Doc {
    normalize_at(html, None, limits)
}

/// [`normalize_with`] for a page from `base` (an `http:` or `https:` URL, such
/// as a feed's): relative links and image sources resolve against it, as a
/// browser would, so they become web links and remote images. Links to a
/// `#name` in the page stay as they are. A base that isn't an absolute web
/// URL is ignored.
pub fn normalize_at(html: &str, base: Option<&str>, limits: &Limits) -> Doc {
    normalize_inner(html, base, Profile::Untrusted, limits)
}

/// A first-party page (an app's help, the system's docs: see [`Profile`]),
/// within the first-party limits.
pub fn normalize_first_party(html: &str) -> Doc {
    normalize_profile(html, Profile::FirstParty)
}

/// A document of `profile`, within that profile's limits.
pub fn normalize_profile(html: &str, profile: Profile) -> Doc {
    normalize_inner(html, None, profile, &Limits::of(profile))
}

fn normalize_inner(html: &str, base: Option<&str>, profile: Profile, limits: &Limits) -> Doc {
    let _span = tracing::info_span!("normalize").entered();
    let dom = tracing::info_span!("normalize.parse").in_scope(|| Dom::parse(html));
    let mut rules = Vec::new();
    let bands = tracing::info_span!("normalize.style_sheets").in_scope(|| {
        collect_sheets(&dom, DOCUMENT, profile, &mut rules);
        bands(&rules, limits.bands)
    });
    let mut b = Builder::new(&dom, rules, bands, limits);
    b.profile = profile;
    b.base = base.and_then(crate::url::Base::parse);
    // The cascade, as each element's computed style, and the tree built with it.
    tracing::info_span!("normalize.cascade").in_scope(|| b.build());
    tracing::info_span!("normalize.finish").in_scope(|| b.finish())
}

/// A bare number as a length in px, as browsers read `font-size: 12` in quirks
/// mode: <https://quirks.spec.whatwg.org/#the-unitless-length-quirk>. Anything
/// else is `None`.
fn unitless_length(v: &str) -> Option<String> {
    let t = v.trim();
    let digits = t.strip_prefix(['+', '-']).unwrap_or(t);
    let number = !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && digits.bytes().any(|b| b.is_ascii_digit())
        && t.parse::<f32>().is_ok();
    number.then(|| format!("{t}px"))
}

/// For a `text-align` value that sets the alignment, whether it's one of the
/// legacy values (`-webkit-center` and its kin) that a table resets; `None`
/// for one that changes nothing. Reads it as [`style::text_align`] does,
/// without making it lower case.
fn legacy_text_align(v: &str) -> Option<bool> {
    const VALUES: [&str; 13] = [
        "left",
        "right",
        "center",
        "middle",
        "justify",
        "start",
        "end",
        "-webkit-left",
        "-webkit-right",
        "-webkit-center",
        "-moz-left",
        "-moz-right",
        "-moz-center",
    ];
    let v = v.trim();
    VALUES.iter().find(|k| k.eq_ignore_ascii_case(v)).map(|k| k.starts_with('-'))
}

/// Every `<style>` element's sheet, in document order.
/// The rules of the `<style>` elements under `root`. In a first-party
/// document, not those in untrusted content (`data-untrusted`): its sheets
/// would style the page around it.
fn collect_sheets(dom: &Dom, root: usize, profile: Profile, rules: &mut Vec<Rule>) {
    for i in dom.descendants(root) {
        if dom.is_element(i, local_name!("style"))
            && !(profile == Profile::FirstParty && in_untrusted(dom, i))
        {
            let mut text = String::new();
            dom.text(i, &mut text);
            css::parse_sheet(&text, rules);
        }
    }
}

/// Whether element `i` is in a `data-untrusted` element.
fn in_untrusted(dom: &Dom, mut i: usize) -> bool {
    while let Some(p) = dom.nodes[i].parent {
        if dom.attr(p, "data-untrusted").is_some() {
            return true;
        }
        i = p;
    }
    false
}

/// Where the width bands start: 0, then each width at which a media rule
/// starts or stops applying, the most used first when there are too many.
fn bands(rules: &[Rule], max: usize) -> Vec<u32> {
    let mut uses: HashMap<u32, usize> = HashMap::new();
    for media in rules.iter().filter_map(|r| r.media.as_ref()) {
        for &(lo, hi) in &media.0 {
            if lo > 0 {
                *uses.entry(lo).or_default() += 1;
            }
            if hi < u32::MAX {
                *uses.entry(hi.saturating_add(1)).or_default() += 1;
            }
        }
    }
    let mut starts: Vec<(u32, usize)> = uses.into_iter().collect();
    starts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut out: Vec<u32> =
        std::iter::once(0).chain(starts.into_iter().map(|s| s.0)).take(max.max(1)).collect();
    out.sort_unstable();
    out
}

/// A declaration on its way through the cascade.
struct Declared<'r> {
    origin: Origin,
    important: bool,
    specificity: u32,
    /// The rule's place among the sheets' rules.
    order: usize,
    name: String,
    value: String,
    media: Option<&'r Media>,
}

/// How many full selector matches one document may take.
const MATCH_BUDGET: u32 = 2_000_000;

/// Where a declaration comes from, lowest priority first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Origin {
    Browser,
    Attribute,
    Sheet,
    Inline,
}

struct Builder<'a> {
    dom: &'a Dom,
    /// For each element being built, outermost first: in which bands its
    /// `text-align` came from HTML's `align` attribute or `<center>`
    /// (`-webkit-center` and its kin, bit `b` for band `b`), which a table
    /// inside resets to `start`, as Blink does. Kept beside the styles, not
    /// in them, as no tree needs it.
    legacy_align: Vec<u64>,
    /// The bands [`Self::compute`] last found that in.
    computed_legacy: std::cell::Cell<u64>,
    /// The `background-image` address [`Self::compute`] last found (in the
    /// first band that has one), for the picture node it makes.
    computed_background: std::cell::RefCell<Option<String>>,
    rules: Vec<Rule>,
    /// Rules by the key of their selector's last compound: `#id`, `.class`,
    /// a tag, or `*` for the rest. Values are (rule, selector, ancestor bits).
    index: HashMap<String, Vec<(usize, usize, u64)>>,
    /// Full selector matches left: a page built to make matching slow stops
    /// being styled by its sheets rather than taking the worker's time.
    budget: std::cell::Cell<u32>,
    bands: Vec<u32>,
    limits: &'a Limits,
    nodes: Vec<Node>,
    styles: Vec<Style>,
    style_keys: HashMap<String, u16>,
    /// Where each style's key is written to be looked up: one buffer for
    /// them all, so a key costs an allocation only when it's new.
    key: String,
    sets: Vec<Vec<u16>>,
    set_keys: HashMap<Vec<u16>, u16>,
    links: Vec<String>,
    commands: Vec<(NodeId, Command)>,
    link_keys: HashMap<String, u32>,
    text_bytes: usize,
    cells: usize,
    truncated: bool,
    /// Nodes whose role came from a `role` attribute: post passes leave them be.
    explicit_role: Vec<bool>,
    labelled_by: Vec<(NodeId, String)>,
    link_color: Option<String>,
    /// Counting what's dropped, for [`normalize_census`].
    counting: Option<std::cell::RefCell<Counting>>,
    /// What relative URLs resolve against, if anything.
    base: Option<crate::url::Base>,
    /// The document's profile, and whether what's being built is untrusted
    /// content in a first-party document (inside a `data-untrusted` element).
    profile: Profile,
    untrusted: bool,
}

impl<'a> Builder<'a> {
    fn new(dom: &'a Dom, rules: Vec<Rule>, bands: Vec<u32>, limits: &'a Limits) -> Builder<'a> {
        let mut index: HashMap<String, Vec<(usize, usize, u64)>> = HashMap::new();
        for (ri, r) in rules.iter().enumerate() {
            for (si, s) in r.selectors.iter().enumerate() {
                index.entry(key(s)).or_default().push((ri, si, s.ancestor_bits()));
            }
        }
        Builder {
            dom,
            rules,
            index,
            budget: std::cell::Cell::new(MATCH_BUDGET),
            bands,
            limits,
            // As deep as elements may nest, so it never grows.
            legacy_align: Vec::with_capacity(limits.depth + 2),
            computed_legacy: std::cell::Cell::new(0),
            computed_background: std::cell::RefCell::new(None),
            nodes: Vec::new(),
            styles: Vec::new(),
            style_keys: HashMap::new(),
            key: String::new(),
            sets: Vec::new(),
            set_keys: HashMap::new(),
            links: Vec::new(),
            commands: Vec::new(),
            link_keys: HashMap::new(),
            text_bytes: 0,
            cells: 0,
            truncated: false,
            explicit_role: Vec::new(),
            labelled_by: Vec::new(),
            link_color: None,
            counting: None,
            base: None,
            profile: Profile::Untrusted,
            untrusted: false,
        }
    }

    fn build(&mut self) {
        let dom = self.dom;
        let html = dom.find(DOCUMENT, &local_name!("html"));
        let base: Vec<Style> = vec![Style::default(); self.bands.len()];
        let html_styles = match html {
            Some(h) => self.compute(h, &base),
            None => base,
        };
        self.legacy_align.push(self.computed_legacy.get());
        let body = dom.body();
        if let Some(b) = body {
            self.link_color = dom.attr(b, "link").map(legacy_color);
        }
        let mut root_styles = match body {
            Some(b) => self.compute(b, &html_styles),
            None => html_styles.clone(),
        };
        if body.is_some() {
            *self.legacy_align.last_mut().expect("pushed above") = self.computed_legacy.get();
        }
        // The body's background is the page's; the root element's stands in for it.
        for (r, h) in root_styles.iter_mut().zip(&html_styles) {
            r.display = Display::Block;
            if r.background.is_transparent() {
                r.background = h.background;
            }
        }
        let set = self.intern(&root_styles);
        self.push(Node {
            kind: Kind::Element,
            role: Role::Document,
            style: set,
            children: Vec::new(),
            link: None,
            anchor: None,
            label: None,
            title: None,
            a11y_hidden: false,
            untrusted: false,
        });
        let mut children = Vec::new();
        if let Some(b) = body {
            self.children_into(b, &root_styles, 0, &mut children);
        }
        self.tidy_whitespace(&root_styles, &mut children);
        self.nodes[0].children = children;
        self.nodes[0].anchor = body.and_then(|b| dom.attr(b, "id")).map(short);
    }

    fn finish(mut self) -> Doc {
        self.resolve_labels();
        self.mark_layout_tables();
        self.compact();
        if self.budget.get() == 0 {
            self.truncated = true;
        }
        let dom = self.dom;
        let title = dom.find(DOCUMENT, &local_name!("title")).map(|t| {
            let mut s = String::new();
            dom.text(t, &mut s);
            collapse(&s).trim().chars().take(300).collect::<String>()
        });
        let lang = dom.find(DOCUMENT, &local_name!("html")).and_then(|h| dom.attr(h, "lang")).map(short);
        Doc {
            version: VERSION,
            profile: self.profile,
            title: title.filter(|t| !t.is_empty()),
            lang,
            bands: self.bands,
            styles: self.styles,
            sets: self.sets,
            nodes: self.nodes,
            links: self.links,
            commands: self.commands,
            truncated: self.truncated,
        }
    }

    fn push(&mut self, mut node: Node) -> NodeId {
        node.untrusted = self.untrusted;
        self.nodes.push(node);
        self.explicit_role.push(false);
        (self.nodes.len() - 1) as NodeId
    }

    fn full(&mut self) -> bool {
        if self.nodes.len() >= self.limits.nodes {
            self.truncated = true;
        }
        self.nodes.len() >= self.limits.nodes
    }

    /// Adds `dom_i`'s children to `out`, as children of an element with
    /// `styles` at `depth`.
    fn children_into(&mut self, dom_i: usize, styles: &[Style], depth: usize, out: &mut Vec<NodeId>) {
        let dom = self.dom;
        for &c in &dom.nodes[dom_i].children {
            if self.full() {
                return;
            }
            match &dom.nodes[c].data {
                Data::Text(t) => {
                    if let Some(id) = self.text(t, styles) {
                        out.push(id);
                    }
                }
                Data::Element { .. } => self.element(c, styles, depth, out),
                _ => {}
            }
        }
    }

    fn text(&mut self, raw: &str, styles: &[Style]) -> Option<NodeId> {
        let mut t: String = match styles[0].white_space {
            WhiteSpace::Normal | WhiteSpace::NoWrap => collapse(raw),
            WhiteSpace::PreLine => raw
                .replace("\r\n", "\n")
                .split('\n')
                .map(|l| collapse(l).trim().to_string())
                .collect::<Vec<_>>()
                .join("\n"),
            WhiteSpace::Pre | WhiteSpace::PreWrap => raw.replace("\r\n", "\n"),
        };
        t.retain(|c| !c.is_control() || c == '\n' || c == '\t');
        if t.is_empty() {
            return None;
        }
        let room = self.limits.text_bytes.saturating_sub(self.text_bytes);
        if t.len() > room {
            self.truncated = true;
            let mut cut = room;
            while !t.is_char_boundary(cut) {
                cut -= 1;
            }
            t.truncate(cut);
            if t.is_empty() {
                return None;
            }
        }
        self.text_bytes += t.len();
        let set = self.intern(styles);
        Some(self.push(Node {
            kind: Kind::Text(t),
            role: Role::Text,
            style: set,
            children: Vec::new(),
            link: None,
            anchor: None,
            label: None,
            title: None,
            a11y_hidden: false,
            untrusted: false,
        }))
    }

    fn element(&mut self, i: usize, parent: &[Style], depth: usize, out: &mut Vec<NodeId>) {
        let dom = self.dom;
        let Some(tag) = dom.tag(i).cloned() else {
            self.dropped(|| Dropped::Element(dom.foreign_name(i).unwrap_or("svg").to_string()));
            // SVG and MathML: shown only as their label, if they have one.
            if let Some(label) = dom.attr(i, "aria-label").map(short).filter(|l| !l.is_empty())
                && let Some(id) = self.placeholder(label, parent)
            {
                out.push(id);
            }
            return;
        };
        if dom.attr(i, "hidden").is_some() {
            return;
        }
        match &*tag {
            "script" | "style" | "head" | "title" | "meta" | "link" | "base" | "template" | "noembed"
            | "noframes" | "option" | "optgroup" | "datalist" | "param" | "source" | "track" | "area" => {
                return;
            }
            // Content that's left out: counted for the census.
            "select" | "textarea" | "input" | "map" | "dialog" | "frameset" | "frame" => {
                self.dropped(|| Dropped::Element(tag.to_string()));
                return;
            }
            "iframe" | "embed" => {
                self.dropped(|| Dropped::Element(tag.to_string()));
                let src = dom.attr(i, "src").map(str::to_owned);
                if let Some(id) =
                    self.media_card(MediaKind::Embed, src.as_deref(), dom.attr(i, "title"), parent)
                {
                    out.push(id);
                }
                return;
            }
            "video" | "audio" => {
                // Not played: a card that links to the file, if it names one;
                // otherwise its fallback content, as before.
                let src =
                    dom.attr(i, "src").filter(|s| !s.trim().is_empty()).map(str::to_owned).or_else(|| {
                        dom.descendants(i)
                            .find(|&c| dom.is_element(c, local_name!("source")))
                            .and_then(|c| dom.attr(c, "src"))
                            .map(str::to_owned)
                    });
                let kind = if &*tag == "video" { MediaKind::Video } else { MediaKind::Audio };
                self.dropped(|| Dropped::Element(tag.to_string()));
                if src.is_some() {
                    if let Some(id) = self.media_card(kind, src.as_deref(), dom.attr(i, "title"), parent) {
                        out.push(id);
                    }
                    return;
                }
            }
            _ => {}
        }
        let styles = self.compute(i, parent);
        let legacy = self.computed_legacy.get();
        let background = self.computed_background.take();
        if styles.iter().all(|s| s.display == Display::None) {
            return;
        }
        // Past the depth limit, only an element's text is kept, in its parent.
        // (The element would sit at depth + 1 and its text at depth + 2.)
        if depth + 2 > self.limits.depth {
            self.truncated = true;
            let mut text = String::new();
            dom.text(i, &mut text);
            if let Some(id) = self.text(&text, parent) {
                out.push(id);
            }
            return;
        }
        let Some(kind) = self.kind(i, &tag, &styles[0]) else { return };
        if matches!(kind, Kind::Cell { .. }) {
            if self.cells >= self.limits.cells {
                self.truncated = true;
                return;
            }
            self.cells += 1;
        }
        let set = self.intern(&styles);
        // Untrusted content in a first-party page: this element and all in it.
        let was_untrusted = self.untrusted;
        if self.profile == Profile::FirstParty && dom.attr(i, "data-untrusted").is_some() {
            self.untrusted = true;
        }
        let (role, explicit) = self.role(i, &tag);
        let link =
            if tag == local_name!("a") { dom.attr(i, "href").and_then(|h| self.link(h)) } else { None };
        let anchor = dom
            .attr(i, "id")
            .or_else(|| if tag == local_name!("a") { dom.attr(i, "name") } else { None })
            .map(short)
            .filter(|a| !a.is_empty());
        let role = match role {
            Role::Link if link.is_none() => Role::Generic,
            r => r,
        };
        // An invoker button (#710), in the page's own content only.
        let command = (tag == local_name!("button") && self.own_content())
            .then(|| Command::new(dom.attr(i, "command")?, dom.attr(i, "commandfor")))
            .flatten();
        let is_image = matches!(kind, Kind::Image(_));
        let alt_empty = is_image && dom.attr(i, "alt").is_some_and(|a| a.trim().is_empty());
        let a11y_hidden = dom.attr(i, "aria-hidden").is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
            || alt_empty
            || role == Role::Presentation && is_image;
        let id = self.push(Node {
            kind,
            role,
            style: set,
            children: Vec::new(),
            link,
            anchor,
            label: dom.attr(i, "aria-label").map(short).filter(|l| !l.is_empty()),
            title: dom.attr(i, "title").map(short).filter(|t| !t.is_empty()),
            a11y_hidden,
            untrusted: false,
        });
        if let Some(c) = command {
            self.commands.push((id, c));
        }
        self.explicit_role[id as usize] = explicit;
        if let Some(ids) = dom.attr(i, "aria-labelledby") {
            self.labelled_by.push((id, ids.to_string()));
        }
        let leaf =
            matches!(self.nodes[id as usize].kind, Kind::Break | Kind::Image(_) | Kind::Placeholder(_));
        if !leaf {
            let mut children = Vec::new();
            self.legacy_align.push(legacy);
            self.children_into(i, &styles, depth + 1, &mut children);
            self.legacy_align.pop();
            self.tidy_whitespace(&styles, &mut children);
            if let Some(url) = background
                && styles.iter().any(|s| s.background_image)
                && let Some(b) = self.background_picture(&url, &styles)
            {
                children.insert(0, b);
            }
            self.nodes[id as usize].children = children;
        }
        self.untrusted = was_untrusted;
        out.push(id);
    }

    /// A box's `background-image` as a picture node, its first child: never
    /// laid out itself (`display: none`), drawn behind the box's content,
    /// and fetched as other pictures are (an untrusted page's after Show
    /// pictures). None for an address no picture can come from.
    fn background_picture(&mut self, url: &str, parent: &[Style]) -> Option<NodeId> {
        if self.full() {
            return None;
        }
        let src = image_src(&self.resolve(url));
        if src == ImageSrc::None {
            return None;
        }
        let styles: Vec<Style> = parent
            .iter()
            .map(|p| {
                let mut s = p.inherit();
                s.display = Display::None;
                s
            })
            .collect();
        let set = self.intern(&styles);
        Some(self.push(Node {
            kind: Kind::Image(Image { src, alt: String::new(), width: None, height: None, background: true }),
            role: Role::Generic,
            style: set,
            children: Vec::new(),
            link: None,
            anchor: None,
            label: None,
            title: None,
            a11y_hidden: true,
            untrusted: false,
        }))
    }

    /// Counts something left out, when taking the census.
    fn dropped(&self, d: impl FnOnce() -> Dropped) {
        if let Some(c) = &self.counting {
            c.borrow_mut().add(d());
        }
    }

    fn placeholder(&mut self, label: String, parent: &[Style]) -> Option<NodeId> {
        if self.full() {
            return None;
        }
        let styles: Vec<Style> = parent
            .iter()
            .map(|p| {
                let mut s = p.inherit();
                s.display = Display::InlineBlock;
                s
            })
            .collect();
        let set = self.intern(&styles);
        self.text_bytes += label.len();
        Some(self.push(Node {
            kind: Kind::Placeholder(label),
            role: Role::Image,
            style: set,
            children: Vec::new(),
            link: None,
            anchor: None,
            label: None,
            title: None,
            a11y_hidden: false,
            untrusted: false,
        }))
    }

    /// A box standing for content that isn't shown here (a video, an
    /// embedded player), saying what it is and where from, and linking to it
    /// when its address is a web one: clicking it opens it elsewhere.
    fn media_card(
        &mut self,
        kind: MediaKind,
        src: Option<&str>,
        title: Option<&str>,
        parent: &[Style],
    ) -> Option<NodeId> {
        let url = src.map(|s| self.resolve(s.trim()).into_owned()).and_then(|u| {
            let lower = u.get(..8).unwrap_or(&u).to_ascii_lowercase();
            (lower.starts_with("https://") || lower.starts_with("http://")).then_some(u)
        });
        let url = url.map(|u| watch_url(&u).unwrap_or(u));
        let host = url.as_deref().and_then(host_of);
        let title = title.map(short).filter(|t| !t.is_empty());
        let what = match (kind, host.as_deref()) {
            (MediaKind::Embed, Some(h)) if is_video_host(h) => "Video",
            (MediaKind::Embed, _) => "Embedded content",
            (MediaKind::Video, _) => "Video",
            (MediaKind::Audio, _) => "Audio",
        };
        let label = match (title, &host) {
            (Some(t), Some(h)) => format!("{what}: {t} ({h})"),
            (Some(t), None) => format!("{what}: {t}"),
            (None, Some(h)) => format!("{what} from {h}"),
            (None, None) => what.to_string(),
        };
        let id = self.placeholder(label, parent)?;
        let link = url.and_then(|u| self.link(&u));
        if let Some(Node { link: l, role, .. }) = self.nodes.get_mut(id as usize) {
            *l = link;
            if link.is_some() {
                *role = Role::Link;
            }
        }
        Some(id)
    }

    /// Drops whitespace-only text where it can't show: in table parts, and
    /// beside block-level siblings.
    fn tidy_whitespace(&mut self, styles: &[Style], children: &mut Vec<NodeId>) {
        let blank =
            |n: &Node| matches!(&n.kind, Kind::Text(t) if t.trim_matches([' ', '\n', '\t']).is_empty());
        let block = |b: &Self, id: NodeId| {
            let n = &b.nodes[id as usize];
            !matches!(n.kind, Kind::Text(_)) && b.style_of(id).is_block_level()
        };
        let pre = matches!(styles[0].white_space, WhiteSpace::Pre | WhiteSpace::PreWrap);
        let tableish = matches!(
            styles[0].display,
            Display::Table | Display::TableRowGroup | Display::TableRow | Display::TableColumn
        );
        let keep: Vec<bool> = (0..children.len())
            .map(|k| {
                let n = &self.nodes[children[k] as usize];
                if !blank(n) {
                    return true;
                }
                if tableish {
                    return false;
                }
                if pre {
                    return true;
                }
                // The nearest siblings that aren't blank themselves.
                let solid = |&&c: &&NodeId| !blank(&self.nodes[c as usize]);
                let before = children[..k].iter().rev().find(solid).is_none_or(|&c| block(self, c));
                let after = children[k + 1..].iter().find(solid).is_none_or(|&c| block(self, c));
                // Only the first of a run of blanks can show.
                let first = k == 0 || !blank(&self.nodes[children[k - 1] as usize]);
                first && !(before || after)
            })
            .collect();
        let mut k = 0;
        children.retain(|_| {
            k += 1;
            keep[k - 1]
        });
    }

    fn style_of(&self, id: NodeId) -> &Style {
        let set = &self.sets[self.nodes[id as usize].style as usize];
        &self.styles[set[0] as usize]
    }

    /// The node's kind, or `None` to leave the element out.
    fn kind(&self, i: usize, tag: &LocalName, style: &Style) -> Option<Kind> {
        let dom = self.dom;
        let span = |name: &str| -> u16 {
            dom.attr(i, name)
                .and_then(|v| v.trim().parse::<u32>().ok())
                .map(|n| n.clamp(1, self.limits.span as u32) as u16)
                .unwrap_or(1)
        };
        Some(match &**tag {
            "br" => Kind::Break,
            "td" | "th" => Kind::Cell { colspan: span("colspan"), rowspan: span("rowspan") },
            "col" | "colgroup" => Kind::Column { span: span("span") },
            "details" => Kind::Details { open: dom.attr(i, "open").is_some() },
            "img" => {
                let width = dom.attr(i, "width").and_then(attr_px);
                let height = dom.attr(i, "height").and_then(attr_px);
                let tiny = |l: Length| matches!(l, Length::Px(p) if p <= 1.0);
                // A 1-pixel image is there to report that the message was opened.
                if (width.is_some_and(|w| w <= 1) && height.is_some_and(|h| h <= 1))
                    || (tiny(style.width) && tiny(style.height))
                {
                    return None;
                }
                Kind::Image(Image {
                    src: dom
                        .attr(i, "src")
                        .map(|s| {
                            let s = self.resolve(s);
                            match image_src(&s) {
                                // The page's own pictures stored as blobs (the
                                // Editor's `blob:<sha-256>`): found in `images`
                                // as relative ones are.
                                ImageSrc::None if self.profile == Profile::FirstParty && !self.untrusted => {
                                    own_url(&s, "blob:").map_or(ImageSrc::None, ImageSrc::Relative)
                                }
                                src => src,
                            }
                        })
                        .unwrap_or(ImageSrc::None),
                    alt: dom.attr(i, "alt").map(short).unwrap_or_default(),
                    width,
                    height,
                    background: false,
                })
            }
            _ => Kind::Element,
        })
    }

    /// Whether what's being added is a first-party page's own content, not
    /// untrusted content in one (`data-untrusted`) or an untrusted page.
    fn own_content(&self) -> bool {
        self.profile == Profile::FirstParty && !self.untrusted
    }

    fn role(&self, i: usize, tag: &LocalName) -> (Role, bool) {
        if let Some(r) = self.dom.attr(i, "role").and_then(|r| aria_role(r, self.dom.attr(i, "aria-level"))) {
            return (r, true);
        }
        let r = match &**tag {
            "p" => Role::Paragraph,
            "h1" => Role::Heading(1),
            "h2" => Role::Heading(2),
            "h3" => Role::Heading(3),
            "h4" => Role::Heading(4),
            "h5" => Role::Heading(5),
            "h6" => Role::Heading(6),
            "a" => Role::Link,
            "ul" | "ol" | "menu" | "dir" | "dl" => Role::List,
            "li" => Role::ListItem,
            "dt" => Role::Term,
            "dd" => Role::Definition,
            "table" => Role::Table,
            "tr" => Role::Row,
            "td" => Role::Cell,
            "th" => match self.dom.attr(i, "scope").map(str::trim) {
                Some(s) if s.eq_ignore_ascii_case("row") => Role::RowHeader,
                _ => Role::ColumnHeader,
            },
            "caption" => Role::Caption,
            "img" => Role::Image,
            "blockquote" => Role::Blockquote,
            "pre" | "code" | "kbd" | "samp" => Role::Code,
            "hr" => Role::Separator,
            "nav" => Role::Navigation,
            "main" => Role::Main,
            "article" => Role::Article,
            "header" => Role::Banner,
            "footer" => Role::ContentInfo,
            "aside" => Role::Complementary,
            "section" if self.dom.attr(i, "aria-label").is_some() => Role::Region,
            "figure" => Role::Figure,
            "details" => Role::Group,
            "summary" => Role::Button,
            "button" if self.own_content() => Role::Button,
            "em" => Role::Emphasis,
            "strong" => Role::Strong,
            "del" | "s" | "strike" => Role::Deletion,
            "ins" => Role::Insertion,
            "sub" => Role::Subscript,
            "sup" => Role::Superscript,
            "mark" => Role::Mark,
            _ => Role::Generic,
        };
        (r, false)
    }

    /// `url` resolved against the page's base, if it has one and `url` is
    /// relative; otherwise as it is.
    fn resolve<'u>(&self, url: &'u str) -> std::borrow::Cow<'u, str> {
        match &self.base {
            Some(b) => b.join(url).map_or(std::borrow::Cow::Borrowed(url), std::borrow::Cow::Owned),
            None => std::borrow::Cow::Borrowed(url),
        }
    }

    /// A link's index, or `None` for a scheme that isn't allowed.
    fn link(&mut self, href: &str) -> Option<u32> {
        let resolved = self.resolve(href);
        // A first-party page's own content may also link to a document (the
        // Editor's `doc:<id>`) or open an app or a Settings section
        // (`app:terminal`, `settings:bluetooth`), which the app showing it
        // decides what to do with.
        let first_party = self.profile == Profile::FirstParty && !self.untrusted;
        let href =
            clean_url(&resolved).or_else(|| first_party.then(|| first_party_link(&resolved)).flatten())?;
        if let Some(&i) = self.link_keys.get(&href) {
            return Some(i);
        }
        if self.links.len() >= self.limits.links {
            self.truncated = true;
            return None;
        }
        let i = self.links.len() as u32;
        self.link_keys.insert(href.clone(), i);
        self.links.push(href);
        Some(i)
    }

    fn intern(&mut self, styles: &[Style]) -> u16 {
        let ids: Vec<u16> = styles
            .iter()
            .map(|s| {
                use std::fmt::Write;
                self.key.clear();
                write!(self.key, "{s:?}").expect("writing to a String");
                if let Some(&i) = self.style_keys.get(self.key.as_str()) {
                    return i;
                }
                let key = self.key.clone();
                if self.styles.len() >= self.limits.styles {
                    // Out of room: the closest thing kept is the first style.
                    self.truncated = true;
                    return 0;
                }
                let i = self.styles.len() as u16;
                self.styles.push(s.clone());
                self.style_keys.insert(key, i);
                i
            })
            .collect();
        if let Some(&i) = self.set_keys.get(&ids) {
            return i;
        }
        let i = self.sets.len() as u16;
        self.sets.push(ids.clone());
        self.set_keys.insert(ids, i);
        i
    }

    /// The element's computed style in each band.
    fn compute(&self, i: usize, parent: &[Style]) -> Vec<Style> {
        let dom = self.dom;
        let tag = dom.tag(i).map(|t| t.to_string()).unwrap_or_default();
        let plain = |origin, name: &str, value: String| Declared {
            origin,
            important: false,
            specificity: 0,
            order: 0,
            name: name.to_string(),
            value,
            media: None,
        };
        let mut decls: Vec<Declared> = Vec::new();
        // Buttons are drawn as buttons only in a first-party page's own
        // content, where they can do something (#710).
        let defaults = if tag == "button" && !self.own_content() { &[] } else { browser_defaults(&tag) };
        for (n, v) in defaults {
            decls.push(plain(Origin::Browser, n, v.to_string()));
        }
        for (n, v) in self.attribute_decls(i, &tag) {
            decls.push(plain(Origin::Attribute, n, v));
        }
        let parent_of = |n: usize| dom.nodes[n].parent;
        for (ri, rule, spec) in self.matching(i, &parent_of) {
            for d in &rule.decls {
                decls.push(Declared {
                    origin: Origin::Sheet,
                    important: d.important,
                    specificity: spec,
                    order: ri,
                    name: d.name.clone(),
                    value: d.value.clone(),
                    media: rule.media.as_ref(),
                });
            }
        }
        if let Some(inline) = dom.attr(i, "style") {
            for d in css::parse_decls(inline) {
                decls.push(Declared { important: d.important, ..plain(Origin::Inline, &d.name, d.value) });
            }
        }
        // The cascade: importance, then origin (an important inline declaration
        // beats an important rule), then specificity, then order. The sort is
        // stable, so declarations in one place keep the order they were written in.
        decls.sort_by_key(|d| (d.important, d.origin, d.specificity, d.order));
        if dom.quirks {
            for d in decls.iter_mut().filter(|d| d.name == "font-size") {
                if let Some(px) = unitless_length(&d.value) {
                    d.value = px;
                }
            }
        }
        if let Some(c) = &self.counting {
            let mut c = c.borrow_mut();
            for d in decls.iter().filter(|d| d.origin != Origin::Browser) {
                c.declaration(&d.name, &d.value);
            }
        }
        // A first-party page's own elements get first-party CSS (flexbox);
        // untrusted content in it, and untrusted documents, don't.
        let first_party =
            self.profile == Profile::FirstParty && !self.untrusted && dom.attr(i, "data-untrusted").is_none();
        let apply = |s: &mut Style, d: &Declared, size: f32| {
            if first_party {
                s.apply_first_party(&d.name, &d.value, size)
            } else {
                s.apply(&d.name, &d.value, size)
            }
        };
        let parent_legacy = self.legacy_align.last().copied().unwrap_or(0);
        let mut legacy_bands = 0u64;
        let mut background: Option<&str> = None;
        let styles = self
            .bands
            .iter()
            .zip(parent)
            .enumerate()
            .map(|(band, (&width, p))| {
                let mut s = p.inherit();
                let bit = 1u64.checked_shl(band as u32).unwrap_or(0);
                let mut legacy = parent_legacy & bit != 0;
                let applies = |d: &&Declared| d.media.is_none_or(|m| m.applies(width));
                let sizes = |d: &&Declared| matches!(d.name.as_str(), "font-size" | "font" | "direction");
                // Font sizes first: other lengths in `em` depend on them. And
                // the direction: logical sides (`padding-inline-start`) do.
                for d in decls.iter().filter(applies).filter(sizes) {
                    apply(&mut s, d, p.font_size);
                }
                let mut picture = None;
                for d in decls.iter().filter(applies).filter(|d| !sizes(d)) {
                    apply(&mut s, d, p.font_size);
                    if let Some(u) = style::background_url(&d.name, &d.value) {
                        picture = u;
                    }
                    if d.name == "text-align"
                        && let Some(l) = legacy_text_align(&d.value)
                    {
                        legacy = l;
                    }
                }
                if tag == "table" && legacy {
                    // Blink: tables never take `-webkit-center` and its kin
                    // from outside, so `<td align="center">` centres the
                    // table, not the text in its cells.
                    s.text_align = TextAlign::Start;
                    legacy = false;
                }
                if legacy {
                    legacy_bands |= bit;
                }
                background = background.or(picture);
                s.finish();
                s
            })
            .collect();
        self.computed_legacy.set(legacy_bands);
        *self.computed_background.borrow_mut() = background.map(str::to_string);
        styles
    }

    /// The rules with a selector matching `i`: (rule index, rule, the highest
    /// specificity among its matching selectors).
    fn matching(&self, i: usize, parent: &dyn Fn(usize) -> Option<usize>) -> Vec<(usize, &Rule, u32)> {
        let dom = self.dom;
        let mut keys = vec!["*".to_string()];
        if let Some(t) = dom.tag(i) {
            keys.push(t.to_string());
        }
        if let Some(id) = dom.attr(i, "id") {
            keys.push(format!("#{id}"));
        }
        if let Some(classes) = dom.attr(i, "class") {
            keys.extend(classes.split_ascii_whitespace().take(32).map(|c| format!(".{c}")));
        }
        // The ids, classes and tags of every ancestor, as bits.
        let mut above = 0u64;
        let mut up = parent(i);
        while let Some(p) = up {
            if let Some(t) = dom.tag(p) {
                above |= css::key_bit(b't', t);
            }
            if let Some(id) = dom.attr(p, "id") {
                above |= css::key_bit(b'#', id);
            }
            for c in dom.attr(p, "class").unwrap_or("").split_ascii_whitespace().take(32) {
                above |= css::key_bit(b'.', c);
            }
            up = parent(p);
        }
        let mut best: HashMap<usize, u32> = HashMap::new();
        for k in keys {
            for &(ri, si, need) in self.index.get(&k).map(Vec::as_slice).unwrap_or(&[]) {
                if need & !above != 0 {
                    continue;
                }
                let left = self.budget.get();
                if left == 0 {
                    break;
                }
                self.budget.set(left - 1);
                let sel = &self.rules[ri].selectors[si];
                if sel.matches(dom, i, parent) {
                    let s = best.entry(ri).or_default();
                    *s = (*s).max(sel.specificity());
                }
            }
        }
        let mut out: Vec<(usize, &Rule, u32)> =
            best.into_iter().map(|(ri, s)| (ri, &self.rules[ri], s)).collect();
        out.sort_by_key(|&(ri, _, _)| ri);
        out
    }

    /// Legacy attributes as the declarations they stand for.
    fn attribute_decls(&self, i: usize, tag: &str) -> Vec<(&'static str, String)> {
        let dom = self.dom;
        let mut out = Vec::new();
        let attr = |n: &str| dom.attr(i, n).map(str::trim).filter(|v| !v.is_empty());
        let first_party =
            self.profile == Profile::FirstParty && !self.untrusted && dom.attr(i, "data-untrusted").is_none();
        if tag == "a"
            && let Some(h) = attr("href")
            && (clean_url(h).is_some() || first_party && first_party_link(h).is_some())
        {
            out.push(("color", self.link_color.clone().unwrap_or_else(|| "#0000ee".into())));
            out.push(("text-decoration", "underline".into()));
        }
        if let Some(c) = attr("bgcolor") {
            out.push(("background-color", legacy_color(c)));
        }
        // HTML's `background` on a table or a cell: its picture.
        if matches!(tag, "table" | "td" | "th")
            && let Some(u) = attr("background").map(str::trim).filter(|u| !u.is_empty())
        {
            out.push(("background-image", format!("url({u})")));
        }
        if tag == "body"
            && let Some(c) = attr("text")
        {
            out.push(("color", legacy_color(c)));
        }
        if matches!(tag, "table" | "td" | "th" | "col" | "colgroup" | "img" | "hr" | "pre" | "iframe")
            && let Some(w) = attr("width").and_then(style::attr_length)
        {
            out.push(("width", length_text(w)));
        }
        if matches!(tag, "table" | "td" | "th" | "tr" | "img")
            && let Some(h) = attr("height").and_then(style::attr_length)
        {
            out.push(("height", length_text(h)));
        }
        if let Some(v) = attr("align") {
            // Room for a `-webkit-` prefix (below), without growing it.
            let mut a = String::with_capacity(v.len() + "-webkit-".len());
            a.push_str(v);
            a.make_ascii_lowercase();
            match tag {
                "table" if a == "center" => {
                    out.push(("margin-left", "auto".into()));
                    out.push(("margin-right", "auto".into()));
                }
                // `align=left` and `align=right` float a picture or a table
                // (HTML's rendering section, 15.4.3 and 15.3.8).
                "img" | "table" if a == "left" || a == "right" => {
                    out.push(("float", a));
                }
                "img" => {
                    if let Some(v) = style::vertical_align(&a) {
                        out.push(("vertical-align", format!("{v:?}").to_ascii_lowercase()));
                    }
                }
                "table" => {}
                _ => {
                    // As Blink reads it: `-webkit-center` and its kin, which
                    // a table inside resets to `start`.
                    let legacy = match style::text_align_attr(&a) {
                        Some(TextAlign::Center) => Some("-webkit-center"),
                        Some(TextAlign::Left) => Some("-webkit-left"),
                        Some(TextAlign::Right) => Some("-webkit-right"),
                        _ => None,
                    };
                    if let Some(l) = legacy {
                        // In the attribute's own buffer: no allocation.
                        a.clear();
                        a.push_str(l);
                        out.push(("text-align", a));
                    } else if style::text_align_attr(&a).is_some() {
                        out.push(("text-align", a));
                    }
                }
            }
        }
        if matches!(tag, "td" | "th") {
            // `valign` on the cell, else its row, else its row group.
            let mut at = Some(i);
            for _ in 0..3 {
                let Some(n) = at else { break };
                if let Some(v) = dom.attr(n, "valign") {
                    out.push(("vertical-align", v.trim().to_ascii_lowercase()));
                    break;
                }
                at = dom.nodes[n].parent;
            }
            if attr("nowrap").is_some() || dom.attr(i, "nowrap").is_some() {
                out.push(("white-space", "nowrap".into()));
            }
            if let Some(table) = self.table_of(i) {
                if let Some(p) = dom.attr(table, "cellpadding").and_then(attr_px) {
                    out.push(("padding", format!("{p}px")));
                }
                if dom.attr(table, "border").and_then(attr_px).is_some_and(|b| b > 0) {
                    out.push(("border", "1px solid #808080".into()));
                }
            }
        }
        if tag == "table" {
            if let Some(b) = attr("border").and_then(attr_px) {
                out.push(("border", format!("{b}px solid #808080")));
            }
            if let Some(s) = attr("cellspacing").and_then(attr_px) {
                out.push(("border-spacing", format!("{s}px")));
            }
        }
        if tag == "img"
            && let Some(b) = attr("border").and_then(attr_px)
        {
            out.push(("border", format!("{b}px solid")));
        }
        if tag == "font" {
            if let Some(c) = attr("color") {
                out.push(("color", legacy_color(c)));
            }
            if let Some(f) = attr("face") {
                out.push(("font-family", f.to_string()));
            }
            if let Some(s) = attr("size").and_then(font_size_attr) {
                out.push(("font-size", format!("{s}px")));
            }
        }
        if tag == "hr"
            && let Some(c) = attr("color")
        {
            out.push(("border-color", legacy_color(c)));
        }
        if matches!(tag, "ol" | "ul" | "li")
            && let Some(t) = attr("type")
        {
            let style = match t {
                "1" => "decimal",
                "a" => "lower-alpha",
                "A" => "upper-alpha",
                "i" => "lower-roman",
                "I" => "upper-roman",
                t => match t.to_ascii_lowercase().as_str() {
                    "disc" => "disc",
                    "circle" => "circle",
                    "square" => "square",
                    _ => "",
                },
            };
            if !style.is_empty() {
                out.push(("list-style-type", style.into()));
            }
        }
        if let Some(d) = attr("dir") {
            out.push(("direction", d.to_ascii_lowercase()));
        }
        out
    }

    /// The table a cell belongs to: up through its row and row group.
    fn table_of(&self, cell: usize) -> Option<usize> {
        let mut at = self.dom.nodes[cell].parent;
        for _ in 0..3 {
            let n = at?;
            if self.dom.is_element(n, local_name!("table")) {
                return Some(n);
            }
            at = self.dom.nodes[n].parent;
        }
        None
    }

    /// Leaves out nodes no longer in the tree (whitespace dropped after it was
    /// made), numbering the rest in document order so children follow parents.
    fn compact(&mut self) {
        let mut order = Vec::with_capacity(self.nodes.len());
        let mut stack = vec![0 as NodeId];
        while let Some(n) = stack.pop() {
            order.push(n);
            stack.extend(self.nodes[n as usize].children.iter().rev());
        }
        if order.len() == self.nodes.len() {
            return;
        }
        let mut new_id = vec![NodeId::MAX; self.nodes.len()];
        for (new, &old) in order.iter().enumerate() {
            new_id[old as usize] = new as NodeId;
        }
        let mut old_nodes: Vec<Option<Node>> =
            std::mem::take(&mut self.nodes).into_iter().map(Some).collect();
        self.nodes = order
            .iter()
            .map(|&old| {
                let mut n = old_nodes[old as usize].take().expect("each node once");
                for c in &mut n.children {
                    *c = new_id[*c as usize];
                }
                n
            })
            .collect();
        // Commands go with their buttons, and with them if they're gone.
        self.commands.retain_mut(|(id, _)| {
            *id = new_id[*id as usize];
            *id != NodeId::MAX
        });
        self.commands.sort_by_key(|c| c.0);
    }

    /// `aria-labelledby`: the named elements' text becomes the label.
    fn resolve_labels(&mut self) {
        let mut by_anchor: HashMap<&str, NodeId> = HashMap::new();
        for (i, n) in self.nodes.iter().enumerate() {
            if let Some(a) = &n.anchor {
                by_anchor.entry(a.as_str()).or_insert(i as NodeId);
            }
        }
        let mut labels = Vec::new();
        for (id, ids) in &self.labelled_by {
            let mut label = String::new();
            for want in ids.split_ascii_whitespace().take(8) {
                if let Some(&n) = by_anchor.get(want) {
                    let mut t = String::new();
                    text_of(&self.nodes, n, &mut t);
                    if !label.is_empty() && !t.is_empty() {
                        label.push(' ');
                    }
                    label.push_str(t.trim());
                }
            }
            if !label.is_empty() {
                labels.push((*id, label.chars().take(1000).collect::<String>()));
            }
        }
        for (id, label) in labels {
            self.nodes[id as usize].label = Some(label);
        }
    }

    /// Tables with no header cells and no caption only place things, as
    /// nearly every email's are: they and their rows and cells are read as
    /// their contents.
    fn mark_layout_tables(&mut self) {
        for t in 0..self.nodes.len() {
            // `role="presentation"` on a table makes it a layout table too.
            let presented = self.nodes[t].role == Role::Presentation
                && self.explicit_role[t]
                && self.style_of(t as NodeId).display == Display::Table;
            if !presented && (self.nodes[t].role != Role::Table || self.explicit_role[t]) {
                continue;
            }
            let mut parts = Vec::new();
            let mut data = false;
            let mut stack: Vec<NodeId> = self.nodes[t].children.clone();
            while let Some(n) = stack.pop() {
                let node = &self.nodes[n as usize];
                match node.role {
                    // A nested table answers for itself.
                    Role::Table | Role::LayoutTable => continue,
                    Role::ColumnHeader | Role::RowHeader | Role::Caption => data = true,
                    Role::Row | Role::Cell => parts.push(n),
                    _ => {}
                }
                if matches!(node.kind, Kind::Element | Kind::Cell { .. }) {
                    stack.extend(node.children.iter().copied());
                }
            }
            if !data || presented {
                if !presented {
                    self.nodes[t].role = Role::LayoutTable;
                }
                for p in parts {
                    if !self.explicit_role[p as usize] {
                        self.nodes[p as usize].role = Role::Presentation;
                    }
                }
            }
        }
    }
}

fn text_of(nodes: &[Node], id: NodeId, out: &mut String) {
    let n = &nodes[id as usize];
    match &n.kind {
        Kind::Text(t) => out.push_str(t),
        Kind::Image(img) => out.push_str(&img.alt),
        _ => {
            for &c in &n.children {
                text_of(nodes, c, out);
            }
        }
    }
}

/// The index key of a selector: its last compound's id, first class, or tag.
fn key(s: &Selector) -> String {
    let Some((_, last)) = s.parts.last() else { return "*".into() };
    if let Some(id) = &last.id {
        format!("#{id}")
    } else if let Some(c) = last.classes.first() {
        format!(".{c}")
    } else if let Some(t) = &last.tag {
        t.clone()
    } else {
        "*".into()
    }
}

/// The browser's own style sheet, as declarations for each element.
fn browser_defaults(tag: &str) -> &'static [(&'static str, &'static str)] {
    const BLOCK: &[(&str, &str)] = &[("display", "block")];
    match tag {
        "html" | "div" | "section" | "article" | "header" | "footer" | "main" | "nav" | "aside"
        | "address" | "figcaption" | "form" | "details" | "summary" | "legend" | "fieldset" | "hgroup"
        | "search" | "optgroup" => BLOCK,
        "body" => &[("display", "block"), ("margin", "8px")],
        "center" => &[("display", "block"), ("text-align", "-webkit-center")],
        "p" => &[("display", "block"), ("margin", "1em 0")],
        "h1" => {
            &[("display", "block"), ("font-size", "2em"), ("font-weight", "bold"), ("margin", "0.67em 0")]
        }
        "h2" => {
            &[("display", "block"), ("font-size", "1.5em"), ("font-weight", "bold"), ("margin", "0.83em 0")]
        }
        "h3" => {
            &[("display", "block"), ("font-size", "1.17em"), ("font-weight", "bold"), ("margin", "1em 0")]
        }
        "h4" => &[("display", "block"), ("font-weight", "bold"), ("margin", "1.33em 0")],
        "h5" => {
            &[("display", "block"), ("font-size", "0.83em"), ("font-weight", "bold"), ("margin", "1.67em 0")]
        }
        "h6" => {
            &[("display", "block"), ("font-size", "0.67em"), ("font-weight", "bold"), ("margin", "2.33em 0")]
        }
        "ul" | "menu" | "dir" => &[
            ("display", "block"),
            ("margin", "1em 0"),
            ("padding-inline-start", "40px"),
            ("list-style-type", "disc"),
        ],
        "ol" => &[
            ("display", "block"),
            ("margin", "1em 0"),
            ("padding-inline-start", "40px"),
            ("list-style-type", "decimal"),
        ],
        "li" => &[("display", "list-item")],
        // As Chrome draws one, near enough.
        "button" => &[
            ("display", "inline-block"),
            ("padding", "1px 6px"),
            ("border", "1px solid #767676"),
            ("border-radius", "3px"),
            ("background-color", "#efefef"),
            ("font-size", "13.333px"),
            ("text-align", "center"),
        ],
        "dl" => &[("display", "block"), ("margin", "1em 0")],
        "dt" => BLOCK,
        "dd" => &[("display", "block"), ("margin-inline-start", "40px")],
        "blockquote" | "figure" => &[("display", "block"), ("margin", "1em 40px")],
        "pre" => {
            &[("display", "block"), ("font-family", "monospace"), ("white-space", "pre"), ("margin", "1em 0")]
        }
        "code" | "kbd" | "samp" | "tt" => &[("font-family", "monospace")],
        "hr" => &[("display", "block"), ("margin", "0.5em auto"), ("border", "1px solid #a0a0a0")],
        "b" | "strong" => &[("font-weight", "bold")],
        "th" => &[
            ("display", "table-cell"),
            ("font-weight", "bold"),
            ("text-align", "center"),
            ("padding", "1px"),
            ("vertical-align", "middle"),
        ],
        "i" | "em" | "cite" | "var" | "dfn" => &[("font-style", "italic")],
        "u" | "ins" => &[("text-decoration", "underline")],
        "s" | "strike" | "del" => &[("text-decoration", "line-through")],
        "small" => &[("font-size", "smaller")],
        "big" => &[("font-size", "larger")],
        "sub" => &[("vertical-align", "sub"), ("font-size", "smaller")],
        "sup" => &[("vertical-align", "super"), ("font-size", "smaller")],
        "mark" => &[("background-color", "yellow"), ("color", "black")],
        "table" => &[("display", "table"), ("border-spacing", "2px")],
        "thead" | "tbody" | "tfoot" => &[("display", "table-row-group"), ("vertical-align", "middle")],
        "tr" => &[("display", "table-row")],
        "td" => &[("display", "table-cell"), ("padding", "1px"), ("vertical-align", "middle")],
        "caption" => &[("display", "table-caption"), ("text-align", "center")],
        "col" | "colgroup" => &[("display", "table-column")],
        _ => &[],
    }
}

/// An attribute's pixels: `600` or `600px`.
fn attr_px(v: &str) -> Option<u32> {
    match style::attr_length(v)? {
        Length::Px(p) => Some(p.round() as u32),
        _ => None,
    }
}

fn length_text(l: Length) -> String {
    match l {
        Length::Px(p) => format!("{p}px"),
        Length::Percent(p) => format!("{p}%"),
        Length::Auto => "auto".into(),
    }
}

/// `<font size>`: 1 to 7, or relative to 3 with a sign.
fn font_size_attr(v: &str) -> Option<u32> {
    let v = v.trim();
    let n: i32 = v.trim_start_matches('+').parse().ok()?;
    let n = if v.starts_with('+') || v.starts_with('-') { 3 + n } else { n };
    Some([10, 13, 16, 18, 24, 32, 48][(n.clamp(1, 7) - 1) as usize])
}

/// Colours in attributes, where `ffcc00` without its `#` still works.
fn legacy_color(v: &str) -> String {
    let v = v.trim();
    if matches!(v.len(), 3 | 6) && v.chars().all(|c| c.is_ascii_hexdigit()) {
        format!("#{v}")
    } else {
        v.to_string()
    }
}

/// A link target if its scheme is one we follow: web, mail, phone, the
/// message's own parts, and fragments or relative paths (help pages).
pub fn clean_url(href: &str) -> Option<String> {
    // Browsers ignore tabs and newlines anywhere in a URL, and spaces around it.
    let url: String = href.trim().chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
    if url.is_empty() || url.len() > 4096 || url.chars().any(char::is_control) {
        return None;
    }
    let scheme_end = url.find(':');
    let path_start = url.find(['/', '?', '#']);
    match scheme_end {
        Some(c) if path_start.is_none_or(|p| c < p) => {
            let scheme = url[..c].to_ascii_lowercase();
            matches!(scheme.as_str(), "http" | "https" | "mailto" | "tel" | "cid" | "sms").then_some(url)
        }
        _ => Some(url),
    }
}

/// `href` if it starts with `scheme` (any case) and goes on with nothing but
/// what an id or a hash is made of.
fn own_url(href: &str, scheme: &str) -> Option<String> {
    let href = href.trim();
    let rest = href.get(scheme.len()..).filter(|_| href[..scheme.len()].eq_ignore_ascii_case(scheme))?;
    let ok =
        !rest.is_empty() && rest.len() <= 128 && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    ok.then(|| format!("{scheme}{rest}"))
}

/// The schemes of links that open part of the system, in first-party pages
/// only: an app by its short name, a Settings section by its.
const SYSTEM_SCHEMES: [&str; 2] = ["app:", "settings:"];

/// `href` if it's a link to part of the system: one of [`SYSTEM_SCHEMES`]
/// (any case) and a name of lower-case letters, digits and hyphens.
pub fn system_link(href: &str) -> Option<String> {
    let href = href.trim();
    SYSTEM_SCHEMES.iter().find_map(|scheme| {
        let name = href.get(scheme.len()..).filter(|_| href[..scheme.len()].eq_ignore_ascii_case(scheme))?;
        let ok = !name.is_empty()
            && name.len() <= 64
            && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        ok.then(|| format!("{scheme}{name}"))
    })
}

/// A link only a first-party page's own content may have: to part of the
/// system ([`system_link`]) or to a document (`doc:<id>`).
fn first_party_link(href: &str) -> Option<String> {
    system_link(href).or_else(|| own_url(href, "doc:"))
}

/// What a media card stands for.
#[derive(Clone, Copy)]
enum MediaKind {
    Embed,
    Video,
    Audio,
}

/// A URL's host, lower case, without `www.`, for a card's label.
fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?.split(':').next()?.to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host).to_string();
    (!host.is_empty() && host.len() <= 253).then_some(host)
}

fn is_video_host(host: &str) -> bool {
    ["youtube.com", "youtube-nocookie.com", "youtu.be", "vimeo.com", "dailymotion.com", "twitch.tv"]
        .iter()
        .any(|v| host == *v || host.ends_with(&format!(".{v}")))
}

/// A player's page for an embedded player's address, where they differ
/// (YouTube's and Vimeo's), so the link opens somewhere worth reading.
fn watch_url(url: &str) -> Option<String> {
    let host = host_of(url)?;
    let path = url.split_once("://")?.1.split_once('/').map_or("", |(_, p)| p);
    let path = path.split(['?', '#']).next().unwrap_or("");
    let id_ok = |id: &str| {
        !id.is_empty()
            && id.len() <= 64
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    if host == "youtube.com" || host == "youtube-nocookie.com" || host == "m.youtube.com" {
        let id = path.strip_prefix("embed/")?;
        return id_ok(id).then(|| format!("https://www.youtube.com/watch?v={id}"));
    }
    if host == "player.vimeo.com" {
        let id = path.strip_prefix("video/")?;
        return (id_ok(id) && id.bytes().all(|b| b.is_ascii_digit()))
            .then(|| format!("https://vimeo.com/{id}"));
    }
    None
}

fn image_src(src: &str) -> ImageSrc {
    let src = src.trim();
    let lower = src.get(..11).unwrap_or(src).to_ascii_lowercase();
    if let Some(id) = src.get(4..).filter(|_| lower.starts_with("cid:")) {
        return ImageSrc::Cid(id.to_string());
    }
    if lower.starts_with("data:") {
        // Only base64 PNG, JPEG and GIF, and at most 256 KB of it.
        let Some((head, body)) = src[5..].split_once(',') else { return ImageSrc::None };
        let head = head.to_ascii_lowercase();
        let Some(mime) = head.strip_suffix(";base64") else { return ImageSrc::None };
        if !matches!(mime, "image/png" | "image/jpeg" | "image/jpg" | "image/gif") || body.len() > 256 * 1024
        {
            return ImageSrc::None;
        }
        return ImageSrc::Data { mime: mime.replace("jpg", "jpeg"), base64: body.to_string() };
    }
    match clean_url(src) {
        Some(u) if lower.starts_with("http:") || lower.starts_with("https:") => ImageSrc::Remote(u),
        Some(u) if !u.contains(':') => ImageSrc::Relative(u),
        _ => ImageSrc::None,
    }
}

fn aria_role(role: &str, level: Option<&str>) -> Option<Role> {
    // The first role named that we know, as ARIA's fallback list works.
    role.split_ascii_whitespace().find_map(|r| {
        Some(match r.to_ascii_lowercase().as_str() {
            "presentation" | "none" => Role::Presentation,
            "heading" => Role::Heading(level.and_then(|l| l.trim().parse().ok()).unwrap_or(2).clamp(1, 6)),
            "link" => Role::Link,
            "button" => Role::Button,
            "img" | "image" => Role::Image,
            "list" => Role::List,
            "listitem" => Role::ListItem,
            "table" | "grid" => Role::Table,
            "row" => Role::Row,
            "cell" | "gridcell" => Role::Cell,
            "columnheader" => Role::ColumnHeader,
            "rowheader" => Role::RowHeader,
            "navigation" => Role::Navigation,
            "main" => Role::Main,
            "banner" => Role::Banner,
            "contentinfo" => Role::ContentInfo,
            "complementary" => Role::Complementary,
            "article" => Role::Article,
            "region" => Role::Region,
            "separator" => Role::Separator,
            "figure" => Role::Figure,
            "group" => Role::Group,
            "paragraph" => Role::Paragraph,
            "generic" => Role::Generic,
            _ => return None,
        })
    })
}

/// Runs of HTML whitespace as one space.
fn collapse(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{c}') {
            space = true;
        } else {
            if space {
                out.push(' ');
                space = false;
            }
            out.push(c);
        }
    }
    if space {
        out.push(' ');
    }
    out
}

/// An attribute's text, trimmed and cut to a sensible length.
fn short(v: &str) -> String {
    v.trim().chars().take(256).collect()
}
