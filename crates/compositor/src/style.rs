//! Style sheets: how things look, CSS-like but simpler. Colours, fonts and the
//! size of controls; the rest of layout stays in props.
//!
//! ```css
//! :root   { --accent: #3b82f6; color: var(--text); font-family: "Inter Variable", sans-serif; }
//! button  { background: var(--control); border-color: var(--control-border); }
//! button.primary, .primary:pressed { background: var(--accent); color: var(--accent-text); }
//! @dark   { :root { --text: #e5e7eb; } }
//! ```
//!
//! A selector is a widget kind (`button`), a class (`.primary`, from a node's
//! `class` prop, which may hold several separated by spaces), or both, each with at
//! most one state: `:hover`, `:pressed` (or `:active`, as on the web), `:focus`,
//! `:disabled` or `:checked`. A rule with a state sets colours, gradients,
//! borders and transitions only, so a state never changes a widget's size (a border is drawn
//! inside it).
//! `:root` holds variables and the starting colour and font. There are no
//! combinators, so a rule never depends on where a node sits. Selectors separated
//! by commas share a rule. `@dark { ... }` holds rules that apply only in the dark
//! theme, and `@light { ... }` rules for the light theme only;
//! `@media (prefers-color-scheme: dark) { ... }` (or `light`) is the same thing,
//! spelled as on the web.
//!
//! Properties: `color`, `background`, `background-color`, `background-image`, `border-color`,
//! `accent-color`, `caret-color`, `selection-color`, `placeholder-color`;
//! `font-family` (a list,
//! best ending in `sans-serif`, `serif` or `monospace`), `font-size` (px),
//! `font-weight` (`normal`, `bold` or 100 to 900) and `font-style` (`normal` or
//! `italic`); `border-width`, `border-style` (`solid`, `none`, `hidden`),
//! `border-radius` (one size, or two to four for the corners as CSS orders
//! them, and `border-top-left-radius` and the like; an inset shadow, and a box
//! with a gradient border, round every corner that isn't 0 by the largest),
//! and the `border` shorthand, which as in CSS sets what it
//! leaves out to `medium`, `none` and `currentcolor`; one side's border,
//! `border-top` (and `-right`, `-bottom`, `-left`, each with a `-width` too),
//! drawn as a straight rule in the border's one colour; `outline` (width,
//! style and colour), `outline-width`, `outline-offset` (px, may be negative)
//! and `outline-color`, a ring outside the border that replaces the focus ring
//! (`outline: none` in a `:focus` rule hides it); `box-shadow` (up to four,
//! comma-separated, the first on top, each x and y offsets, blur, spread in
//! px, a colour and maybe `inset`): outer ones drawn soft under the node's
//! background, inset ones over it inside the border; `padding` (one to four
//! px values, as CSS writes them, or `padding-top` and the other sides) and
//! `height` (px), which size buttons, selects, menus and text fields (as tall
//! as a line of text and their padding, or as `height` says), title bars (`.titlebar`) and a table's
//! header (`.table-header`); and `gap` (px), the space between a button's icon
//! and its label (not inherited); and `background-grain` (0 to 1, or `none`),
//! still film-like noise over the background, which a rule with a state may set
//! too (not inherited); `text-shadow` (up to four, as CSS writes them, with our
//! own optional spread as a fourth size) and our own `text-outline` (`<width>
//! <colour>`, up to four, innermost first), a label's shadows and outlines
//! behind its glyphs, which inherit and a rule with a state may set.
//!
//! `transition` (and `transition-property`, `-duration`, `-timing-function`)
//! says how a node's colours fade when its state changes, as CSS writes it;
//! see [`crate::css_transition`]. A rule with a state may set it too.
//!
//! Parts the compositor draws itself, with no node of their own, are styled as
//! if they were a rect of a class inside their node: a table's header is
//! `.table-header` (see `Scene::part_style`). Colours are written as in
//! CSS ([`crate::css_color`]: hex, `rgb()`, `hsl()`, `oklch()`..., the named colours,
//! `transparent`), `currentcolor` (the node's own final `color`), or
//! `var(--name)` or `var(--name, fallback)`, the fallback being any colour and
//! used when the variable isn't set; variables, which hold colours (but not
//! `currentcolor`), are set in `:root` only. A variable can hold a length
//! instead (`--pad: 0.25rem`): a length anywhere is px, `rem` (16px) or a
//! `calc()` of them (`+ - * /`, brackets), and `var(--name)` of a length
//! variable is its length. As with colours, whichever sheet sets one last
//! holds everywhere, above where it's set too, and one set in `@dark` or
//! `@light` only in that theme: an app's `:root { --control-pad-x: 6px }` tightens the
//! system's buttons in its windows, and an app's rules can use the system's
//! lengths without setting them. The variables in [`ICON_VARIABLES`] hold an
//! icon's Lucide name instead, for a button's `icon: "$disclosure-icon"`.
//! `background` and `background-image`
//! take `linear-gradient()` and `radial-gradient()` as CSS writes them
//! ([`crate::css_gradient`]), their stops colours like any other; a
//! `background` colour is drawn under the gradient, and as in CSS the shorthand
//! resets what it leaves out (no image, `transparent` under it).
//!
//! Gradient borders, both ways CSS writes them, need a border width and
//! `border-style: solid` (or the `border` shorthand):
//!
//! ```css
//! .ring { border: 4px solid transparent; border-image: linear-gradient(90deg, red, blue) 1 }
//! .pill { border: 3px solid transparent; border-radius: 12px;
//!         background: linear-gradient(white, white) padding-box,
//!                     linear-gradient(90deg, red, blue) border-box }
//! ```
//!
//! `border-image` (or `border-image-source` and `border-image-slice`) slices
//! and stretches the gradient into the border, with square corners even round a
//! `border-radius`, as browsers draw it; its slice is one number or percentage.
//! The two-layer `background` lays the second gradient under the whole box and
//! the first over it inside the border, so the border keeps the radius; the
//! border's colour is drawn over the second, as in CSS. Where a node has both,
//! the `border-image` is drawn.
//!
//! Two gradients may also be stacked, the first over the second, as CSS writes
//! layers: `background: <top>, <gradient> [<colour>]`, or the same two in
//! `background-image`. A shine or a shadow over stripes, say:
//!
//! ```css
//! .bar { background: linear-gradient(to top, #0005 0px, transparent 12px),
//!                    repeating-linear-gradient(45deg, red 0 9px, white 10px 19px, red 20px) }
//! ```
//!
//! No other layers, clips or origins.
//!
//! `color`, `accent-color` and the font properties inherit down the node tree,
//! as in CSS.
//!
//! The cascade: the system sheet ([`SYSTEM`]), then the app's own sheet for nodes
//! in its windows. As on the web, the app's rules beat the system's, however
//! specific: an app that sets a button's background sets its hover and pressed
//! ones too. Within a sheet, the more specific rule wins (1 for a kind, 10 for a
//! class or a state), then the later one. A node's own colour props (`color`,
//! `text_color`, ...) beat both.
//!
//! Mistakes: as in a browser, a mistake leaves out only what it's in, and the rest
//! of the sheet applies. A bad declaration is dropped up to its `;`, a bad selector
//! drops its rule and block, an at-rule this dialect doesn't have is skipped, and a
//! rule left open at the end keeps what it has. [`Sheet::parse`] returns every
//! mistake with where it is, so tools can still show them.

use std::collections::HashMap;
use std::sync::Arc;

use protocol::NodeKind;
use serde_json::Value;

use crate::css_gradient::GradientRef;
use crate::scene::{BorderGradient, BorderMode, ColorStop, Gradient, Length, Radii, Rect, Rgba};

/// The system's style sheet: the light theme, and the dark one in `@dark`.
pub const SYSTEM: &str = include_str!("system.css");

/// Longest sheet an app may send.
pub const MAX_SHEET_BYTES: usize = 64 * 1024;
/// Most rules in one sheet.
const MAX_RULES: usize = 2000;
/// Most mistakes listed for one sheet; past it, one more says how many weren't.
const MAX_ERRORS: usize = 100;

/// A widget state a selector can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Hover,
    Pressed,
    Focus,
    Disabled,
    Checked,
    /// A list's row that's selected, while the list has the focus.
    Selected,
    /// A list's row with an odd index (the second, the fourth, ...).
    Odd,
}

impl State {
    /// The state a selector's `:name` asks for.
    fn named(name: &str) -> Option<State> {
        Some(match name {
            "hover" => State::Hover,
            "pressed" | "active" => State::Pressed,
            "focus" => State::Focus,
            "disabled" => State::Disabled,
            "checked" => State::Checked,
            "selected" => State::Selected,
            "odd" => State::Odd,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Selector {
    root: bool,
    kind: Option<NodeKind>,
    class: Option<String>,
    state: Option<State>,
}

impl Selector {
    fn specificity(&self) -> u32 {
        self.kind.map_or(0, |_| 1) + self.class.as_ref().map_or(0, |_| 10) + self.state.map_or(0, |_| 10)
    }

    fn matches(&self, node: &NodeInfo) -> bool {
        !self.root
            && self.kind.is_none_or(|k| k == node.kind)
            && self.class.as_ref().is_none_or(|c| node.classes.iter().any(|n| n == c))
            && self.state.is_none_or(|s| node.states.contains(&s))
    }
}

/// A colour as written: a value, or a variable to look up, with the colour to use
/// if it isn't set.
#[derive(Debug, Clone, PartialEq)]
pub enum ColorRef {
    Value(Rgba),
    Var(String, Option<Box<ColorRef>>),
    /// `currentcolor`: the node's own `color`, once the cascade has settled it.
    Current,
}

/// A colour once its variables are looked up: a value, or the node's `color`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Paint {
    Value(Rgba),
    Current,
}

/// How many variables deep a colour may go before it counts as unset, so a loop
/// (`--a: var(--b); --b: var(--a)`) ends.
const MAX_VAR_DEPTH: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Prop {
    Color,
    Background,
    BorderColor,
    AccentColor,
    CaretColor,
    SelectionColor,
    PlaceholderColor,
    OutlineColor,
    FontFamily,
    FontSize,
    FontWeight,
    FontStyle,
    BorderWidth,
    BorderRadius,
    BorderStyle,
}

#[derive(Debug, Clone, PartialEq)]
enum Decl {
    Color(Prop, ColorRef),
    Families(Arc<[String]>),
    Size(f32),
    Weight(u16),
    Italic(bool),
    BorderWidth(f32),
    Radius(f32),
    /// `border-radius` with two to four sizes: each corner's, from the top left
    /// clockwise.
    Corners([f32; 4]),
    /// `border-top-left-radius` and the like: corner 0 to 3, from the top left
    /// clockwise, and its size.
    Corner(usize, f32),
    /// One side of `padding` (top, right, bottom, left: 0 to 3), in px. The
    /// `padding` shorthand gives all four.
    Padding(usize, f32),
    /// `height`, in px: how tall a control is, whatever its content and padding.
    Height(f32),
    /// `outline-width` (and `outline`'s width, 0 for `none`), in px.
    OutlineWidth(f32),
    /// `outline-offset`, in px: the gap between the outline and the border.
    OutlineOffset(f32),
    /// `box-shadow`: up to [`MAX_SHADOWS`] shadows, the first on top, or
    /// `none`.
    Shadow(Option<Vec<ShadowDecl>>),
    /// `text-shadow`: up to [`MAX_SHADOWS`], the first on top, or `none`.
    TextShadow(Option<Vec<ShadowDecl>>),
    /// `text-outline`: up to [`MAX_SHADOWS`] bands, innermost first, each a
    /// shadow whose spread is its width; or `none`.
    TextOutline(Option<Vec<ShadowDecl>>),
    /// `border-top` and the others, `border-top-width` and the others: one side's
    /// width (top, right, bottom, left).
    BorderSide(usize, f32),
    /// `gap`, in px: between a button's icon and its label.
    Gap(f32),
    /// `background-grain`, 0 to 1: still, film-like noise over the background.
    Grain(f32),
    /// `background-clip`: `text` (true) or `border-box`: every `background`
    /// sets it back to `border-box`, as in CSS.
    ClipText(bool),
    /// `border-style`: `solid` draws the border; `none` and `hidden` make its
    /// width 0, whatever `border-width` says, as in CSS.
    BorderStyle(bool),
    /// `background-image`: a gradient, or none.
    Image(Option<GradientRef>),
    /// A second gradient over the image, or none: every `background` and
    /// `background-image` sets it.
    TopImage(Option<GradientRef>),
    /// `border-image-source`: a gradient, or none.
    BorderSource(Option<GradientRef>),
    /// `border-image-slice`.
    BorderSlice(Length),
    /// The `border-box` layer of `background: <A> padding-box, <B> border-box`,
    /// or none: every `background` sets it.
    BorderLayer(Option<GradientRef>),
    /// `transition` or one of its longhands: what it sets of the node's
    /// transition ([`crate::css_transition`]).
    Transition(crate::css_transition::Set),
}

#[derive(Debug, Clone, PartialEq)]
struct Rule {
    selectors: Vec<Selector>,
    decls: Vec<Decl>,
    /// `--name: value` declarations (in `:root` rules only).
    vars: Vec<(String, ColorRef)>,
    /// Those of them that name an icon ([`ICON_VARIABLES`]), by its character.
    icons: Vec<(String, char)>,
    theme: Theme,
}

/// Which theme a rule applies in: `@light` and `@dark` blocks (or their
/// `@media (prefers-color-scheme: …)`) hold rules for one theme only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Theme {
    Any,
    Light,
    Dark,
}

impl Theme {
    fn applies(self, dark: bool) -> bool {
        match self {
            Theme::Any => true,
            Theme::Light => !dark,
            Theme::Dark => dark,
        }
    }
}

/// A parsed style sheet. Two are equal when their rules are, however they
/// were written.
#[derive(Debug, Clone, Default)]
pub struct Sheet {
    rules: Vec<Rule>,
    /// The length variables its `:root` rules set, in order.
    lengths: Vec<LengthVar>,
    /// What it was parsed from, a text for each sheet [`Sheet::then`] joined,
    /// kept to parse again with other lengths (see [`Sheet::with_lengths`]).
    sources: Vec<Arc<str>>,
    /// The lengths its rules were parsed with, if they all had the same.
    known: Option<Lengths>,
}

impl PartialEq for Sheet {
    fn eq(&self, other: &Sheet) -> bool {
        self.rules == other.rules && self.lengths == other.lengths
    }
}

/// A `:root` variable that holds a length, as written (`calc(var(--pad) * 2)`):
/// what that comes to depends on the theme and the sheets around it.
#[derive(Debug, Clone, PartialEq)]
struct LengthVar {
    name: String,
    text: String,
    theme: Theme,
}

/// Length variables by name, in px.
type Lengths = HashMap<String, f32>;

/// A mistake in a sheet: what, and where (1-based).
#[derive(Debug, Clone, PartialEq)]
pub struct ParseError {
    pub line: usize,
    pub col: usize,
    pub message: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "line {}, column {}: {}", self.line, self.col, self.message)
    }
}

impl From<&ParseError> for protocol::scene::StyleError {
    fn from(e: &ParseError) -> Self {
        let n = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
        protocol::scene::StyleError { line: n(e.line), col: n(e.col), message: e.message.clone() }
    }
}

/// A sheet as parsed: what it could read, and each mistake it left out, in order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Parsed {
    pub sheet: Sheet,
    pub errors: Vec<ParseError>,
}

impl Parsed {
    /// The sheet if it had no mistakes, otherwise its first one.
    pub fn strict(self) -> Result<Sheet, ParseError> {
        match self.errors.into_iter().next() {
            Some(e) => Err(e),
            None => Ok(self.sheet),
        }
    }
}

impl Sheet {
    /// Parse `src` as a browser does: a mistake drops what it's in (a declaration
    /// up to its `;`, a rule with a bad selector, an at-rule this dialect doesn't
    /// have) and the rest still applies. Each mistake is in `errors`, with where it
    /// is. Only a sheet over [`MAX_SHEET_BYTES`] is dropped whole.
    pub fn parse(src: &str) -> Parsed {
        if src.len() > MAX_SHEET_BYTES {
            let message = format!("over {MAX_SHEET_BYTES} bytes");
            return Parsed { sheet: Sheet::default(), errors: vec![ParseError { line: 1, col: 1, message }] };
        }
        let mut parsed = parse_over(src, builtin_lengths());
        // An app's sheet is untrusted: its mistakes go to the log and back over the
        // bus, so a sheet of nothing but mistakes mustn't flood either.
        if parsed.errors.len() > MAX_ERRORS {
            let more = parsed.errors.len() - MAX_ERRORS;
            parsed.errors.truncate(MAX_ERRORS + 1);
            parsed.errors[MAX_ERRORS].message = format!("and {more} more mistakes, not listed");
        }
        parsed
    }

    /// The built-in system sheet.
    pub fn system() -> Sheet {
        parse_over(SYSTEM, &[]).strict().expect("the system style sheet parses")
    }

    /// This sheet's rules, then `other`'s: `other` overrides this one where they
    /// match equally, as if it were written at the end. As in CSS, a length
    /// variable `other` sets holds in this sheet's rules too, once they're in a
    /// [`Scope`].
    pub fn then(&self, other: &Sheet) -> Sheet {
        Sheet {
            rules: self.rules.iter().chain(&other.rules).cloned().collect(),
            lengths: self.lengths.iter().chain(&other.lengths).cloned().collect(),
            sources: self.sources.iter().chain(&other.sources).cloned().collect(),
            known: self.known.clone().filter(|k| other.known.as_ref() == Some(k)),
        }
    }

    /// This sheet with its rules parsed with `lengths`: again, unless they were
    /// already. Mistakes were reported when it was first parsed, so they're
    /// dropped here.
    fn with_lengths(self: &Arc<Sheet>, lengths: &Lengths) -> Arc<Sheet> {
        if self.known.as_ref() == Some(lengths) {
            return self.clone();
        }
        let parse = |src: &Arc<str>| Parser::new(src, lengths.clone()).sheet().sheet.rules;
        Arc::new(Sheet {
            rules: self.sources.iter().flat_map(parse).collect(),
            lengths: self.lengths.clone(),
            sources: self.sources.clone(),
            known: Some(lengths.clone()),
        })
    }
}

/// `src` parsed with the length variables it sets, and `under`, those of the sheet
/// under it. Those for one theme count in both here: this is for the mistakes,
/// and a [`Scope`] parses again for its theme.
fn parse_over(src: &str, under: &[LengthVar]) -> Parsed {
    let mut parsed = Parser::new(src, settle(under)).sheet();
    // Each pass knows the variables the one before found, so can work out those
    // that use them.
    for _ in 0..MAX_VAR_DEPTH {
        let found = parsed.sheet.lengths.len();
        if found == 0 {
            break;
        }
        parsed = Parser::new(src, settle(under.iter().chain(&parsed.sheet.lengths))).sheet();
        if parsed.sheet.lengths.len() <= found {
            break;
        }
    }
    parsed
}

/// What length variables come to, in px: the last of each name in `set`, its
/// `var()`s looked up among the rest. One that can't be worked out (it names
/// itself, say) is left out.
fn settle<'a>(set: impl IntoIterator<Item = &'a LengthVar>) -> Lengths {
    let set: Vec<&LengthVar> = set.into_iter().collect();
    let last: HashMap<&str, usize> = set.iter().enumerate().map(|(i, v)| (v.name.as_str(), i)).collect();
    let mut out = Lengths::new();
    // Again while any changes, as one may use another set after it. Each is put in
    // as px, never as text, so variables that name each other can't grow.
    for _ in 0..=MAX_VAR_DEPTH {
        let mut changed = false;
        for (i, v) in set.iter().enumerate() {
            if last[v.name.as_str()] == i
                && let Some(px) = lengths(&v.text, &out).ok().and_then(|text| one_length(&text))
            {
                changed |= out.insert(v.name.clone(), px) != Some(px);
            }
        }
        if !changed {
            break;
        }
    }
    out
}

/// The length variables the built-in system sheet sets: an app's sheet can use
/// them (`padding: var(--control-pad-x)`) without setting them itself.
fn builtin_lengths() -> &'static [LengthVar] {
    static LENGTHS: std::sync::OnceLock<Vec<LengthVar>> = std::sync::OnceLock::new();
    LENGTHS.get_or_init(|| Sheet::system().lengths)
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    /// The mistakes so far, each of which dropped what it was in.
    errors: Vec<ParseError>,
    /// The length variables in force, in px: a value's `var(--name)` of one is
    /// that length (see [`lengths`]).
    lengths: Lengths,
    /// The length variables this sheet sets, in order.
    defined: Vec<LengthVar>,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str, lengths: Lengths) -> Parser<'a> {
        Parser { src, pos: 0, errors: Vec::new(), lengths, defined: Vec::new() }
    }
}

impl Parser<'_> {
    /// The mistake `message`, at where the parser is.
    fn mistake(&self, message: impl Into<String>) -> ParseError {
        let before = &self.src[..self.pos];
        let line = before.matches('\n').count() + 1;
        let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
        ParseError { line, col, message: message.into() }
    }

    fn error<T>(&self, message: impl Into<String>) -> Result<T, ParseError> {
        Err(self.mistake(message))
    }

    fn rest(&self) -> &str {
        &self.src[self.pos..]
    }

    /// Skip whitespace and comments.
    fn skip(&mut self) -> Result<(), ParseError> {
        loop {
            let trimmed = self.rest().trim_start();
            self.pos = self.src.len() - trimmed.len();
            if self.rest().starts_with("/*") {
                match self.rest()[2..].find("*/") {
                    Some(end) => self.pos += end + 4,
                    None => return self.error("a comment that never ends"),
                }
            } else {
                return Ok(());
            }
        }
    }

    fn eat(&mut self, c: char) -> Result<bool, ParseError> {
        self.skip()?;
        if self.rest().starts_with(c) {
            self.pos += c.len_utf8();
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn expect(&mut self, c: char) -> Result<(), ParseError> {
        if self.eat(c)? { Ok(()) } else { self.error(format!("expected `{c}`")) }
    }

    /// A name: letters, digits, `-` and `_`.
    fn ident(&mut self) -> Result<&str, ParseError> {
        self.skip()?;
        let len = self
            .rest()
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(self.rest().len());
        if len == 0 {
            return self.error("expected a name");
        }
        let start = self.pos;
        self.pos += len;
        Ok(&self.src[start..self.pos])
    }

    /// Note mistake `message` here, and go on.
    fn note(&mut self, message: impl Into<String>) {
        let e = self.mistake(message);
        self.errors.push(e);
    }

    /// Skip whitespace and comments, false at the end. A comment that never ends
    /// is a mistake that runs to the end, as in CSS.
    fn skip_or_end(&mut self) -> bool {
        if let Err(e) = self.skip() {
            self.errors.push(e);
            self.pos = self.src.len();
        }
        !self.rest().is_empty()
    }

    /// Step over `c` if it's next (after [`Parser::skip_or_end`]).
    fn eat_now(&mut self, c: char) -> bool {
        let next = self.rest().starts_with(c);
        if next {
            self.pos += c.len_utf8();
        }
        next
    }

    /// Move on to the first of `stops` that isn't inside brackets, a string or a
    /// comment, without stepping over it, and return it (`None` at the end). A
    /// closing bracket with nothing open is passed over, so a stray `)` or `}`
    /// that isn't a stop doesn't end anything.
    fn scan(&mut self, stops: &[char]) -> Option<char> {
        let mut open: Vec<char> = Vec::new();
        let mut chars = self.rest().char_indices().peekable();
        let start = self.pos;
        while let Some((i, c)) = chars.next() {
            if open.is_empty() && stops.contains(&c) {
                self.pos = start + i;
                return Some(c);
            }
            match c {
                '/' if chars.peek().is_some_and(|&(_, n)| n == '*') => {
                    chars.next();
                    let mut star = false;
                    for (_, c) in chars.by_ref() {
                        if star && c == '/' {
                            break;
                        }
                        star = c == '*';
                    }
                }
                '"' | '\'' => {
                    // A string ends at its quote, or (unclosed, as in CSS) its line.
                    while let Some((_, s)) = chars.next() {
                        match s {
                            '\\' => {
                                chars.next();
                            }
                            '\n' => break,
                            s if s == c => break,
                            _ => {}
                        }
                    }
                }
                '(' => open.push(')'),
                '[' => open.push(']'),
                '{' => open.push('}'),
                ')' | ']' | '}' if open.last() == Some(&c) => {
                    open.pop();
                }
                _ => {}
            }
        }
        self.pos = self.src.len();
        None
    }

    /// After a mistake in a declaration: skip the rest of it and its `;`, stopping
    /// before the `}` that closes its rule.
    fn skip_declaration(&mut self) {
        if self.scan(&[';', '}']) == Some(';') {
            self.pos += 1;
        }
    }

    /// After a `{`: skip to past the `}` that closes it.
    fn skip_block(&mut self) {
        if self.scan(&['}']).is_some() {
            self.pos += 1;
        }
    }

    /// After a mistake in a rule's selectors: skip the rule, its block too. Inside
    /// `@dark` (`nested`), a `}` before any `{` closes `@dark`, so stop before it.
    fn skip_rule(&mut self, nested: bool) {
        let stops: &[char] = if nested { &['{', '}'] } else { &['{'] };
        if self.scan(stops) == Some('{') {
            self.pos += 1;
            self.skip_block();
        }
    }

    /// Skip an at-rule this dialect doesn't have: up to its `;`, or past its block.
    fn skip_at_rule(&mut self, nested: bool) {
        let stops: &[char] = if nested { &[';', '{', '}'] } else { &[';', '{'] };
        match self.scan(stops) {
            Some(';') => self.pos += 1,
            Some('{') => {
                self.pos += 1;
                self.skip_block();
            }
            _ => {}
        }
    }

    fn sheet(mut self) -> Parsed {
        let mut rules = Vec::new();
        while self.skip_or_end() {
            if rules.len() >= MAX_RULES {
                self.note(format!("more than {MAX_RULES} rules: the rest are left out"));
                break;
            }
            if self.rest().starts_with('@') {
                self.at_rule(&mut rules);
            } else if let Some(rule) = self.rule(Theme::Any) {
                rules.push(rule);
            }
        }
        let sheet = Sheet {
            rules,
            lengths: self.defined,
            sources: vec![Arc::from(self.src)],
            known: Some(self.lengths),
        };
        Parsed { sheet, errors: self.errors }
    }

    /// An at-rule: `@dark` or `@light` (or its `@media`) and the rules it holds,
    /// added to `rules`. Any other is a mistake, skipped.
    fn at_rule(&mut self, rules: &mut Vec<Rule>) {
        let theme = match self.theme_at_rule() {
            Ok(theme) => theme,
            Err(e) => {
                self.errors.push(e);
                return self.skip_at_rule(false);
            }
        };
        if !self.skip_or_end() || !self.eat_now('{') {
            self.note("expected `{`");
            return self.skip_at_rule(false);
        }
        loop {
            if !self.skip_or_end() {
                self.note("@dark or @light never closes with `}`");
                return;
            }
            if self.eat_now('}') {
                return;
            }
            if self.rest().starts_with('@') {
                self.note("@dark or @light (or its @media) can't hold another at-rule");
                self.skip_at_rule(true);
                continue;
            }
            if rules.len() >= MAX_RULES {
                self.note(format!("more than {MAX_RULES} rules: the rest are left out"));
                self.pos = self.src.len();
                return;
            }
            if let Some(rule) = self.rule(theme) {
                rules.push(rule);
            }
        }
    }

    /// After the `@`: `dark` or `light`, or the web's
    /// `media (prefers-color-scheme: dark)` (or `light`).
    fn theme_at_rule(&mut self) -> Result<Theme, ParseError> {
        const ONLY: &str = "only @dark, @light or @media (prefers-color-scheme: dark or light)";
        let start = self.pos;
        self.pos += 1;
        match self.ident()? {
            "dark" => return Ok(Theme::Dark),
            "light" => return Ok(Theme::Light),
            "media" => {}
            at => {
                let at = at.to_owned();
                self.pos = start;
                return self.error(format!("unknown at-rule @{at}: {ONLY}"));
            }
        }
        let query = self.pos;
        let mut theme = None;
        if self.eat('(')? && self.ident()? == "prefers-color-scheme" && self.eat(':')? {
            theme = match self.ident()? {
                "dark" => Some(Theme::Dark),
                "light" => Some(Theme::Light),
                _ => None,
            };
        }
        match theme {
            Some(theme) if self.eat(')')? => Ok(theme),
            _ => {
                self.pos = query;
                self.skip()?;
                self.error(format!("unsupported media query: {ONLY}"))
            }
        }
    }

    /// A rule, or `None` when a mistake in its selectors drops it (`theme`: the
    /// `@dark` or `@light` it's inside, if any). A mistake in a declaration drops
    /// only that declaration. A rule that never closes keeps what it has, as in CSS.
    fn rule(&mut self, theme: Theme) -> Option<Rule> {
        let nested = theme != Theme::Any;
        let start = self.pos;
        let selectors = match self.selectors() {
            Ok(s) => s,
            Err(e) => {
                self.errors.push(e);
                self.skip_rule(nested);
                return None;
            }
        };
        let root = selectors.iter().all(|s| s.root);
        if !root && selectors.iter().any(|s| s.root) {
            let at = std::mem::replace(&mut self.pos, start);
            self.note(":root can't share a rule with other selectors");
            self.pos = at;
            self.skip_block();
            return None;
        }
        let stateful = selectors.iter().any(|s| s.state.is_some());
        let (mut decls, mut vars, mut icons) = (Vec::new(), Vec::new(), Vec::new());
        loop {
            if !self.skip_or_end() {
                self.note("a rule that never closes with `}`");
                break;
            }
            if self.eat_now('}') {
                break;
            }
            // An empty declaration, as in `;;`, is no mistake.
            if self.eat_now(';') {
                continue;
            }
            if let Err(e) = self.declaration(theme, root, stateful, &mut decls, &mut vars, &mut icons) {
                self.errors.push(e);
                self.skip_declaration();
            }
        }
        Some(Rule { selectors, decls, vars, icons, theme })
    }

    /// A rule's selectors, separated by commas, and the `{` after them.
    fn selectors(&mut self) -> Result<Vec<Selector>, ParseError> {
        let mut selectors = vec![self.selector()?];
        while self.eat(',')? {
            selectors.push(self.selector()?);
        }
        self.expect('{')?;
        Ok(selectors)
    }

    /// One declaration and the `;` after it, if there is one, added to `decls` (or
    /// a variable to `vars`) only if all of it is right.
    fn declaration(
        &mut self,
        theme: Theme,
        root: bool,
        stateful: bool,
        decls: &mut Vec<Decl>,
        vars: &mut Vec<(String, ColorRef)>,
        icons: &mut Vec<(String, char)>,
    ) -> Result<(), ParseError> {
        if self.rest().starts_with("--") {
            self.pos += 2;
            let name = self.ident()?.to_owned();
            if !root {
                return self.error(format!("--{name}: variables are set in :root only"));
            }
            self.expect(':')?;
            if ICON_VARIABLES.contains(&name.as_str()) {
                icons.push((name, self.icon()?));
                if self.skip_or_end() {
                    self.eat_now(';');
                }
                return Ok(());
            }
            // A length (`--pad: 0.25rem`), for later values' lengths, or a colour.
            let start = self.pos;
            let text = self.value_text()?;
            if one_length(&text).is_some() {
                let text = self.src[start..self.pos].trim().to_owned();
                self.defined.push(LengthVar { name, text, theme });
            } else {
                self.pos = start;
                vars.push((name, self.color(false)?));
            }
        } else {
            let at = self.pos;
            let name = self.ident()?.to_owned();
            self.expect(':')?;
            let parsed = self.decl(&name, at)?;
            let sizeless = |d: &Decl| {
                matches!(
                    d,
                    Decl::Color(..)
                        | Decl::Image(_)
                        | Decl::TopImage(_)
                        | Decl::BorderSource(_)
                        | Decl::BorderSlice(_)
                        | Decl::BorderLayer(_)
                        | Decl::BorderWidth(_)
                        | Decl::OutlineWidth(_)
                        | Decl::OutlineOffset(_)
                        | Decl::Shadow(_)
                        | Decl::TextShadow(_)
                        | Decl::TextOutline(_)
                        | Decl::Corners(_)
                        | Decl::Corner(..)
                        | Decl::BorderSide(..)
                        | Decl::Radius(_)
                        | Decl::BorderStyle(_)
                        | Decl::Grain(_)
                        | Decl::ClipText(_)
                        | Decl::Transition(_)
                )
            };
            if stateful && !parsed.iter().all(sizeless) {
                self.pos = at;
                return self.error(format!(
                    "{name}: a rule with a :state sets colours, gradients, borders and transitions only"
                ));
            }
            decls.extend(parsed);
        }
        // The value runs to a `;` or the rule's `}`: step over a `;`.
        if self.skip_or_end() {
            self.eat_now(';');
        }
        Ok(())
    }

    fn selector(&mut self) -> Result<Selector, ParseError> {
        self.skip()?;
        let mut s = Selector { root: false, kind: None, class: None, state: None };
        if self.rest().starts_with(":root") {
            self.pos += 5;
            s.root = true;
            return Ok(s);
        }
        if self.rest().starts_with(|c: char| c.is_ascii_alphabetic()) {
            let name = self.ident()?.to_owned();
            match serde_json::from_value::<NodeKind>(Value::String(name.clone())) {
                Ok(kind) => s.kind = Some(kind),
                Err(_) => return self.error(format!("no widget kind {name:?}")),
            }
        }
        if self.rest().starts_with('.') {
            self.pos += 1;
            s.class = Some(self.ident()?.to_owned());
        }
        if self.rest().starts_with(':') {
            self.pos += 1;
            let state = self.ident()?.to_owned();
            let Some(named) = State::named(&state) else {
                return self.error(format!("no state :{state}"));
            };
            s.state = Some(named);
        }
        if s.kind.is_none() && s.class.is_none() {
            return self.error("expected a widget kind, a .class or :root");
        }
        // No combinators: after a selector comes only a comma or the rule's `{`.
        self.skip()?;
        if !self.rest().starts_with([',', '{']) {
            return self.error("selectors are a kind, a .class and a :state, with nothing between");
        }
        Ok(s)
    }

    /// An icon's name, as its character in the icon font.
    fn icon(&mut self) -> Result<char, ParseError> {
        self.skip()?;
        let rest = self.rest();
        let len = rest.find([';', '}']).unwrap_or(rest.len());
        // (A comment may come after it.)
        let len = rest[..len].find("/*").unwrap_or(len);
        let name = rest[..len].trim();
        match crate::fonts::icon(name) {
            Some(icon) => {
                self.pos += len;
                Ok(icon)
            }
            None => self.error(format!("no icon {name:?} (they're Lucide's: see lucide.dev)")),
        }
    }

    /// The raw text of a value, up to `;` or `}`.
    /// A declaration's value, its lengths written in px (see [`lengths`]).
    fn value_text(&mut self) -> Result<String, ParseError> {
        self.skip()?;
        let len = self.rest().find([';', '}']).unwrap_or(self.rest().len());
        let start = self.pos;
        self.pos += len;
        let text = self.src[start..self.pos].trim();
        if text.is_empty() {
            self.pos = start;
            return self.error("expected a value");
        }
        match lengths(text, &self.lengths) {
            Ok(text) => Ok(text),
            Err(why) => {
                let end = self.pos;
                self.pos = start;
                self.skip()?;
                let e = self.error(format!("{text:?}: {why}"));
                self.pos = end;
                e
            }
        }
    }

    /// A colour value. `currentcolor` is allowed where `current` says: not in a
    /// variable, which holds one colour for the whole sheet.
    fn color(&mut self, current: bool) -> Result<ColorRef, ParseError> {
        let start = self.pos;
        let text = self.value_text()?.to_owned();
        match parse_color_ref(&text, current) {
            Some(c) => Ok(c),
            None => {
                self.pos = start;
                self.skip()?;
                if !current && contains_current(&text) {
                    return self.error(format!("{text:?}: a variable can't hold currentcolor"));
                }
                self.error(format!("{text:?} isn't a colour: {COLOURS}"))
            }
        }
    }

    /// A declaration: one, or for a shorthand (`border`, `background`) the ones
    /// it stands for.
    fn decl(&mut self, name: &str, at: usize) -> Result<Vec<Decl>, ParseError> {
        match name {
            "border" => self.border(),
            "outline" => {
                let (width, visible, color) = self.border_words()?;
                let mut out =
                    vec![Decl::OutlineWidth(if visible == Some(false) { 0.0 } else { width.unwrap_or(3.0) })];
                if let Some(c) = color {
                    out.push(Decl::Color(Prop::OutlineColor, c));
                }
                Ok(out)
            }
            "outline-width" => {
                let w = self.value_with(|t| {
                    border_width(t, true)
                        .ok_or_else(|| format!("{t:?}: a width in px, thin, medium or thick"))
                })?;
                Ok(vec![Decl::OutlineWidth(w)])
            }
            "outline-offset" => {
                let n = self.value_with(|t| {
                    let n: f32 = t
                        .trim()
                        .strip_suffix("px")
                        .unwrap_or(t.trim())
                        .trim_end()
                        .parse()
                        .map_err(|_| format!("{t:?}: a size in px"))?;
                    if n.is_finite() { Ok(n.clamp(-16.0, 16.0)) } else { Err(format!("{t:?}: a size in px")) }
                })?;
                Ok(vec![Decl::OutlineOffset(n)])
            }
            "border-top-left-radius"
            | "border-top-right-radius"
            | "border-bottom-right-radius"
            | "border-bottom-left-radius" => {
                let i = ["border-top-left-radius", "border-top-right-radius", "border-bottom-right-radius"]
                    .iter()
                    .position(|n| *n == name)
                    .unwrap_or(3);
                let n = self
                    .value_with(|t| radius_px(t).ok_or_else(|| format!("{t:?}: a size in px, 0 or more")))?;
                Ok(vec![Decl::Corner(i, n)])
            }
            "box-shadow" => self.value_with(|t| {
                if t.trim() == "none" {
                    return Ok(vec![Decl::Shadow(None)]);
                }
                let items = top_level_items(t);
                if items.len() > MAX_SHADOWS {
                    return Err(format!("{t:?}: at most {MAX_SHADOWS} shadows"));
                }
                let list = items.into_iter().map(shadow).collect::<Result<Vec<_>, String>>()?;
                Ok(vec![Decl::Shadow(Some(list))])
            }),
            "text-shadow" => self.value_with(|t| {
                if t.trim() == "none" {
                    return Ok(vec![Decl::TextShadow(None)]);
                }
                let items = top_level_items(t);
                if items.len() > MAX_SHADOWS {
                    return Err(format!("{t:?}: at most {MAX_SHADOWS} shadows"));
                }
                let list = items.into_iter().map(shadow).collect::<Result<Vec<_>, String>>()?;
                if list.iter().any(|s| s.inset) {
                    return Err(format!("{t:?}: a text shadow can't be inset"));
                }
                Ok(vec![Decl::TextShadow(Some(list))])
            }),
            "text-outline" => self.value_with(|t| {
                if t.trim() == "none" {
                    return Ok(vec![Decl::TextOutline(None)]);
                }
                let items = top_level_items(t);
                if items.len() > MAX_SHADOWS {
                    return Err(format!("{t:?}: at most {MAX_SHADOWS} outlines"));
                }
                let list = items.into_iter().map(outline).collect::<Result<Vec<_>, String>>()?;
                Ok(vec![Decl::TextOutline(Some(list))])
            }),
            "border-top" | "border-right" | "border-bottom" | "border-left" => {
                self.border_side(side_of(name.trim_start_matches("border-")))
            }
            "border-top-width" | "border-right-width" | "border-bottom-width" | "border-left-width" => {
                let side = side_of(name.trim_start_matches("border-").trim_end_matches("-width"));
                let w = self.value_with(|t| {
                    border_width(t, true)
                        .ok_or_else(|| format!("{t:?}: a width in px, thin, medium or thick"))
                })?;
                Ok(vec![Decl::BorderSide(side, w)])
            }
            "background" => self.background(),
            "padding" => self.value_with(|t| {
                let sides = words(t).into_iter().map(size_px).collect::<Option<Vec<f32>>>();
                // As CSS: one value for all four, two for top-and-bottom and the
                // sides, three for top, the sides and bottom, four clockwise.
                let [top, right, bottom, left] = match sides.as_deref() {
                    Some(&[a]) => [a, a, a, a],
                    Some(&[a, b]) => [a, b, a, b],
                    Some(&[a, b, c]) => [a, b, c, b],
                    Some(&[a, b, c, d]) => [a, b, c, d],
                    _ => return Err(format!("{t:?}: one to four sizes in px, 0 or more")),
                };
                Ok([top, right, bottom, left]
                    .into_iter()
                    .enumerate()
                    .map(|(i, n)| Decl::Padding(i, n.min(MAX_PADDING)))
                    .collect())
            }),
            "padding-top" | "padding-right" | "padding-bottom" | "padding-left" => {
                let side = ["padding-top", "padding-right", "padding-bottom", "padding-left"]
                    .iter()
                    .position(|n| *n == name)
                    .expect("one of the four");
                let n =
                    self.value_with(|t| size_px(t).ok_or_else(|| format!("{t:?}: a size in px, 0 or more")))?;
                Ok(vec![Decl::Padding(side, n.min(MAX_PADDING))])
            }
            "transition" => Ok(vec![Decl::Transition(self.value_with(crate::css_transition::shorthand)?)]),
            "transition-property" => {
                Ok(vec![Decl::Transition(self.value_with(crate::css_transition::properties)?)])
            }
            "transition-duration" => {
                Ok(vec![Decl::Transition(self.value_with(crate::css_transition::durations)?)])
            }
            "transition-timing-function" => {
                Ok(vec![Decl::Transition(self.value_with(crate::css_transition::eases)?)])
            }
            "transition-delay" => {
                self.value_with(crate::css_transition::delays)?;
                Ok(Vec::new())
            }
            "background-grain" => {
                let n = self.value_with(|t| {
                    let t = t.trim();
                    if t == "none" {
                        return Ok(0.0);
                    }
                    match t.parse::<f32>() {
                        Ok(n) if n.is_finite() => Ok(n.clamp(0.0, 1.0)),
                        _ => Err(format!("{t:?}: a number from 0 (none) to 1 (the most), or none")),
                    }
                })?;
                Ok(vec![Decl::Grain(n)])
            }
            "gap" => {
                let n =
                    self.value_with(|t| size_px(t).ok_or_else(|| format!("{t:?}: a size in px, 0 or more")))?;
                Ok(vec![Decl::Gap(n.min(MAX_PADDING))])
            }
            "height" => {
                let n =
                    self.value_with(|t| size_px(t).ok_or_else(|| format!("{t:?}: a size in px, 0 or more")))?;
                Ok(vec![Decl::Height(n.min(MAX_HEIGHT))])
            }
            "background-image" => {
                let i = self.value_with(crate::css_gradient::images)?;
                Ok(vec![Decl::Image(i.image), Decl::TopImage(i.top)])
            }
            "border-image" => {
                let b = self.value_with(crate::css_gradient::border_image)?;
                Ok(vec![Decl::BorderSource(b.source), Decl::BorderSlice(b.slice)])
            }
            "border-image-source" => {
                Ok(vec![Decl::BorderSource(self.value_with(crate::css_gradient::border_image_source)?)])
            }
            "border-image-slice" => {
                Ok(vec![Decl::BorderSlice(self.value_with(crate::css_gradient::border_image_slice)?)])
            }
            "border-image-repeat" => {
                self.value_with(|t| {
                    let stretch = |w: &&str| w.eq_ignore_ascii_case("stretch");
                    match t.split_whitespace().collect::<Vec<_>>().as_slice() {
                        ws @ ([_] | [_, _]) if ws.iter().all(stretch) => Ok(()),
                        _ => Err(format!("{t:?}: border-image repeats other than stretch aren't supported")),
                    }
                })?;
                Ok(Vec::new())
            }
            "border-image-width" | "border-image-outset" => {
                self.pos = at;
                self.skip()?;
                self.error(format!("{name} isn't supported: a border image fills the border's width"))
            }
            "background-clip" | "-webkit-background-clip" => {
                let text = self.value_with(|t| match t.trim().to_ascii_lowercase().as_str() {
                    "text" => Ok(true),
                    "border-box" => Ok(false),
                    _ => Err(format!(
                        "{t:?}: background-clip is `text` or `border-box`; padding-box only as the \
                         gradient-border idiom, `background: <gradient> padding-box, <gradient> border-box`"
                    )),
                })?;
                Ok(vec![Decl::ClipText(text)])
            }
            "background-origin" => {
                self.pos = at;
                self.skip()?;
                self.error(format!(
                    "{name} isn't supported: only as the gradient-border idiom, \
                     `background: <gradient> padding-box, <gradient> border-box`"
                ))
            }
            _ => Ok(vec![self.decl_one(name, at)?]),
        }
    }

    /// `background`: a gradient and a colour under it, either or both, in either
    /// order ([`crate::css_gradient::background`]). As in CSS, what it leaves
    /// out is reset: no image, and `transparent` under it.
    fn background(&mut self) -> Result<Vec<Decl>, ParseError> {
        let b = self.value_with(crate::css_gradient::background)?;
        Ok(vec![
            Decl::Color(Prop::Background, b.color),
            Decl::Image(b.image),
            Decl::TopImage(b.top),
            Decl::BorderLayer(b.border_box),
            Decl::ClipText(false),
        ])
    }

    /// A value read by `read`, which says what's wrong with it if anything is.
    fn value_with<T>(&mut self, read: impl Fn(&str) -> Result<T, String>) -> Result<T, ParseError> {
        let start = self.pos;
        let text = self.value_text()?.to_owned();
        read(&text).or_else(|why| {
            self.pos = start;
            self.skip()?;
            self.error(why)
        })
    }

    /// `border`: a width, a style and a colour, in any order, each at most once.
    /// What it leaves out takes CSS's initial value: `medium` (3px), `none` and
    /// `currentcolor`. So `border: 2px red` draws nothing, as in a browser.
    /// `border-top` and the other sides: a width and style for that side, and
    /// the colour, if given, for the whole border (the sides share one colour).
    fn border_side(&mut self, side: usize) -> Result<Vec<Decl>, ParseError> {
        let (width, visible, color) = self.border_words()?;
        let mut out =
            vec![Decl::BorderSide(side, if visible == Some(false) { 0.0 } else { width.unwrap_or(3.0) })];
        if let Some(c) = color {
            out.push(Decl::Color(Prop::BorderColor, c));
        }
        Ok(out)
    }

    fn border(&mut self) -> Result<Vec<Decl>, ParseError> {
        let (width, style, color) = self.border_words()?;
        Ok(vec![
            Decl::BorderWidth(width.unwrap_or(3.0)),
            Decl::BorderStyle(style.unwrap_or(false)),
            Decl::Color(Prop::BorderColor, color.unwrap_or(ColorRef::Current)),
        ])
    }

    /// A border shorthand's width, style (solid or not) and colour, each if given.
    #[allow(clippy::type_complexity)]
    fn border_words(&mut self) -> Result<(Option<f32>, Option<bool>, Option<ColorRef>), ParseError> {
        let start = self.pos;
        let text = self.value_text()?.to_owned();
        let (mut width, mut style, mut color) = (None, None, None);
        let bad = |p: &mut Self, why: String| {
            p.pos = start;
            p.skip().and_then(|()| p.error(format!("{text:?}: {why}")))
        };
        for word in words(&text) {
            let slot = if let Some(w) = border_width(word, false) {
                width.replace(w).is_some()
            } else if let Some(s) = border_style(word) {
                match s {
                    Ok(visible) => style.replace(visible).is_some(),
                    Err(why) => return bad(self, why),
                }
            } else if let Some(c) = parse_color_ref(word, true) {
                color.replace(c).is_some()
            } else {
                return bad(self, format!("{word:?} isn't a width, a style (solid or none) or a colour"));
            };
            if slot {
                return bad(self, "a width, a style and a colour, each at most once".into());
            }
        }
        Ok((width, style, color))
    }

    fn decl_one(&mut self, name: &str, at: usize) -> Result<Decl, ParseError> {
        let prop = match name {
            "color" => Prop::Color,
            "background-color" => Prop::Background,
            "border-color" => Prop::BorderColor,
            "accent-color" => Prop::AccentColor,
            "caret-color" => Prop::CaretColor,
            "selection-color" => Prop::SelectionColor,
            "placeholder-color" => Prop::PlaceholderColor,
            "outline-color" => Prop::OutlineColor,
            "font-family" => Prop::FontFamily,
            "font-size" => Prop::FontSize,
            "font-weight" => Prop::FontWeight,
            "font-style" => Prop::FontStyle,
            "border-width" => Prop::BorderWidth,
            "border-radius" => Prop::BorderRadius,
            "border-style" => Prop::BorderStyle,
            other => {
                self.pos = at;
                return self.error(format!(
                    "no property {other:?} (styles set colours, fonts, borders, outlines, shadows, padding, height, gap and transitions only)"
                ));
            }
        };
        if !matches!(
            prop,
            Prop::FontFamily
                | Prop::FontSize
                | Prop::FontWeight
                | Prop::FontStyle
                | Prop::BorderWidth
                | Prop::BorderRadius
                | Prop::BorderStyle
        ) {
            return Ok(Decl::Color(prop, self.color(true)?));
        }
        let start = self.pos;
        let text = self.value_text()?.to_owned();
        let bad = |p: &mut Self, why: &str| {
            p.pos = start;
            p.skip().and_then(|()| p.error(format!("{text:?}: {why}")))
        };
        match prop {
            Prop::FontFamily => {
                let families: Vec<String> = text
                    .split(',')
                    .map(|f| f.trim().trim_matches(|c| c == '"' || c == '\'').trim().to_owned())
                    .collect();
                if families.iter().any(String::is_empty) {
                    return bad(self, "a list of family names, separated by commas");
                }
                Ok(Decl::Families(families.into()))
            }
            Prop::FontSize => {
                let n = text.strip_suffix("px").unwrap_or(&text).trim().parse::<f32>().ok();
                match n {
                    Some(n) if n.is_finite() => Ok(Decl::Size(crate::theme::size::clamp(n))),
                    _ => bad(self, "a size in px"),
                }
            }
            Prop::BorderWidth => match border_width(&text, true) {
                Some(w) => Ok(Decl::BorderWidth(w)),
                None => bad(self, "a size in px, 0 or more, or thin, medium or thick"),
            },
            Prop::BorderStyle => match border_style(&text) {
                Some(Ok(visible)) => Ok(Decl::BorderStyle(visible)),
                Some(Err(why)) => bad(self, &why),
                None => bad(self, "solid, none or hidden"),
            },
            Prop::BorderRadius => {
                // One size for every corner, or two to four as CSS has them: top
                // left and bottom right, then the others; top left, the top right
                // and bottom left, bottom right; or each, clockwise.
                let sizes: Option<Vec<f32>> = text.split_whitespace().map(radius_px).collect();
                match sizes.as_deref() {
                    Some(&[n]) => Ok(Decl::Radius(n)),
                    Some(&[a, b]) => Ok(Decl::Corners([a, b, a, b])),
                    Some(&[a, b, c]) => Ok(Decl::Corners([a, b, c, b])),
                    Some(&[a, b, c, d]) => Ok(Decl::Corners([a, b, c, d])),
                    _ => bad(self, "a size in px, 0 or more, or two to four of them"),
                }
            }
            Prop::FontWeight => match text.as_str() {
                "normal" => Ok(Decl::Weight(400)),
                "bold" => Ok(Decl::Weight(700)),
                n => match n.parse::<u16>() {
                    Ok(w) if (100..=900).contains(&w) => Ok(Decl::Weight(w)),
                    _ => bad(self, "normal, bold, or 100 to 900"),
                },
            },
            _ => match text.as_str() {
                "normal" => Ok(Decl::Italic(false)),
                "italic" | "oblique" => Ok(Decl::Italic(true)),
                _ => bad(self, "normal or italic"),
            },
        }
    }
}

/// The colours a sheet may write, for messages.
const COLOURS: &str = "#rgb, #rrggbb (with alpha: #rgba, #rrggbbaa), rgb(), hsl(), hwb(), \
                       lab(), lch(), oklab(), oklch(), color(), a colour name, \
                       transparent, currentcolor or var(--name[, fallback])";

/// A colour as CSS writes it ([`crate::css_color`]), `var(--name)` or
/// `var(--name, fallback)`, or (where `current` allows it) `currentcolor`.
pub(crate) fn parse_color_ref(text: &str, current: bool) -> Option<ColorRef> {
    parse_color_ref_at(text, current, 0)
}

fn parse_color_ref_at(text: &str, current: bool, depth: usize) -> Option<ColorRef> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("currentcolor") {
        return current.then_some(ColorRef::Current);
    }
    let var = text.get(..4).filter(|f| f.eq_ignore_ascii_case("var(")).and(text.strip_suffix(')'));
    if let Some(inner) = var.map(|t| &t[4..]) {
        let (name, fallback) = match inner.split_once(',') {
            Some((name, fallback)) if depth < MAX_VAR_DEPTH => {
                (name, Some(Box::new(parse_color_ref_at(fallback, current, depth + 1)?)))
            }
            Some(_) => return None,
            None => (inner, None),
        };
        let name = name.trim().strip_prefix("--")?;
        let ok = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        return ok.then(|| ColorRef::Var(name.to_owned(), fallback));
    }
    crate::css_color::parse(text).map(ColorRef::Value)
}

/// Whether `text` names `currentcolor` anywhere (a variable's fallback, say).
fn contains_current(text: &str) -> bool {
    text.to_ascii_lowercase().contains("currentcolor")
}

/// A value's words, split at spaces outside brackets (`2px rgb(1 2 3)` is two).
fn words(text: &str) -> Vec<&str> {
    let (mut out, mut depth, mut start) = (Vec::new(), 0usize, None);
    for (i, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            c if c.is_whitespace() && depth == 0 => {
                if let Some(s) = start.take() {
                    out.push(&text[s..i]);
                }
                continue;
            }
            _ => {}
        }
        start.get_or_insert(i);
    }
    out.extend(start.map(|s| &text[s..]));
    out
}

/// A border width: `0`, a size in px, or `thin` (1px), `medium` (3px) or `thick`
/// (5px), kept to [`MAX_BORDER_WIDTH`]. `unitless` also takes a bare number, as
/// `border-width` always has here (CSS doesn't); the `border` shorthand doesn't.
/// Which side `name` is: top, right, bottom or left (0 to 3).
fn side_of(name: &str) -> usize {
    ["top", "right", "bottom", "left"].iter().position(|n| *n == name).expect("one of the four")
}

fn border_width(text: &str, unitless: bool) -> Option<f32> {
    let text = text.trim();
    let n: f32 = match text.to_ascii_lowercase().as_str() {
        "thin" => 1.0,
        "medium" => 3.0,
        "thick" => 5.0,
        "0" => 0.0,
        t => match t.strip_suffix("px") {
            Some(n) => n.trim_end().parse().ok()?,
            None if unitless => t.parse().ok()?,
            None => return None,
        },
    };
    (n.is_finite() && n >= 0.0).then(|| n.min(MAX_BORDER_WIDTH))
}

/// A border style: `Some(Ok(drawn))` for one this dialect draws, `Some(Err)` for
/// one it doesn't (`dashed`, ...), `None` if it isn't a style at all.
fn border_style(text: &str) -> Option<Result<bool, String>> {
    match text.trim().to_ascii_lowercase().as_str() {
        "solid" => Some(Ok(true)),
        "none" | "hidden" => Some(Ok(false)),
        s @ ("dotted" | "dashed" | "double" | "groove" | "ridge" | "inset" | "outset") => {
            Some(Err(format!("{s} borders aren't drawn: only solid, none and hidden")))
        }
        _ => None,
    }
}

/// A size: `0`, or a number of px (`6px`, or bare as `border-width` takes it).
/// Pixels in a `rem`: CSS's root font size.
pub const REM: f32 = 16.0;

/// `text` with its lengths written in px: each `var(--name)` of a length
/// variable in `vars` as its px, each `Nrem` as `N*16px`, and each `calc()` (of
/// `+`, `-`, `*`, `/` and brackets) as what it comes to. Other `var()`s, colours
/// and words are left as they are.
fn lengths(text: &str, vars: &HashMap<String, f32>) -> Result<String, String> {
    // Length variables first, as px.
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("var(") {
        out.push_str(&rest[..at]);
        let inner = &rest[at + 4..];
        let Some(close) = inner.find(')') else { return Err("a var( without its )".into()) };
        let (name, fallback) = match inner[..close].split_once(',') {
            Some((n, f)) => (n.trim(), Some(f.trim())),
            None => (inner[..close].trim(), None),
        };
        match name.strip_prefix("--").and_then(|n| vars.get(n)) {
            Some(px) => out.push_str(&format!("{px}px")),
            // A colour variable, or one this sheet hasn't set: as it was, unless
            // its fallback is a length.
            None => match fallback.and_then(one_length) {
                Some(px) if name.strip_prefix("--").is_some_and(|n| !n.is_empty()) => {
                    out.push_str(&format!("{px}px"))
                }
                _ => out.push_str(&rest[at..at + 4 + close + 1]),
            },
        }
        rest = &inner[close + 1..];
    }
    out.push_str(rest);
    // Then rem, as px.
    let words: Vec<String> = split_keeping(&out)
        .into_iter()
        .map(|w| match w.strip_suffix("rem").and_then(|n| n.parse::<f32>().ok()) {
            Some(n) => format!("{}px", n * REM),
            None => w.to_owned(),
        })
        .collect();
    let mut out = words.concat();
    // Then calc(), innermost brackets and all, as px.
    while let Some(at) = out.find("calc(") {
        let mut depth = 0;
        let mut end = None;
        for (i, c) in out[at + 4..].char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(at + 4 + i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(end) = end else { return Err("a calc( without its )".into()) };
        let (n, length) = calc(&out[at + 5..end])?;
        let value = if length { format!("{n}px") } else { format!("{n}") };
        out.replace_range(at..=end, &value);
    }
    Ok(out)
}

/// `text` split into words and the spaces and punctuation between them, so
/// joining them again gives `text`.
fn split_keeping(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let word = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '%' || c == '#';
    let mut in_word = text.chars().next().is_some_and(word);
    for (i, c) in text.char_indices() {
        if word(c) != in_word {
            out.push(&text[start..i]);
            start = i;
            in_word = !in_word;
        }
    }
    out.push(&text[start..]);
    out
}

/// What `calc()`'s inside comes to, and whether it's a length (else a number).
fn calc(text: &str) -> Result<(f32, bool), String> {
    let mut tokens = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            ' ' | '\t' | '\n' => {}
            '+' | '*' | '/' | '(' | ')' => tokens.push(text[i..i + 1].to_owned()),
            '-' if tokens.last().is_some_and(|t: &String| t != "(" && !"+-*/".contains(t.as_str())) => {
                tokens.push("-".into())
            }
            _ => {
                let mut end = i + c.len_utf8();
                while let Some(&(j, d)) = chars.peek() {
                    if d.is_ascii_alphanumeric() || d == '.' || d == '%' {
                        end = j + d.len_utf8();
                        chars.next();
                    } else {
                        break;
                    }
                }
                tokens.push(text[i..end].to_owned());
            }
        }
    }
    let mut at = 0;
    let v = sum(&tokens, &mut at)?;
    if at != tokens.len() {
        return Err(format!("calc({text}): can't read {:?}", tokens[at]));
    }
    Ok(v)
}

fn sum(t: &[String], at: &mut usize) -> Result<(f32, bool), String> {
    let mut v = product(t, at)?;
    while let Some(op) = t.get(*at).filter(|o| *o == "+" || *o == "-") {
        let minus = op == "-";
        *at += 1;
        let r = product(t, at)?;
        if r.1 != v.1 {
            return Err("calc(): can't add a length and a number".into());
        }
        v.0 += if minus { -r.0 } else { r.0 };
    }
    Ok(v)
}

fn product(t: &[String], at: &mut usize) -> Result<(f32, bool), String> {
    let mut v = factor(t, at)?;
    while let Some(op) = t.get(*at).filter(|o| *o == "*" || *o == "/") {
        let divide = op == "/";
        *at += 1;
        let r = factor(t, at)?;
        if divide {
            if r.1 || r.0 == 0.0 {
                return Err("calc(): divide only by a number other than 0".into());
            }
            v.0 /= r.0;
        } else {
            if v.1 && r.1 {
                return Err("calc(): can't multiply two lengths".into());
            }
            v = (v.0 * r.0, v.1 || r.1);
        }
    }
    Ok(v)
}

fn factor(t: &[String], at: &mut usize) -> Result<(f32, bool), String> {
    let Some(tok) = t.get(*at) else { return Err("calc(): it ends too soon".into()) };
    *at += 1;
    if tok == "(" {
        let v = sum(t, at)?;
        if t.get(*at).map(String::as_str) != Some(")") {
            return Err("calc(): a ( without its )".into());
        }
        *at += 1;
        return Ok(v);
    }
    if tok == "-" {
        let (n, l) = factor(t, at)?;
        return Ok((-n, l));
    }
    if let Some(n) = tok.strip_suffix("px").and_then(|n| n.parse::<f32>().ok()) {
        return Ok((n, true));
    }
    match tok.parse::<f32>() {
        Ok(n) => Ok((n, false)),
        Err(_) => Err(format!("calc(): {tok:?} isn't a number or a length in px or rem")),
    }
}

/// `text` as one length in px, if that's what it is (after [`lengths`]).
fn one_length(text: &str) -> Option<f32> {
    let t = text.trim();
    let n: f32 = t.strip_suffix("px")?.trim_end().parse().ok()?;
    n.is_finite().then_some(n)
}

/// A corner radius in px, kept to sensible sizes (the shader draws whatever
/// it's given).
fn radius_px(text: &str) -> Option<f32> {
    let n: f32 = text.trim().strip_suffix("px").unwrap_or(text.trim()).trim_end().parse().ok()?;
    (n.is_finite() && n >= 0.0).then(|| n.min(MAX_RADIUS))
}

fn size_px(text: &str) -> Option<f32> {
    let t = text.trim();
    let n: f32 = t.strip_suffix("px").unwrap_or(t).trim_end().parse().ok()?;
    (n.is_finite() && n >= 0.0).then_some(n)
}

/// The most padding a sheet may ask for on a side, in logical pixels.
pub const MAX_PADDING: f32 = 64.0;
/// The tallest a sheet may make a control, in logical pixels.
pub const MAX_HEIGHT: f32 = 128.0;
/// The thickest border a sheet may ask for, in logical pixels.
pub const MAX_BORDER_WIDTH: f32 = 16.0;
/// The largest corner radius a sheet may ask for.
pub const MAX_RADIUS: f32 = 256.0;

// --- Computed styles ---------------------------------------------------------------

/// Variables, by name without the `--`.
pub type Vars = HashMap<String, Rgba>;

/// The variables that hold an icon's Lucide name rather than a colour or a
/// length, without the `--`: what opens a tree's row or a section, and what
/// closes it. Only these, so a mistyped colour elsewhere is still a mistake.
pub const ICON_VARIABLES: &[&str] = &["disclosure-icon", "disclosure-icon-open"];

/// The icon variables in force, by name without the `--`: each one's character
/// in the icon font.
pub type Icons = HashMap<String, char>;

/// A font, as text is shaped with it.
#[derive(Debug, Clone, PartialEq)]
pub struct Font {
    /// Family names in order of preference, ending (usually) in a generic one.
    pub families: Arc<[String]>,
    pub size: f32,
    /// As a sheet gives it: what it's drawn at goes by `regular` too.
    pub weight: u16,
    /// The weight text of weight 400 is drawn at in the UI's fonts, the font weight
    /// setting's; other weights move with it (see [`crate::fonts::drawn_weight`]).
    pub regular: u16,
    pub italic: bool,
    /// The space between an icon and the label after it, in px, where a sheet
    /// sets `gap` on the widget (a button's); otherwise a space character's.
    /// Not inherited: set on the font a widget's label is drawn and measured in.
    pub icon_gap: Option<f32>,
    /// Space added after each letter, in px (an html node's `letter-spacing`).
    pub letter_spacing: f32,
}

impl Default for Font {
    fn default() -> Font {
        Font {
            families: Arc::from(vec!["sans-serif".to_owned()]),
            size: crate::theme::size::BODY,
            weight: 400,
            regular: 400,
            italic: false,
            icon_gap: None,
            letter_spacing: 0.0,
        }
    }
}

/// A `box-shadow`: offset, blur and spread in px, its colour, and whether it's
/// `inset` (drawn inside the padding box) or outside, under the background.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoxShadow {
    pub dx: f32,
    pub dy: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: Rgba,
    pub inset: bool,
}

impl Default for BoxShadow {
    fn default() -> BoxShadow {
        BoxShadow { dx: 0.0, dy: 0.0, blur: 0.0, spread: 0.0, color: Rgba::TRANSPARENT, inset: false }
    }
}

impl BoxShadow {
    /// The same, clear: what it fades in from or out to.
    pub fn clear(self) -> BoxShadow {
        let [r, g, b, _] = self.color.0;
        BoxShadow { color: Rgba([r, g, b, 0]), ..self }
    }
}

/// The most shadows one `box-shadow` may list.
pub const MAX_SHADOWS: usize = 4;

/// A node's `box-shadow` list, as CSS orders it: the first on top. Never
/// empty in a [`Style`] (`none` is no list).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Shadows {
    list: [BoxShadow; MAX_SHADOWS],
    len: usize,
}

impl Shadows {
    /// The first [`MAX_SHADOWS`] of `list`.
    pub fn new(list: &[BoxShadow]) -> Shadows {
        let len = list.len().min(MAX_SHADOWS);
        let mut out = Shadows { list: [BoxShadow::default(); MAX_SHADOWS], len };
        out.list[..len].copy_from_slice(&list[..len]);
        out
    }

    pub fn as_slice(&self) -> &[BoxShadow] {
        &self.list[..self.len]
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Its inset shadows alone.
    pub fn inset_only(&self) -> Shadows {
        let list: Vec<BoxShadow> = self.as_slice().iter().filter(|s| s.inset).copied().collect();
        Shadows::new(&list)
    }
}

/// One shadow of a `box-shadow` declaration, its colour unresolved.
#[derive(Debug, Clone, PartialEq)]
struct ShadowDecl {
    inset: bool,
    dx: f32,
    dy: f32,
    blur: f32,
    spread: f32,
    color: ColorRef,
}

/// `text`'s items separated by commas outside brackets (a colour's
/// `rgb(0, 0, 0)` keeps its own).
fn top_level_items(text: &str) -> Vec<&str> {
    let (mut out, mut depth, mut start) = (Vec::new(), 0usize, 0);
    for (i, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.push(text[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(text[start..].trim());
    out
}

/// One shadow of a `box-shadow` list: two to four sizes in px (x, y, blur,
/// spread), a colour (`currentcolor` without one) and `inset`, in any order as
/// CSS has it, the sizes together.
fn shadow(t: &str) -> Result<ShadowDecl, String> {
    if t.is_empty() {
        return Err("an empty shadow in the list".to_owned());
    }
    let (mut lengths, mut color, mut inset) = (Vec::new(), None, false);
    for word in words(t) {
        if word.eq_ignore_ascii_case("inset") && !inset {
            inset = true;
            continue;
        }
        let n = word.strip_suffix("px").unwrap_or(word);
        if let Ok(n) = n.parse::<f32>()
            && n.is_finite()
        {
            lengths.push(n.clamp(-MAX_SHADOW, MAX_SHADOW));
        } else if let Some(c) = parse_color_ref(word, true).filter(|_| color.is_none()) {
            color = Some(c);
        } else {
            return Err(format!("{word:?} isn't a size in px, a colour or inset"));
        }
    }
    let (dx, dy, blur, spread) = match lengths[..] {
        [dx, dy] => (dx, dy, 0.0, 0.0),
        [dx, dy, b] => (dx, dy, b, 0.0),
        [dx, dy, b, s] => (dx, dy, b, s),
        _ => return Err(format!("{t:?}: two to four sizes (x, y, blur, spread) and a colour")),
    };
    if blur < 0.0 {
        return Err(format!("{t:?}: the blur can't be negative"));
    }
    Ok(ShadowDecl { inset, dx, dy, blur, spread, color: color.unwrap_or(ColorRef::Current) })
}

/// One band of a `text-outline` list: a width in px, more than 0, and a
/// colour (`currentcolor` without one), in either order. Kept as a shadow
/// spread by its width, so it fades as a shadow does.
fn outline(t: &str) -> Result<ShadowDecl, String> {
    let (mut width, mut color) = (None, None);
    for word in words(t) {
        let n = word.strip_suffix("px").unwrap_or(word);
        if let Ok(n) = n.parse::<f32>()
            && n.is_finite()
            && width.is_none()
        {
            width = Some(n);
        } else if let Some(c) = parse_color_ref(word, true).filter(|_| color.is_none()) {
            color = Some(c);
        } else {
            return Err(format!("{word:?} isn't a width in px or a colour"));
        }
    }
    match width {
        Some(w) if w > 0.0 => Ok(ShadowDecl {
            inset: false,
            dx: 0.0,
            dy: 0.0,
            blur: 0.0,
            spread: w.min(MAX_SHADOW),
            color: color.unwrap_or(ColorRef::Current),
        }),
        _ => Err(format!("{t:?}: an outline is a width in px, more than 0, and a colour")),
    }
}

/// The most a shadow may be offset, blurred or spread, in px.
pub const MAX_SHADOW: f32 = 64.0;

/// A shadow list with its colours resolved against `vars`, `currentcolor`
/// being `current`; `None` if any colour doesn't resolve.
fn resolve_shadows(list: &[ShadowDecl], vars: &Vars, current: Rgba) -> Option<Shadows> {
    let resolved: Option<Vec<BoxShadow>> = list
        .iter()
        .map(|d| {
            let color = match resolve(&d.color, vars)? {
                Paint::Value(c) => c,
                Paint::Current => current,
            };
            Some(BoxShadow { dx: d.dx, dy: d.dy, blur: d.blur, spread: d.spread, color, inset: d.inset })
        })
        .collect();
    resolved.map(|l| Shadows::new(&l))
}

/// The theme's variables for text on a surface, which give way in a selected
/// row to the row's own colour (see [`Style::ink`]).
const SURFACE_INKS: [&str; 3] = ["text", "muted", "accent"];

/// A node's computed style.
#[derive(Debug, Clone)]
pub struct Style {
    /// The variables in force: the system's, and the app's inside its windows.
    pub vars: Arc<Vars>,
    /// The icon variables in force, for an `icon: "$name"` prop.
    pub icons: Arc<Icons>,
    pub color: Rgba,
    pub accent: Rgba,
    pub font: Font,
    pub background: Option<Rgba>,
    /// `background-image`: a gradient drawn over `background`. Not inherited.
    /// Shared, as a gradient is big and styles are cloned often.
    pub background_image: Option<Arc<Gradient>>,
    /// A second gradient drawn over `background_image`: the first of two
    /// background layers. Not inherited.
    pub background_top: Option<Arc<Gradient>>,
    /// Its border shaded with a gradient: `border-image`, or the `border-box`
    /// layer of the gradient-border idiom. Not inherited.
    pub border_gradient: Option<Arc<BorderGradient>>,
    pub border: Option<Rgba>,
    pub caret: Option<Rgba>,
    pub selection: Option<Rgba>,
    pub placeholder: Option<Rgba>,
    /// `border-width` and `border-radius`, when a rule sets them. Not inherited.
    pub border_width: Option<f32>,
    /// Each side's border width (top, right, bottom, left), where a sheet set one
    /// side apart from the rest; drawn as straight rules, in the border colour.
    /// Not inherited.
    pub border_sides: Option<[f32; 4]>,
    pub radius: Option<f32>,
    /// Each corner's own radius where a rule gives one (`border-radius` with
    /// several sizes, `border-top-left-radius`), from the top left clockwise;
    /// the others are `radius`. See [`Style::rounding`]. Not inherited.
    pub corners: [Option<f32>; 4],
    /// `padding` (top, right, bottom, left) and `height`, in px, when a rule
    /// sets them: the room round a control's content, and its height. Not
    /// inherited, and never set by a rule with a state.
    pub padding: [Option<f32>; 4],
    pub height: Option<f32>,
    /// The outline drawn outside the border (the focus ring where the sheet sets
    /// none): `outline-width`, `outline-offset` and `outline-color`. Not
    /// inherited.
    pub outline_width: Option<f32>,
    pub outline_offset: Option<f32>,
    pub outline_color: Option<Rgba>,
    /// `box-shadow`: up to [`MAX_SHADOWS`] soft shadows, the first on top:
    /// outer ones under its background, inset ones inside its border, over
    /// the background. Not inherited.
    pub shadow: Option<Shadows>,
    /// `text-shadow`: up to [`MAX_SHADOWS`] shadows behind a label's glyphs,
    /// the first on top (its `shadow` prop beats it). Inherited, as in CSS.
    pub text_shadow: Option<Shadows>,
    /// `text-outline`: up to [`MAX_SHADOWS`] bands round a label's glyphs,
    /// innermost first, each a shadow whose spread is its width (its
    /// `outlines` prop beats it). Inherited.
    pub text_outline: Option<Shadows>,
    /// Whether it's in a list's selected row whose `:selected` rule sets the
    /// text's colour (see [`Style::ink`]). Inherited, up to something with a
    /// background of its own.
    pub on_selection: bool,
    /// `gap`: between a widget's icon and its label, in px. Not inherited.
    pub gap: Option<f32>,
    /// `background-grain`: how much still, film-like noise goes over its
    /// background, 0 to 1 (see [`Gradient::grain`]). Not inherited.
    pub background_grain: Option<f32>,
    /// `background-clip: text`: its background image fills its text's glyphs
    /// instead of its box (a label's only). Not inherited.
    pub background_clip_text: Option<bool>,
    /// `transition`: how its colours fade when its state changes, where a
    /// rule says; `None` fades them as the compositor always has. Not
    /// inherited.
    pub transition: Option<Arc<crate::css_transition::Transition>>,
}

/// How a quad's corners are rounded, as [`crate::scene::QuadItem`]'s fields of
/// the same names: see [`Style::rounding`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rounding {
    pub radius: f32,
    pub square: u8,
    pub corners: Option<Radii>,
}

impl Style {
    /// How to round the corners of `rect`, a box in this style whose radius is
    /// `r` where no corner has its own, or a shape `by` out from that box all
    /// round (its shadow's spread, its outline), or in if it's negative (what's
    /// inside its border). A square corner of its own stays square.
    pub fn rounding(&self, r: f32, by: f32, rect: &Rect) -> Rounding {
        if self.corners == [None; 4] {
            return Rounding { radius: (r + by).max(0.0), square: 0, corners: None };
        }
        let each =
            self.corners.map(|c| c.unwrap_or(r)).map(|c| if c > 0.0 { (c + by).max(0.0) } else { 0.0 });
        let radius = each.into_iter().fold(0.0, f32::max);
        let square = each.iter().enumerate().filter(|(_, c)| **c == 0.0).fold(0, |m, (i, _)| m | 1 << i);
        // One radius and the square corners say it, unless two round corners
        // differ. Each is then a circle that fits in its quarter of the box, as
        // the shader keeps one radius.
        let half = (rect.w.min(rect.h) * 0.5).max(0.0);
        let differ = each.iter().any(|&c| c > 0.0 && c != radius);
        let corners = differ.then(|| Radii::new(each.map(|c| [c.min(half); 2])));
        Rounding { radius, square, corners }
    }

    /// Whether the two are the same style: what they'd draw, and pass on to
    /// children, is the same.
    pub fn same(&self, o: &Style) -> bool {
        (Arc::ptr_eq(&self.vars, &o.vars) || self.vars == o.vars)
            && (Arc::ptr_eq(&self.icons, &o.icons) || self.icons == o.icons)
            && self.color == o.color
            && self.accent == o.accent
            && self.font == o.font
            && self.background == o.background
            && self.background_image == o.background_image
            && self.background_top == o.background_top
            && self.border_gradient == o.border_gradient
            && self.border == o.border
            && self.caret == o.caret
            && self.selection == o.selection
            && self.placeholder == o.placeholder
            && self.border_width == o.border_width
            && self.border_sides == o.border_sides
            && self.radius == o.radius
            && self.corners == o.corners
            && self.padding == o.padding
            && self.height == o.height
            && self.outline_width == o.outline_width
            && self.outline_offset == o.outline_offset
            && self.outline_color == o.outline_color
            && self.shadow == o.shadow
            && self.text_shadow == o.text_shadow
            && self.text_outline == o.text_outline
            && self.on_selection == o.on_selection
            && self.gap == o.gap
            && self.background_grain == o.background_grain
            && self.background_clip_text == o.background_clip_text
            && self.transition == o.transition
    }

    /// The colour text or an icon is drawn in, given its `color` prop: that, or
    /// `color` without one. In a selected row the theme's text colours give way
    /// to the row's: they're chosen to read on a surface, not on the accent (and
    /// `$accent` itself would vanish there). Any other colour stays. A sheet's
    /// `color: var(--muted)` gives way the same, as the style is computed.
    pub fn ink(&self, prop: Option<&str>) -> Rgba {
        match prop {
            Some(c)
                if self.on_selection && c.strip_prefix('$').is_some_and(|c| SURFACE_INKS.contains(&c)) =>
            {
                self.color
            }
            Some(c) => self.resolve(c).unwrap_or(self.color),
            None => self.color,
        }
    }

    /// Its padding on `side` (0 top, 1 right, 2 bottom, 3 left), or `default`
    /// where no rule sets it.
    pub fn pad(&self, side: usize, default: f32) -> f32 {
        self.padding[side].unwrap_or(default)
    }

    /// Whether a rule gives it a background (a colour, a gradient or both) or a
    /// gradient border.
    pub fn has_background(&self) -> bool {
        self.background.is_some()
            || self.background_image.is_some()
            || self.background_top.is_some()
            || self.border_gradient.is_some()
    }

    /// A variable's colour, or magenta if the sheet forgot it (so it shows).
    pub fn var(&self, name: &str) -> Rgba {
        self.vars.get(name).copied().unwrap_or(Rgba([255, 0, 255, 255]))
    }

    /// A colour prop's value: any colour a sheet may write, or `$name` for a variable.
    pub fn resolve(&self, text: &str) -> Option<Rgba> {
        if let Some(name) = text.strip_prefix('$') {
            return self.vars.get(name).copied();
        }
        match resolve(&parse_color_ref(text, true)?, &self.vars)? {
            Paint::Value(c) => Some(c),
            Paint::Current => Some(self.color),
        }
    }

    /// A path's `fill` or `stroke` that is a gradient, as a sheet writes one:
    /// `None` for a colour, one that can't be read, or one naming a variable
    /// that isn't set.
    pub fn resolve_gradient(&self, text: &str) -> Option<Gradient> {
        let read = crate::css_gradient::prop(text).ok()??;
        gradient(&read, &self.vars, self.color)
    }
}

/// What the cascade needs to know about a node.
pub struct NodeInfo<'a> {
    pub kind: NodeKind,
    pub classes: Vec<&'a str>,
    pub states: Vec<State>,
}

/// The props that hold widget states, and the states they stand for. `_active` is a
/// window title bar's while its window is the active one: `:focus` too, but without
/// the focus ring a widget with `_focus` gets.
const STATE_PROPS: [(&str, State); 6] = [
    ("_hover", State::Hover),
    ("pressed", State::Pressed),
    ("_focus", State::Focus),
    ("_active", State::Focus),
    ("disabled", State::Disabled),
    ("checked", State::Checked),
];

/// The prop by which an app has a node drawn as if in a state (`"hover"`), to
/// show what its style is there. It's styled so and nothing more: it isn't
/// hovered, pressed or focused, and gets no focus ring.
pub const FORCE_STATE: &str = "force_state";

/// Whether setting prop `key` can change a node's computed style: only what
/// [`NodeInfo::of`] reads can. Everything else a node's style depends on is its
/// kind, which never changes, its parent's style, and the sheets.
pub fn styles_with(key: &str) -> bool {
    key == "class" || key == FORCE_STATE || STATE_PROPS.iter().any(|(k, _)| *k == key)
}

impl<'a> NodeInfo<'a> {
    /// From a node's kind and props: its `class` prop, and the states the
    /// compositor keeps in props ([`STATE_PROPS`]) or the app forces ([`FORCE_STATE`]).
    pub fn of(kind: NodeKind, props: &'a protocol::Props) -> NodeInfo<'a> {
        let flag = |k: &str| props.get(k).and_then(Value::as_bool) == Some(true);
        let classes = props
            .get("class")
            .and_then(Value::as_str)
            .map(|c| c.split_whitespace().collect())
            .unwrap_or_default();
        let mut states = Vec::new();
        for (key, state) in STATE_PROPS {
            if flag(key) {
                states.push(state);
            }
        }
        let forced = props.get(FORCE_STATE).and_then(Value::as_str).and_then(State::named);
        states.extend(forced.filter(|s| !states.contains(s)));
        NodeInfo { kind, classes, states }
    }
}

/// The sheets in force for part of the scene, and their variables.
#[derive(Debug, Clone)]
pub struct Scope {
    /// The system sheet, then the app's.
    sheets: Vec<Arc<Sheet>>,
    dark: bool,
    pub vars: Arc<Vars>,
    icons: Arc<Icons>,
    /// The sizes its sheets give scrollbars ([`Scope::scrollbar`]), worked out
    /// the first time they're asked for: a scope is made again when its
    /// sheets or theme change.
    scrollbar: Arc<std::sync::OnceLock<Scrollbar>>,
}

/// What a scope's `.scrollbar` and `.scrollbar-wide` parts say: their
/// heights (a thumb's thickness, and while hovered or dragged) and radius.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Scrollbar {
    pub thick: Option<f32>,
    pub wide: Option<f32>,
    pub radius: Option<f32>,
}

impl Scope {
    /// The sizes this scope's sheets give a scrollbar thumb. Its parts' sizes
    /// aren't inherited, so they're the same everywhere in the scope, and
    /// worked out once.
    pub fn scrollbar(&self) -> Scrollbar {
        *self.scrollbar.get_or_init(|| {
            let root = self.root(None);
            let part = |class: &str| {
                self.compute(
                    &root,
                    &NodeInfo { kind: NodeKind::Rect, classes: vec![class], states: Vec::new() },
                )
            };
            let (bar, wide) = (part("scrollbar"), part("scrollbar-wide"));
            Scrollbar { thick: bar.height, wide: wide.height, radius: wide.radius.or(bar.radius) }
        })
    }

    /// The system sheet alone, light or dark.
    pub fn system(sheet: Arc<Sheet>, dark: bool) -> Scope {
        Scope::of(&[sheet], dark)
    }

    /// This scope with an app's sheet added, for the inside of its windows.
    pub fn with_app(&self, app: Arc<Sheet>) -> Scope {
        let mut sheets = self.sheets.clone();
        sheets.push(app);
        Scope::of(&sheets, self.dark)
    }

    fn of(sheets: &[Arc<Sheet>], dark: bool) -> Scope {
        // Length variables hold across sheets, as in CSS: the system sheet's
        // in the app's rules, and the app's (a tighter `--control-pad-x`, say)
        // in the system sheet's. So each is parsed with those of them all.
        let lengths = collect_lengths(sheets, dark);
        let sheets: Vec<Arc<Sheet>> = sheets.iter().map(|s| s.with_lengths(&lengths)).collect();
        let vars = Arc::new(collect_vars(&sheets, dark));
        let icons = Arc::new(collect_icons(&sheets, dark));
        Scope { sheets, dark, vars, icons, scrollbar: Default::default() }
    }

    fn rules(&self) -> impl Iterator<Item = (usize, usize, &Rule)> {
        self.sheets.iter().enumerate().flat_map(move |(origin, s)| {
            s.rules
                .iter()
                .enumerate()
                .filter(move |(_, r)| r.theme.applies(self.dark))
                .map(move |(i, r)| (origin, i, r))
        })
    }

    /// The style at the top of this scope: inherited from `parent` (if any), with
    /// the `:root` rules' colour and font applied.
    pub fn root(&self, parent: Option<&Style>) -> Style {
        let mut style = match parent {
            Some(p) => Style { vars: self.vars.clone(), icons: self.icons.clone(), ..inherit(p) },
            None => Style {
                vars: self.vars.clone(),
                icons: self.icons.clone(),
                color: Rgba::BLACK,
                accent: self.vars.get("accent").copied().unwrap_or(Rgba::BLACK),
                font: Font::default(),
                background: None,
                background_image: None,
                background_top: None,
                border_gradient: None,
                border: None,
                caret: None,
                selection: None,
                placeholder: None,
                border_width: None,
                border_sides: None,
                radius: None,
                corners: [None; 4],
                padding: [None; 4],
                height: None,
                outline_width: None,
                outline_offset: None,
                outline_color: None,
                shadow: None,
                text_shadow: None,
                text_outline: None,
                on_selection: false,
                gap: None,
                background_grain: None,
                background_clip_text: None,
                transition: None,
            },
        };
        // Every sheet's :root, with this scope's variables: at the top of an app's
        // window the system's `accent-color: var(--accent)` picks up the app's own
        // --accent, and then the app's :root rules apply.
        let mut late = Late::default();
        for (_, _, rule) in self.rules() {
            if rule.selectors.iter().all(|s| s.root) {
                apply(&mut style, &rule.decls, &self.vars, &mut late);
            }
        }
        late.finish(&mut style);
        style
    }

    /// The style of a node below `parent` in this scope.
    pub fn compute(&self, parent: &Style, node: &NodeInfo) -> Style {
        let mut matched: Vec<(u32, usize, usize, &Rule)> = Vec::new();
        for (origin, order, rule) in self.rules() {
            if let Some(spec) =
                rule.selectors.iter().filter(|s| s.matches(node)).map(Selector::specificity).max()
            {
                matched.push((spec, origin, order, rule));
            }
        }
        // As on the web: the app's sheet over the system's whatever their
        // specificity, then the more specific rule, then the later one.
        matched.sort_by_key(|&(spec, origin, order, _)| (origin, spec, order));
        let mut style = inherit(parent);
        // Whether its `color` is one of the theme's, and from a `:selected` rule.
        let (mut themed, mut selected) = (false, false);
        let mut late = Late::default();
        for (_, _, _, rule) in matched {
            apply(&mut style, &rule.decls, &self.vars, &mut late);
            for decl in rule.decls.iter() {
                if let Decl::Color(Prop::Color, c) = decl {
                    themed = matches!(c, ColorRef::Var(name, _) if SURFACE_INKS.contains(&name.as_str()));
                    selected |=
                        rule.selectors.iter().any(|s| s.state == Some(State::Selected) && s.matches(node));
                }
            }
            // A press fades only where a `:pressed` rule asks for a transition.
            if rule.decls.iter().any(|d| matches!(d, Decl::Transition(_)))
                && let Some(t) = style.transition.as_mut()
            {
                let pressed =
                    rule.selectors.iter().any(|s| s.state == Some(State::Pressed) && s.matches(node));
                Arc::make_mut(t).on_press = pressed;
            }
        }
        late.finish(&mut style);
        // What has a background of its own isn't on the selection's.
        let covered = style.background.is_some_and(|b| b.0[3] > 0) || style.background_image.is_some();
        style.on_selection = selected || (parent.on_selection && !covered);
        if themed && !selected && style.on_selection {
            style.color = parent.color;
        }
        // The gap goes with the font the widget's label is shaped in, and like
        // `gap` itself isn't inherited.
        style.font.icon_gap = style.gap;
        style
    }
}

/// A child's starting style: the inherited properties, nothing else.
fn inherit(parent: &Style) -> Style {
    Style {
        vars: parent.vars.clone(),
        icons: parent.icons.clone(),
        color: parent.color,
        accent: parent.accent,
        font: parent.font.clone(),
        background: None,
        background_image: None,
        background_top: None,
        border_gradient: None,
        border: None,
        caret: None,
        selection: None,
        placeholder: None,
        border_width: None,
        border_sides: None,
        radius: None,
        corners: [None; 4],
        padding: [None; 4],
        height: None,
        outline_width: None,
        outline_offset: None,
        outline_color: None,
        shadow: None,
        text_shadow: parent.text_shadow,
        text_outline: parent.text_outline,
        on_selection: parent.on_selection,
        gap: None,
        background_grain: None,
        background_clip_text: None,
        transition: None,
    }
}

/// What the cascade can only settle once every rule has applied: which colours
/// are `currentcolor` (the node's final `color`, whichever rule set it),
/// whether a `border-style` of `none` hides the border, and the background
/// image, whose stops may be `currentcolor` too.
#[derive(Default)]
struct Late {
    current: Vec<Prop>,
    no_border: bool,
    /// The last `background-image` a rule set, if any did.
    image: Option<Option<GradientRef>>,
    /// The last gradient over it a rule set, if any did.
    top: Option<Option<GradientRef>>,
    /// The last `border-image-source`, `border-image-slice` and `border-box`
    /// background layer rules set, if any did.
    border_source: Option<Option<GradientRef>>,
    border_slice: Option<Length>,
    border_layer: Option<Option<GradientRef>>,
}

impl Late {
    /// Settle `style`: each `currentcolor` takes its `color`, and a hidden
    /// border's width is 0.
    fn finish(self, style: &mut Style) {
        let c = style.color;
        for prop in self.current {
            match prop {
                Prop::Background => style.background = Some(c),
                Prop::BorderColor => style.border = Some(c),
                Prop::AccentColor => style.accent = c,
                Prop::CaretColor => style.caret = Some(c),
                Prop::SelectionColor => style.selection = Some(c),
                Prop::PlaceholderColor => style.placeholder = Some(c),
                Prop::OutlineColor => style.outline_color = Some(c),
                _ => {}
            }
        }
        if self.no_border {
            style.border_width = Some(0.0);
            style.border_sides = None;
        }
        if let Some(image) = self.image {
            style.background_image = image.and_then(|g| gradient(&g, &style.vars, c)).map(Arc::new);
        }
        if let Some(top) = self.top {
            style.background_top = top.and_then(|g| gradient(&g, &style.vars, c)).map(Arc::new);
        }
        // A border image is drawn over the background, so it's the one shown.
        let resolve = |g: Option<GradientRef>| g.and_then(|g| gradient(&g, &style.vars, c));
        let image = resolve(self.border_source.flatten()).map(|gradient| BorderGradient {
            gradient,
            mode: BorderMode::Image { slice: self.border_slice.unwrap_or(Length::fraction(1.0)) },
        });
        let border = style.border.unwrap_or(Rgba::TRANSPARENT);
        let layer = resolve(self.border_layer.flatten())
            .map(|g| BorderGradient { gradient: g.under(border), mode: BorderMode::Layered });
        style.border_gradient = image.or(layer).map(Arc::new);
    }
}

/// A gradient's colours looked up in `vars`, `currentcolor` being `current`.
/// One that names a variable that isn't set, with no fallback, makes it none,
/// as an invalid value does in CSS.
fn gradient(g: &GradientRef, vars: &Vars, current: Rgba) -> Option<Gradient> {
    let stops: Option<Vec<ColorStop>> = g
        .stops
        .iter()
        .map(|s| {
            let color = match resolve(&s.color, vars)? {
                Paint::Value(c) => c,
                Paint::Current => current,
            };
            Some(ColorStop { color, at: s.at, hint: s.hint })
        })
        .collect();
    Gradient::from_stops(&stops?, g.shape).map(|r| r.with_repeating(g.repeating).with_space(g.space))
}

fn apply(style: &mut Style, decls: &[Decl], vars: &Vars, late: &mut Late) {
    for d in decls {
        match d {
            Decl::Color(prop, c) => {
                // A later rule's colour replaces an earlier `currentcolor`.
                late.current.retain(|p| p != prop);
                let c = match resolve(c, vars) {
                    Some(Paint::Value(c)) => c,
                    // `color: currentcolor` is the inherited colour: nothing to do.
                    Some(Paint::Current) => {
                        if *prop != Prop::Color {
                            late.current.push(*prop);
                        }
                        continue;
                    }
                    None => continue,
                };
                match prop {
                    Prop::Color => style.color = c,
                    Prop::Background => style.background = Some(c),
                    Prop::BorderColor => style.border = Some(c),
                    Prop::AccentColor => style.accent = c,
                    Prop::CaretColor => style.caret = Some(c),
                    Prop::SelectionColor => style.selection = Some(c),
                    Prop::PlaceholderColor => style.placeholder = Some(c),
                    Prop::OutlineColor => style.outline_color = Some(c),
                    _ => {}
                }
            }
            Decl::Families(f) => style.font.families = f.clone(),
            Decl::Size(s) => style.font.size = *s,
            Decl::Weight(w) => style.font.weight = *w,
            Decl::Italic(i) => style.font.italic = *i,
            Decl::BorderWidth(w) => {
                style.border_width = Some(*w);
                style.border_sides = None;
            }
            Decl::BorderSide(side, w) => {
                let all = style.border_width.unwrap_or(0.0);
                style.border_sides.get_or_insert([all; 4])[*side] = *w;
            }
            Decl::Radius(r) => {
                style.radius = Some(*r);
                style.corners = [None; 4];
            }
            Decl::Corners(c) => {
                style.radius = Some(c.iter().copied().fold(0.0, f32::max));
                style.corners = c.map(Some);
            }
            Decl::Corner(i, r) => style.corners[*i] = Some(*r),
            Decl::Padding(side, n) => style.padding[*side] = Some(*n),
            Decl::Height(h) => style.height = Some(*h),
            Decl::OutlineWidth(w) => style.outline_width = Some(*w),
            Decl::OutlineOffset(o) => style.outline_offset = Some(*o),
            Decl::Shadow(None) => style.shadow = None,
            // Each colour as it is here; `currentcolor` the colour so far. A
            // colour that doesn't resolve drops the whole declaration.
            Decl::Shadow(Some(list)) => {
                if let Some(l) = resolve_shadows(list, vars, style.color) {
                    style.shadow = Some(l);
                }
            }
            Decl::TextShadow(None) => style.text_shadow = None,
            Decl::TextShadow(Some(list)) => {
                if let Some(l) = resolve_shadows(list, vars, style.color) {
                    style.text_shadow = Some(l);
                }
            }
            Decl::TextOutline(None) => style.text_outline = None,
            Decl::TextOutline(Some(list)) => {
                if let Some(l) = resolve_shadows(list, vars, style.color) {
                    style.text_outline = Some(l);
                }
            }
            Decl::Gap(g) => style.gap = Some(*g),
            Decl::Grain(g) => style.background_grain = Some(*g),
            Decl::ClipText(on) => style.background_clip_text = Some(*on),
            Decl::BorderStyle(drawn) => late.no_border = !drawn,
            Decl::Image(image) => late.image = Some(image.clone()),
            Decl::TopImage(top) => late.top = Some(top.clone()),
            Decl::BorderSource(g) => late.border_source = Some(g.clone()),
            Decl::BorderSlice(s) => late.border_slice = Some(*s),
            Decl::BorderLayer(g) => late.border_layer = Some(g.clone()),
            Decl::Transition(set) => {
                let t = style.transition.get_or_insert_with(Default::default);
                set.apply(Arc::make_mut(t));
            }
        }
    }
}

/// A colour, its variables looked up in `vars`, falling back where one is unset.
fn resolve(c: &ColorRef, vars: &Vars) -> Option<Paint> {
    match c {
        ColorRef::Value(v) => Some(Paint::Value(*v)),
        ColorRef::Current => Some(Paint::Current),
        ColorRef::Var(name, fallback) => vars
            .get(name)
            .map(|c| Paint::Value(*c))
            .or_else(|| fallback.as_deref().and_then(|f| resolve(f, vars))),
    }
}

/// A variable's colour as written, following variables that name others (and
/// their fallbacks) up to [`MAX_VAR_DEPTH`] steps.
fn resolve_raw(c: &ColorRef, raw: &HashMap<String, ColorRef>, depth: usize) -> Option<Rgba> {
    if depth > MAX_VAR_DEPTH {
        return None;
    }
    match c {
        ColorRef::Value(v) => Some(*v),
        // The parser keeps currentcolor out of variables.
        ColorRef::Current => None,
        ColorRef::Var(name, fallback) => raw
            .get(name)
            .and_then(|next| resolve_raw(next, raw, depth + 1))
            .or_else(|| fallback.as_deref().and_then(|f| resolve_raw(f, raw, depth + 1))),
    }
}

/// What of `items(sheet)` holds in a theme, the ones that win last: each
/// sheet's, then those of its blocks for the theme.
fn themed<'a, T: 'a>(
    sheets: &'a [Arc<Sheet>],
    dark: bool,
    items: fn(&Sheet) -> &[T],
    theme: fn(&T) -> Theme,
) -> impl Iterator<Item = &'a T> {
    sheets.iter().flat_map(move |sheet| {
        [false, true].into_iter().flat_map(move |only| {
            items(sheet).iter().filter(move |t| (theme(t) != Theme::Any) == only && theme(t).applies(dark))
        })
    })
}

/// The rules whose variables hold in a theme, the ones that win last.
fn var_rules(sheets: &[Arc<Sheet>], dark: bool) -> impl Iterator<Item = &Rule> {
    themed(sheets, dark, |s| &s.rules, |r| r.theme)
}

/// The length variables `sheets` set, in px, the winning one of each name.
fn collect_lengths(sheets: &[Arc<Sheet>], dark: bool) -> Lengths {
    settle(themed(sheets, dark, |s| &s.lengths, |l| l.theme))
}

/// The icon variables `sheets` set, the last of each name.
fn collect_icons(sheets: &[Arc<Sheet>], dark: bool) -> Icons {
    var_rules(sheets, dark).flat_map(|r| r.icons.iter().cloned()).collect()
}

/// Every variable the sheets set, later sheets (and `@dark` or `@light`, in its
/// theme) winning,
/// with variables that name other variables followed (up to a few steps), and
/// their fallbacks where those aren't set.
fn collect_vars(sheets: &[Arc<Sheet>], dark: bool) -> Vars {
    let raw: HashMap<String, ColorRef> =
        var_rules(sheets, dark).flat_map(|r| r.vars.iter().cloned()).collect();
    raw.iter().filter_map(|(name, value)| Some((name.clone(), resolve_raw(value, &raw, 0)?))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn props(v: Value) -> protocol::Props {
        v.as_object().unwrap().clone()
    }

    fn style_of(scope: &Scope, kind: NodeKind, p: Value) -> Style {
        let p = props(p);
        scope.compute(&scope.root(None), &NodeInfo::of(kind, &p))
    }

    fn hex(s: &str) -> Rgba {
        Rgba::parse(s).unwrap()
    }

    #[test]
    fn icon_variables_name_icons_and_an_unknown_one_leaves_the_one_before() {
        let icon = |name: &str| crate::fonts::icon(name).unwrap();
        let system = Scope::system(Arc::new(Sheet::system()), false);
        let shown = |scope: &Scope| {
            let style = style_of(scope, NodeKind::Button, json!({"class": "disclosure"}));
            let of = |name: &str| crate::draw::icon_of(&props(json!({"icon": name})), &style);
            (of("$disclosure-icon").unwrap(), of("$disclosure-icon-open").unwrap())
        };
        assert_eq!(shown(&system), (icon("chevron-right"), icon("chevron-down")), "the built-in ones");
        // An app's sheet, with one of them for the dark theme only.
        let css = ":root { --disclosure-icon: plus /* not a chevron */; } @dark { :root { --disclosure-icon-open: minus; } }";
        let app = Arc::new(Sheet::parse(css).strict().unwrap());
        assert_eq!(shown(&system.with_app(app.clone())), (icon("plus"), icon("chevron-down")));
        let dark = Scope::system(Arc::new(Sheet::system()), true);
        assert_eq!(shown(&dark.with_app(app)), (icon("plus"), icon("minus")));
        // No such icon (nor is a colour or a size one): a mistake, left out, so the
        // one before it stands.
        for bad in ["no-such-icon", "red", "4px", "var(--accent)"] {
            let parsed = Sheet::parse(&format!(":root {{ --disclosure-icon: {bad}; --accent: #ff0000 }}"));
            assert_eq!(parsed.errors.len(), 1, "{bad}");
            assert!(parsed.errors[0].message.contains("no icon"), "{:?}", parsed.errors);
            let scope = system.with_app(Arc::new(parsed.sheet));
            assert_eq!(shown(&scope).0, icon("chevron-right"), "{bad}");
            assert_eq!(scope.vars["accent"], hex("#ff0000"), "what's after it still applies");
        }
        // Other variables aren't icons, and a prop can't name just any variable.
        assert!(Sheet::parse(":root { --other: plus }").strict().is_err());
        let style = style_of(&system, NodeKind::Button, json!({}));
        assert_eq!(crate::draw::icon_of(&props(json!({"icon": "$accent"})), &style), None);
    }

    #[test]
    fn transitions_cascade_per_state_and_arent_inherited() {
        use crate::anim::{Ease, StyleColor};
        use std::time::Duration;
        let css = "button { transition: background-color 400ms linear } \
                   button:hover { transition-duration: 200ms } \
                   .soft:pressed { transition: all 300ms ease-in } \
                   vstack { transition: color 1s }";
        let s = Scope::system(Arc::new(Sheet::parse(css).strict().unwrap()), false);
        let fade = |p: Value, c| {
            let t = style_of(&s, NodeKind::Button, p).transition.expect("a transition");
            (t.fade(c), t.on_press)
        };
        let ms = Duration::from_millis;
        assert_eq!(fade(json!({}), StyleColor::Background), (Some((ms(400), Ease::Linear)), false));
        assert_eq!(fade(json!({}), StyleColor::Color), (None, false), "a colour it doesn't name snaps");
        // The longhand changes only the duration.
        assert_eq!(fade(json!({"_hover": true}), StyleColor::Background).0, Some((ms(200), Ease::Linear)));
        // A press fades only where a :pressed rule set the transition.
        assert!(!fade(json!({"_hover": true, "pressed": true}), StyleColor::Background).1);
        let soft = fade(json!({"class": "soft", "pressed": true}), StyleColor::Color);
        assert_eq!(soft, (Some((ms(300), Ease::In)), true));
        // Not inherited: a button in a stack with one has none of its own.
        let stack = style_of(&s, NodeKind::Vstack, json!({}));
        let label = s.compute(&stack, &NodeInfo::of(NodeKind::Label, &props(json!({}))));
        assert!(stack.transition.is_some() && label.transition.is_none());
        // Where no rule sets one, there's none: the compositor's own fade.
        let plain = Scope::system(Arc::new(Sheet::system()), false);
        assert!(style_of(&plain, NodeKind::Button, json!({"_hover": true})).transition.is_none());
    }

    #[test]
    fn a_sides_border_sets_that_side_and_the_whole_border_resets_them() {
        let sheet = |css: &str| Arc::new(Sheet::parse(css).strict().unwrap());
        let s = Scope::system(
            sheet(
                "rect { border-width: 1px } .top { border-top: 3px solid #ff0000 } \
                 .none { border-bottom: none } .all { border: 2px solid } .w { border-right-width: thick }",
            ),
            false,
        );
        let of = |class: &str| style_of(&s, NodeKind::Rect, json!({"class": class}));
        let top = of("top");
        assert_eq!(top.border_sides, Some([3.0, 1.0, 1.0, 1.0]), "the others as border-width says");
        assert_eq!(top.border, crate::css_color::parse("#ff0000"), "its colour is the border's");
        assert_eq!(of("none").border_sides, Some([1.0, 1.0, 0.0, 1.0]));
        assert_eq!(of("w").border_sides, Some([1.0, 5.0, 1.0, 1.0]));
        assert_eq!(of("all").border_sides, None);
        let child = s.compute(&top, &NodeInfo::of(NodeKind::Label, &props(json!({}))));
        assert_eq!(child.border_sides, None, "not inherited");
        assert!(Sheet::parse("rect { border-top: wide }").strict().is_err());
    }

    #[test]
    fn text_shadow_and_text_outline_are_lists_inherited_that_a_state_may_set() {
        let sheet = |css: &str| Sheet::parse(css).strict();
        let s = Scope::system(
            Arc::new(
                sheet(
                    ".glow { color: #112233; text-shadow: 0 0 8px 2px #ffcc00, 1px 1px; text-outline: 2px #000, #fff 3px }
                     .glow:hover { text-shadow: none; text-outline: none }
                     .plain { text-shadow: none }",
                )
                .unwrap(),
            ),
            false,
        );
        let of = |p: Value| style_of(&s, NodeKind::Label, p);
        let glow = of(json!({"class": "glow"}));
        let shadows = glow.text_shadow.unwrap();
        let [first, second] = shadows.as_slice() else { panic!("{shadows:?}") };
        assert_eq!(
            (first.blur, first.spread, first.color),
            (8.0, 2.0, crate::css_color::parse("#ffcc00").unwrap())
        );
        assert_eq!((second.dx, second.blur), (1.0, 0.0));
        assert_eq!(second.color, crate::css_color::parse("#112233").unwrap(), "currentcolor without one");
        // Outlines innermost first, each a shadow spread by its width, the width
        // and colour either way round.
        let bands: Vec<_> =
            glow.text_outline.unwrap().as_slice().iter().map(|o| (o.spread, o.color.0[0])).collect();
        assert_eq!(bands, [(2.0, 0), (3.0, 255)]);
        // Inherited, as CSS's text-shadow is, and a state may set them.
        let child = s.compute(&glow, &NodeInfo::of(NodeKind::Label, &props(json!({}))));
        assert_eq!((child.text_shadow, child.text_outline), (glow.text_shadow, glow.text_outline));
        let hover = of(json!({"class": "glow", "_hover": true}));
        assert_eq!((hover.text_shadow, hover.text_outline), (None, None));
        assert_eq!(
            s.compute(&glow, &NodeInfo::of(NodeKind::Label, &props(json!({"class": "plain"})))).text_shadow,
            None
        );
        for bad in [
            "a { text-shadow: inset 1px 1px red }",
            "a { text-shadow: 1px red }",
            "a { text-outline: red }",
            "a { text-outline: 0 red }",
            "a { text-outline: 2px 3px red }",
            "a { text-outline: 1px red, 1px red, 1px red, 1px red, 1px red }",
        ] {
            assert!(sheet(&bad.replace("a {", "label {")).is_err(), "{bad}");
        }
    }

    /// Every place a sheet takes a colour reads the CSS Color 4 formats, spaces,
    /// slashes and all, just as it reads the same colour in hex.
    #[test]
    fn every_colour_position_takes_the_modern_formats() {
        let places = [
            "color: C",
            "background: C",
            "background-color: C",
            "border: 2px solid C",
            "border-color: C",
            "border-top: 3px solid C",
            "outline: 2px solid C",
            "outline-color: C",
            "accent-color: C",
            "caret-color: C",
            "selection-color: C",
            "placeholder-color: C",
            "box-shadow: 0 1px 2px C, inset 0 1px C",
            "text-shadow: 0 1px 2px C",
            "text-outline: 1px C",
            "background: linear-gradient(to right, C 10%, #ffffff)",
            "background-image: radial-gradient(C, #ffffff 80%)",
            "border-image: linear-gradient(C, #ffffff) 1",
            "color: var(--mine)",
            "color: var(--missing, C)",
        ];
        let formats = [
            "hsl(210 50% 40% / 50%)",
            "hwb(210 20% 40% / 50%)",
            "lab(42% -4 -34 / 50%)",
            "lch(42% 34 263 / 50%)",
            "oklab(0.5 -0.04 -0.1 / 50%)",
            "oklch(0.5 0.1 250 / 50%)",
            "color(display-p3 0.25 0.4 0.58 / 50%)",
        ];
        let look = |place: &str, c: &str| {
            let css = format!(":root {{ --mine: {c} }} button {{ {} }}", place.replace('C', c));
            let sheet = Sheet::parse(&css).strict().unwrap_or_else(|e| panic!("{css}: {e:?}"));
            let s = Scope::system(Arc::new(sheet), false);
            format!("{:?}", style_of(&s, NodeKind::Button, json!({})))
        };
        for c in formats {
            let Rgba([r, g, b, a]) = crate::css_color::parse(c).unwrap();
            let hex = format!("#{r:02x}{g:02x}{b:02x}{a:02x}");
            for place in places {
                assert_eq!(look(place, c), look(place, &hex), "{place} with {c}");
                assert_ne!(look(place, c), look(place, "#010203"), "{place} shows its colour");
            }
        }
    }

    #[test]
    fn box_shadow_parses_its_offset_blur_spread_and_colour() {
        let sheet = |css: &str| Sheet::parse(css).strict();
        let s = Scope::system(
            Arc::new(
                sheet("button { color: #112233; box-shadow: 1px 2px } .soft { box-shadow: 0 4px 12px -2px rgb(0 0 0 / 50%) } .off { box-shadow: none }")
                    .unwrap(),
            ),
            false,
        );
        let of = |class: &str| style_of(&s, NodeKind::Button, json!({"class": class}));
        let first = |class: &str| of(class).shadow.unwrap().as_slice()[0];
        let plain = first("");
        assert_eq!((plain.dx, plain.dy, plain.blur, plain.spread, plain.inset), (1.0, 2.0, 0.0, 0.0, false));
        assert_eq!(plain.color, crate::css_color::parse("#112233").unwrap(), "currentcolor without one");
        let soft = first("soft");
        assert_eq!((soft.dy, soft.blur, soft.spread, soft.color.0[3]), (4.0, 12.0, -2.0, 128));
        assert_eq!(of("off").shadow, None);
        let child = s.compute(&of("soft"), &NodeInfo::of(NodeKind::Label, &props(json!({}))));
        assert_eq!(child.shadow, None, "not inherited");
        for bad in [
            "a { box-shadow: 1px }",
            "a { box-shadow: 1px 1px -3px red }",
            "a { box-shadow: 1px 1px red, }",
            "a { box-shadow: inset inset 1px 1px red }",
            "a { box-shadow: 1px 1px red, 1px 1px red, 1px 1px red, 1px 1px red, 1px 1px red }",
        ] {
            assert!(sheet(&bad.replace("a {", "button {")).is_err(), "{bad}");
        }
    }

    #[test]
    fn box_shadow_lists_up_to_four_inset_anywhere_first_on_top() {
        let css = ".two { box-shadow: 0 0 0 2px #3b82f6, 0 0 12px 4px rgba(59, 130, 246, 0.5) }
                   .pressed { box-shadow: inset 0 2px 4px #0004 }
                   .mixed { box-shadow: 0 1px 2px #0003, 0 2px 3px red inset, inset 1px 1px blue, 4px 4px 0 green }";
        let s = Scope::system(Arc::new(Sheet::parse(css).strict().unwrap()), false);
        let of = |class: &str| style_of(&s, NodeKind::Button, json!({"class": class})).shadow.unwrap();
        let two = of("two");
        let [ring, glow] = two.as_slice() else { panic!("{two:?}") };
        assert_eq!((ring.spread, ring.blur, glow.spread, glow.blur), (2.0, 0.0, 4.0, 12.0));
        assert_eq!(glow.color.0[3], 128, "rgba()'s commas aren't the list's");
        let pressed = of("pressed").as_slice()[0];
        assert!(pressed.inset);
        assert_eq!((pressed.dx, pressed.dy, pressed.blur, pressed.color.0[3]), (0.0, 2.0, 4.0, 0x44));
        let mixed = of("mixed");
        let insets: Vec<bool> = mixed.as_slice().iter().map(|s| s.inset).collect();
        assert_eq!(insets, [false, true, true, false]);
    }

    #[test]
    fn an_apps_length_variables_hold_in_the_system_sheets_rules() {
        let system = ":root { --pad: 4px; --pad2: calc(var(--pad) * 2); --radius: 3px }
             button { padding: var(--pad) var(--pad2); border-radius: var(--radius) }";
        let s = Scope::system(Arc::new(Sheet::parse(system).strict().unwrap()), false);
        // A tight app: its --pad holds in the system's button rule, and in the
        // system's --pad2 worked out from it.
        let tight = s.with_app(Arc::new(Sheet::parse(":root { --pad: 1px }").strict().unwrap()));
        let b = style_of(&tight, NodeKind::Button, json!({}));
        assert_eq!(b.padding, [Some(1.0), Some(2.0), Some(1.0), Some(2.0)]);
        assert_eq!(b.radius, Some(3.0), "what it doesn't set stays");
        assert_eq!(
            style_of(&s, NodeKind::Button, json!({})).padding[0],
            Some(4.0),
            "outside the app, as before"
        );
        // An app can use the system's lengths without setting them.
        let uses = Sheet::parse(".round { border-radius: calc(var(--radius) * 2) }").strict().unwrap();
        let app = s.with_app(Arc::new(uses));
        assert_eq!(style_of(&app, NodeKind::Button, json!({"class": "round"})).radius, Some(6.0));
        // System edits work the same way over the built-in sheet.
        let edited = Sheet::parse(system)
            .strict()
            .unwrap()
            .then(&Sheet::parse(":root { --radius: 8px }").strict().unwrap());
        let s = Scope::system(Arc::new(edited), false);
        assert_eq!(style_of(&s, NodeKind::Button, json!({})).radius, Some(8.0));
    }

    /// A button's height, and the space beside its label, in the light theme and
    /// in the dark one, with `system` as the system's sheet and `app` as an app's.
    fn button_sizes(system: &str, app: Option<&str>) -> [[Option<f32>; 2]; 2] {
        let parse = |css: &str| Arc::new(Sheet::parse(css).strict().unwrap());
        [false, true].map(|dark| {
            let scope = Scope::system(parse(system), dark);
            let scope = app.map_or(scope.clone(), |app| scope.with_app(parse(app)));
            let b = style_of(&scope, NodeKind::Button, json!({}));
            [b.height, b.padding[3]]
        })
    }

    #[test]
    fn a_length_set_for_one_theme_holds_only_in_it() {
        let system = |block: &str, h: u32| {
            format!(
                ":root {{ --h: 26px; --pad: calc(var(--h) / 2) }}
                 button {{ height: var(--h); padding-left: var(--pad) }}
                 {block} {{ :root {{ --h: {h}px }} }}"
            )
        };
        let both = |l: f32, d: f32| [l, d].map(|h| [Some(h), Some(h / 2.0)]);
        // Above where it's set too, and in variables worked out from it.
        for block in ["@dark", "@media (prefers-color-scheme: dark)"] {
            assert_eq!(button_sizes(&system(block, 40), None), both(26.0, 40.0), "{block}");
        }
        for block in ["@light", "@media (prefers-color-scheme: light)"] {
            assert_eq!(button_sizes(&system(block, 40), None), both(40.0, 26.0), "{block}");
        }
        // Wherever the blocks are, as with colours.
        let first = "@dark { :root { --h: 40px } } :root { --h: 26px } button { height: var(--h); padding-left: 1px }";
        assert_eq!(button_sizes(first, None).map(|s| s[0]), [Some(26.0), Some(40.0)]);
        // Set for one theme only: in the other, what uses it is left out.
        let alone = "button { height: 20px; height: var(--only); padding-left: var(--only, 3px) } @dark { :root { --only: 40px } }";
        assert_eq!(button_sizes(alone, None), [[Some(20.0), Some(3.0)], [Some(40.0), Some(40.0)]]);
    }

    #[test]
    fn an_apps_lengths_follow_the_theme_in_the_system_sheets_rules() {
        let system = ":root { --h: 26px } button { height: var(--h); padding-left: 1px } @dark { :root { --h: 30px } }";
        let heights = |app: &str| button_sizes(system, Some(app)).map(|s| s[0].unwrap());
        assert_eq!(heights("label { color: red }"), [26.0, 30.0], "the system's own");
        assert_eq!(heights("@dark { :root { --h: 40px } }"), [26.0, 40.0]);
        assert_eq!(heights("@media (prefers-color-scheme: dark) { :root { --h: 40px } }"), [26.0, 40.0]);
        assert_eq!(heights(":root { --h: 50px }"), [50.0, 50.0], "an app's beats the system's for the theme");
        // Edits are part of the system's sheet, so its @dark still beats them.
        let edited = |css: &str| {
            let parse = |css: &str| Sheet::parse(css).strict().unwrap();
            let sheet = Arc::new(parse(system).then(&parse(css)));
            [false, true].map(|dark| {
                style_of(&Scope::system(sheet.clone(), dark), NodeKind::Button, json!({})).height.unwrap()
            })
        };
        assert_eq!(edited("@dark { :root { --h: 40px } }"), [26.0, 40.0]);
        assert_eq!(edited(":root { --h: 50px }"), [50.0, 30.0]);
    }

    #[test]
    fn a_length_may_be_used_above_where_its_set_but_not_in_itself() {
        let css = "button { height: var(--b); padding-left: var(--a) } :root { --b: calc(var(--a) * 2); --a: 1px; --a: 4px }";
        assert_eq!(button_sizes(css, None)[0], [Some(8.0), Some(4.0)], "and the last one wins");
        // One that names itself is a mistake, so the system's stands.
        let parsed = Sheet::parse(":root { --control-pad-y: calc(var(--control-pad-y) * 2) }");
        assert_eq!(parsed.errors.len(), 1, "{:?}", parsed.errors);
        let app = Scope::system(Arc::new(Sheet::system()), false).with_app(Arc::new(parsed.sheet));
        assert_eq!(style_of(&app, NodeKind::Button, json!({})).padding[0], Some(4.5));
        // Variables that name each other many times over don't grow.
        let many = |n: usize| vec![format!("var(--v{n})"); 200].join(" + ");
        let vars: String = (0..8).map(|n| format!("--v{n}: calc({}); ", many(n + 1))).collect();
        Sheet::parse(&format!(":root {{ {vars} --v8: 1px }}"));
    }

    /// A scope parses its sheets again only for lengths they weren't parsed with.
    #[test]
    fn a_sheet_is_parsed_again_only_for_other_lengths() {
        let system = Arc::new(Sheet::system());
        let scope = Scope::system(system.clone(), true);
        assert!(Arc::ptr_eq(&scope.sheets[0], &system));
        let app = scope.with_app(Arc::new(Sheet::parse(".a { color: red }").sheet));
        assert!(Arc::ptr_eq(&app.sheets[0], &system));
        let roomy = scope.with_app(Arc::new(Sheet::parse(":root { --control-pad-y: 8px }").sheet));
        assert!(!Arc::ptr_eq(&roomy.sheets[0], &system));
    }

    #[test]
    fn an_app_sheet_may_use_the_built_in_length_variables() {
        // No mistakes reported to the app for a variable only the system sets.
        let parsed = Sheet::parse("button { padding: var(--control-pad-y) var(--control-pad-x) }");
        assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
        let s = Scope::system(Arc::new(Sheet::system()), false)
            .with_app(Arc::new(Sheet::parse(":root { --control-pad-x: 2px }").strict().unwrap()));
        assert_eq!(style_of(&s, NodeKind::Button, json!({})).padding[1], Some(2.0), "a tight app's buttons");
    }

    #[test]
    fn lengths_come_from_variables_rem_and_calc() {
        let css = ":root { --pad: 0.25rem; --pad2: calc(var(--pad) * 2); --radius: 3px; --line: #555555 }
             button { padding: var(--pad) var(--pad2); border-radius: var(--radius); border: 1px solid var(--line);
                      height: calc(2rem - 6px); gap: calc((1px + 2px) * 2) }
             .wide { padding-left: var(--missing, 9px) }";
        let s = Scope::system(Arc::new(Sheet::parse(css).strict().unwrap()), false);
        let b = style_of(&s, NodeKind::Button, json!({}));
        assert_eq!(
            b.padding,
            [Some(4.0), Some(8.0), Some(4.0), Some(8.0)],
            "0.25rem is 4px, and twice it 8px"
        );
        assert_eq!((b.radius, b.height, b.gap), (Some(3.0), Some(26.0), Some(6.0)));
        assert_eq!(b.border, crate::css_color::parse("#555555"), "colour variables work as before");
        assert_eq!(
            style_of(&s, NodeKind::Button, json!({"class": "wide"})).padding[3],
            Some(9.0),
            "a fallback"
        );
        for bad in [
            "button { height: calc(2px * 3px) }",
            "button { height: calc(4px / 0) }",
            "button { height: calc(1px + 2) }",
            "button { height: calc(1px + ) }",
            "button { height: calc(1px",
        ] {
            assert!(Sheet::parse(bad).strict().is_err(), "{bad}");
        }
    }

    #[test]
    fn border_radius_takes_a_size_for_each_corner() {
        let css = "button { border-radius: 4px 0 } .first { border-radius: 3px 0 0 3px }
            .last { border-radius: 3px; border-top-left-radius: 0; border-bottom-left-radius: 0 }
            .three { border-radius: 1px 2px 3px } .one { border-radius: 0; border-top-left-radius: 5px }
            .pill { border-radius: 999px 4px 0 999px }";
        let s = Scope::system(Arc::new(Sheet::parse(css).strict().unwrap()), false);
        let of = |class: &str| style_of(&s, NodeKind::Button, json!({"class": class}));
        let two = of("");
        assert_eq!(two.corners, [Some(4.0), Some(0.0), Some(4.0), Some(0.0)]);
        // Round corners that match are one radius and the square ones.
        let rect = Rect { x: 0.0, y: 0.0, w: 60.0, h: 24.0 };
        let one = |radius, square| Rounding { radius, square, corners: None };
        assert_eq!(two.rounding(0.0, 0.0, &rect), one(4.0, 0b1010));
        assert_eq!(of("first").rounding(0.0, 0.0, &rect), one(3.0, 0b0110));
        assert_eq!(of("last").radius, Some(3.0));
        assert_eq!(of("last").rounding(3.0, 0.0, &rect), one(3.0, 0b1001));
        assert_eq!(of("one").rounding(0.0, 0.0, &rect), one(5.0, 0b1110), "the rest have the box's 0");
        // Ones that differ are each their own, a square one square however far
        // out the shape is, and none past half the box.
        let three = of("three");
        assert_eq!(three.corners, [Some(1.0), Some(2.0), Some(3.0), Some(2.0)]);
        let each = |c: [f32; 4]| Some(Radii::new(c.map(|r| [r; 2])));
        let r = three.rounding(0.0, 0.0, &rect);
        assert_eq!((r.radius, r.corners), (3.0, each([1.0, 2.0, 3.0, 2.0])));
        assert_eq!(three.rounding(0.0, -2.0, &rect), one(1.0, 0b1011), "inside a 2px border");
        let pill = of("pill").rounding(0.0, 1.0, &rect);
        assert_eq!((pill.square, pill.corners), (0b0100, each([12.0, 5.0, 0.0, 12.0])));
        let child = s.compute(&of("first"), &NodeInfo::of(NodeKind::Label, &props(json!({}))));
        assert_eq!(child.corners, [None; 4], "not inherited");
        for bad in
            ["button { border-radius: 1px 2px 3px 4px 5px }", "button { border-top-left-radius: -1px }"]
        {
            assert!(Sheet::parse(bad).strict().is_err(), "{bad}");
        }
    }

    #[test]
    fn border_width_and_radius_parse_apply_and_dont_inherit() {
        let sheet = |css: &str| Arc::new(Sheet::parse(css).strict().unwrap());
        let s = Scope::system(
            sheet("button { border-width: 3px; border-radius: 0 } .round { border-radius: 99999 }"),
            false,
        );
        let b = style_of(&s, NodeKind::Button, json!({}));
        assert_eq!((b.border_width, b.radius), (Some(3.0), Some(0.0)));
        let round = style_of(&s, NodeKind::Button, json!({"class": "round"}));
        assert_eq!(round.radius, Some(MAX_RADIUS), "kept to the largest radius");
        let child = s.compute(&b, &NodeInfo::of(NodeKind::Label, &props(json!({}))));
        assert_eq!((child.border_width, child.radius), (None, None), "not inherited");
        for bad in ["button { border-width: -1px }", "button { border-radius: big }"] {
            assert!(Sheet::parse(bad).strict().unwrap_err().message.contains("a size in px"), "{bad}");
        }
        assert_eq!(
            style_of(
                &Scope::system(sheet("button { border-width: 40 }"), false),
                NodeKind::Button,
                json!({})
            )
            .border_width,
            Some(MAX_BORDER_WIDTH)
        );
    }

    #[test]
    fn padding_and_height_parse_apply_and_dont_inherit() {
        let sheet = |css: &str| Arc::new(Sheet::parse(css).strict().unwrap());
        let s = Scope::system(
            sheet(
                "button { padding: 3px 7px; height: 26px } .wide { padding-left: 20px } \
                 select { padding: 1 2 3 } menu { padding: 1px 2px 3px 4px; height: 999px }",
            ),
            false,
        );
        let b = style_of(&s, NodeKind::Button, json!({}));
        assert_eq!((b.padding, b.height), ([Some(3.0), Some(7.0), Some(3.0), Some(7.0)], Some(26.0)));
        let wide = style_of(&s, NodeKind::Button, json!({"class": "wide"}));
        assert_eq!(wide.padding, [Some(3.0), Some(7.0), Some(3.0), Some(20.0)], "a side over the shorthand");
        assert_eq!((wide.pad(3, 0.0), style_of(&s, NodeKind::Label, json!({})).pad(3, 5.0)), (20.0, 5.0));
        let select = style_of(&s, NodeKind::Select, json!({}));
        assert_eq!(select.padding, [Some(1.0), Some(2.0), Some(3.0), Some(2.0)], "three values, as CSS");
        let menu = style_of(&s, NodeKind::Menu, json!({}));
        assert_eq!(menu.padding, [Some(1.0), Some(2.0), Some(3.0), Some(4.0)]);
        assert_eq!(menu.height, Some(MAX_HEIGHT), "kept to the tallest");
        let child = s.compute(&b, &NodeInfo::of(NodeKind::Label, &props(json!({}))));
        assert_eq!((child.padding, child.height), ([None; 4], None), "not inherited");
        for (css, why) in [
            ("button { padding: -1px }", "one to four sizes"),
            ("button { padding: 1px 2px 3px 4px 5px }", "one to four sizes"),
            ("button { padding-left: wide }", "a size in px"),
            ("button { height: auto }", "a size in px"),
            ("button:hover { padding: 2px }", "a rule with a :state"),
            ("button:pressed { height: 30px }", "a rule with a :state"),
        ] {
            let errors = Sheet::parse(css).errors;
            assert!(errors.len() == 1 && errors[0].message.contains(why), "{css}: {errors:?}");
        }
    }

    /// The system sheet states the borders that used to be built in, so nothing
    /// looks different until a sheet changes them.
    #[test]
    fn the_system_sheet_gives_the_borders_that_were_built_in() {
        let s = Scope::system(Arc::new(Sheet::system()), false);
        let of = |kind, p: Value| {
            let st = style_of(&s, kind, p);
            (st.border_width, st.radius)
        };
        assert_eq!(of(NodeKind::Button, json!({})), (Some(1.0), Some(3.0)));
        assert_eq!(of(NodeKind::Select, json!({})), (Some(1.0), Some(3.0)));
        assert_eq!(of(NodeKind::Checkbox, json!({})), (Some(1.0), Some(3.0)));
        assert_eq!(of(NodeKind::TextField, json!({})), (Some(1.0), Some(3.0)));
        assert_eq!(of(NodeKind::TextField, json!({"_focus": true})), (Some(2.0), Some(3.0)));
        assert_eq!(of(NodeKind::Dialog, json!({})), (Some(1.0), Some(3.0)));
        assert_eq!(of(NodeKind::Rect, json!({"class": "window"})), (Some(1.0), Some(3.0)));
        assert_eq!(of(NodeKind::Rect, json!({"class": "titlebar"})).1, Some(2.0));
    }

    #[test]
    fn the_system_sheet_parses_and_sets_every_variable_in_both_themes() {
        let sheet = Arc::new(Sheet::system());
        let light = Scope::system(sheet.clone(), false);
        let dark = Scope::system(sheet, true);
        for name in [
            "desktop",
            "desktop-end",
            "surface",
            "text",
            "muted",
            "accent",
            "accent-text",
            "control",
            "focus",
            "selection",
            "found",
            "found-current",
        ] {
            assert!(light.vars.contains_key(name) && dark.vars.contains_key(name), "--{name}");
        }
        assert_ne!(light.vars["text"], dark.vars["text"]);
        assert_eq!(light.root(None).color, light.vars["text"]);
    }

    /// A primary button is the accent, a shade deeper hovered and deeper still
    /// pressed, in both themes, over the plain button rules.
    #[test]
    fn primary_buttons_shade_the_accent_when_hovered_and_pressed() {
        let sheet = Arc::new(Sheet::system());
        for dark in [false, true] {
            let s = Scope::system(sheet.clone(), dark);
            let bg = |p: Value| style_of(&s, NodeKind::Button, p).background;
            assert_eq!(bg(json!({"class": "primary"})), Some(s.vars["accent"]));
            assert_eq!(bg(json!({"class": "primary", "_hover": true})), Some(s.vars["accent-hover"]));
            assert_eq!(
                bg(json!({"class": "primary", "_hover": true, "pressed": true})),
                Some(s.vars["accent-pressed"])
            );
            assert_eq!(
                style_of(&s, NodeKind::Button, json!({"class": "primary"})).color,
                s.vars["accent-text"]
            );
            assert_ne!(s.vars["accent-hover"], s.vars["accent"], "dark: {dark}");
        }
    }

    #[test]
    fn origin_then_specificity_then_order_decide() {
        let system = Arc::new(
            Sheet::parse(
                ":root { --a: #111111; --b: #222222 }
                 button { background: var(--a) }
                 button:pressed { background: #333333 }
                 .big { color: #444444 }
                 label { color: #555555 } label { color: #666666 }",
            )
            .strict()
            .unwrap(),
        );
        let s = Scope::system(system.clone(), false);
        assert_eq!(style_of(&s, NodeKind::Button, json!({})).background, Some(hex("#111111")));
        assert_eq!(style_of(&s, NodeKind::Button, json!({"pressed": true})).background, Some(hex("#333333")));
        assert_eq!(style_of(&s, NodeKind::Label, json!({})).color, hex("#666666"), "the later rule");
        assert_eq!(
            style_of(&s, NodeKind::Label, json!({"class": "x big"})).color,
            hex("#444444"),
            "a class beats a kind"
        );
        // An app's rule beats the system's, and its variables replace the
        // system's inside its windows.
        let app =
            Arc::new(Sheet::parse(":root { --a: #aaaaaa } button { color: #bbbbbb }").strict().unwrap());
        let a = s.with_app(app);
        let b = style_of(&a, NodeKind::Button, json!({}));
        assert_eq!((b.background, b.color), (Some(hex("#aaaaaa")), hex("#bbbbbb")));
        // A system :root colour that names a variable follows the app's value.
        let system = Arc::new(
            Sheet::parse(":root { --accent: #0000ff; accent-color: var(--accent) }").strict().unwrap(),
        );
        let app = Arc::new(Sheet::parse(":root { --accent: #ff8800 }").strict().unwrap());
        let top = Scope::system(system, false);
        let inside = top.with_app(app).root(Some(&top.root(None)));
        assert_eq!((top.root(None).accent, inside.accent), (hex("#0000ff"), hex("#ff8800")));
        // ...even a more specific system rule, as on the web: an app that sets a
        // button's background sets its pressed one too, or it stays the same.
        let app = Arc::new(Sheet::parse("button { background: #cccccc }").strict().unwrap());
        let pressed = style_of(&s.with_app(app), NodeKind::Button, json!({"pressed": true}));
        assert_eq!(pressed.background, Some(hex("#cccccc")));
        // What the app doesn't set still comes from the system's rules.
        let app = Arc::new(Sheet::parse("button { color: #cccccc }").strict().unwrap());
        let pressed = style_of(&s.with_app(app), NodeKind::Button, json!({"pressed": true}));
        assert_eq!((pressed.background, pressed.color), (Some(hex("#333333")), hex("#cccccc")));
    }

    #[test]
    fn colour_and_fonts_inherit_but_backgrounds_dont() {
        let sheet = Arc::new(
            Sheet::parse(
                ":root { color: #101010; font-family: Inter, sans-serif; font-size: 15px }
                 .code { font-family: \"DejaVu Sans Mono\", monospace; background: #202020; font-weight: bold }
                 .note { font-style: italic }",
            )
            .strict().unwrap(),
        );
        let s = Scope::system(sheet, false);
        let root = s.root(None);
        assert_eq!((root.color, root.font.size), (hex("#101010"), 15.0));
        let p = props(json!({"class": "code"}));
        let code = s.compute(&root, &NodeInfo::of(NodeKind::Vstack, &p));
        assert_eq!(&*code.font.families, ["DejaVu Sans Mono", "monospace"]);
        assert_eq!((code.font.weight, code.background), (700, Some(hex("#202020"))));
        let child = s.compute(&code, &NodeInfo::of(NodeKind::Label, &protocol::Props::new()));
        assert_eq!(&*child.font.families, ["DejaVu Sans Mono", "monospace"], "fonts inherit");
        assert_eq!((child.color, child.background), (hex("#101010"), None), "backgrounds don't");
        let p = props(json!({"class": "note"}));
        assert!(s.compute(&child, &NodeInfo::of(NodeKind::Label, &p)).font.italic);
    }

    #[test]
    fn dark_rules_apply_only_in_the_dark_theme() {
        let sheet = Arc::new(
            Sheet::parse(":root { --t: #000000; color: var(--t) } @dark { :root { --t: #ffffff } label { color: #ff0000 } }").strict().unwrap(),
        );
        assert_eq!(
            style_of(&Scope::system(sheet.clone(), false), NodeKind::Label, json!({})).color,
            hex("#000000")
        );
        let dark = Scope::system(sheet, true);
        assert_eq!(dark.root(None).color, hex("#ffffff"));
        assert_eq!(style_of(&dark, NodeKind::Label, json!({})).color, hex("#ff0000"));
    }

    /// Light and dark side by side, as some web sheets write them: each block's
    /// rules and variables apply in its own theme only, and win over the plain
    /// ones wherever they sit in the sheet.
    #[test]
    fn light_rules_apply_only_in_the_light_theme() {
        for src in [
            "@light { :root { --t: #111111 } label { color: #ff0000 } }
             @dark { :root { --t: #eeeeee } }
             :root { --t: #888888; color: var(--t) }",
            "@media (prefers-color-scheme: light) { :root { --t: #111111 } label { color: #ff0000 } }
             @media (prefers-color-scheme: dark) { :root { --t: #eeeeee } }
             :root { --t: #888888; color: var(--t) }",
        ] {
            let sheet = Arc::new(Sheet::parse(src).strict().unwrap());
            let light = Scope::system(sheet.clone(), false);
            assert_eq!(light.root(None).color, hex("#111111"), "{src}");
            assert_eq!(style_of(&light, NodeKind::Label, json!({})).color, hex("#ff0000"));
            let dark = Scope::system(sheet, true);
            assert_eq!(dark.root(None).color, hex("#eeeeee"));
            assert_eq!(style_of(&dark, NodeKind::Label, json!({})).color, hex("#eeeeee"));
        }
        // An app's @light block over the system sheet, in each theme.
        let system = Arc::new(Sheet::parse(":root { --t: #000000; color: var(--t) }").strict().unwrap());
        let app = Arc::new(Sheet::parse("@light { :root { --t: #222222 } }").strict().unwrap());
        assert_eq!(
            Scope::system(system.clone(), false).with_app(app.clone()).root(None).color,
            hex("#222222")
        );
        assert_eq!(Scope::system(system, true).with_app(app).root(None).color, hex("#000000"));
    }

    #[test]
    fn colours_take_every_form_and_props_resolve_tokens() {
        let sheet = Arc::new(
            Sheet::parse(":root { --x: #abc; --y: var(--x); --z: #11223344 } label { color: var(--y); background: transparent }")
                .strict().unwrap(),
        );
        let s = Scope::system(sheet, false);
        let l = style_of(&s, NodeKind::Label, json!({}));
        assert_eq!((l.color, l.background), (hex("#aabbcc"), Some(Rgba::TRANSPARENT)));
        assert_eq!(l.resolve("$z"), Some(hex("#11223344")));
        assert_eq!(l.resolve("var(--x)"), Some(hex("#aabbcc")));
        assert_eq!(l.resolve("#010203"), Some(hex("#010203")));
        assert_eq!(l.resolve("$nope"), None);
    }

    /// The web's spellings mean the same as ours: `:active` is `:pressed`, and
    /// `@media (prefers-color-scheme: dark)` is `@dark`. (`background` isn't
    /// `background-color`: as in CSS, the shorthand also clears the image.)
    #[test]
    fn web_spellings_mean_the_same_as_ours() {
        let ours = Sheet::parse(
            ":root { --t: #000000 } button:pressed { background-color: #111111 } @dark { :root { --t: #ffffff } }",
        )
        .strict()
        .unwrap();
        let web = Sheet::parse(
            ":root { --t: #000000 }
             button:active { background-color: #111111 }
             @media ( prefers-color-scheme : dark ) { :root { --t: #ffffff } }",
        )
        .strict()
        .unwrap();
        assert_eq!(ours, web);
        let dark = Scope::system(Arc::new(web), true);
        assert_eq!(dark.vars["t"], hex("#ffffff"));
        assert_eq!(
            style_of(&dark, NodeKind::Button, json!({"pressed": true})).background,
            Some(hex("#111111"))
        );
    }

    /// `var(--name, fallback)` uses the fallback only when the variable isn't set,
    /// in rules, in variables, nested, and in a node's own colour props.
    #[test]
    fn var_fallbacks_apply_when_the_variable_is_unset() {
        let sheet = Arc::new(
            Sheet::parse(
                ":root { --set: #111111; --chain: var(--missing, var(--set)); --loop: var(--loop, #222222) }
                 label { color: var(--set, #ff0000); background: var(--missing, #333333) }
                 .nested { color: var(--missing, var(--also-missing, #444444)) }
                 .none { background: var(--missing) }",
            )
            .strict()
            .unwrap(),
        );
        let s = Scope::system(sheet, false);
        assert_eq!(s.vars["chain"], hex("#111111"), "a variable's fallback names another");
        assert_eq!(s.vars["loop"], hex("#222222"), "a loop ends in its fallback");
        let l = style_of(&s, NodeKind::Label, json!({}));
        assert_eq!((l.color, l.background), (hex("#111111"), Some(hex("#333333"))));
        assert_eq!(style_of(&s, NodeKind::Label, json!({"class": "nested"})).color, hex("#444444"));
        assert_eq!(style_of(&s, NodeKind::Button, json!({"class": "none"})).background, None);
        assert_eq!(l.resolve("var(--missing, #555555)"), Some(hex("#555555")));
        assert_eq!(l.resolve("var(--set, #555555)"), Some(hex("#111111")));
    }

    #[test]
    fn mistakes_are_reported_with_where_they_are() {
        let err = |src: &str| Sheet::parse(src).strict().unwrap_err();
        let e = err("button {\n  colour: red;\n}");
        assert_eq!((e.line, e.col), (2, 3));
        assert!(e.message.contains("no property \"colour\""), "{e}");
        assert!(err("buton { color: #fff }").message.contains("no widget kind"));
        assert!(err("button:hovered { color: #fff }").message.contains("no state"));
        assert!(err("button .x { color: #fff }").message.contains("nothing between"));
        assert!(err("vstack > button { color: #fff }").message.contains("nothing between"));
        assert!(err("button { color: reddish }").message.contains("isn't a colour"));
        assert!(err("button { --x: #fff }").message.contains(":root only"));
        assert!(err("button { margin: 4px }").message.contains(
            "colours, fonts, borders, outlines, shadows, padding, height, gap and transitions only"
        ));
        assert!(err("button { color: #fff").message.contains("never closes"));
        assert!(err("@media x { }").message.contains("only @dark"));
        assert!(err("@media (prefers-color-scheme: sepia) { }").message.contains("unsupported media query"));
        assert!(err("@supports (color: red) { }").message.contains("only @dark"));
        assert!(err("button { color: var(--a,) }").message.contains("isn't a colour"));
        assert!(err("button { color: var(--a, reddish) }").message.contains("isn't a colour"));
        assert!(
            err("button:hover { font-weight: bold }")
                .message
                .contains("colours, gradients, borders and transitions only")
        );
        assert!(
            Sheet::parse("button:focus { border-width: 2px; border-radius: 0 }").strict().is_ok(),
            "borders may change"
        );
        assert!(err("/* open").message.contains("never ends"));
        assert!(err(&"a".repeat(MAX_SHEET_BYTES + 1)).message.contains("bytes"));
        // Comments, missing final semicolons, empty declarations and selector lists are fine.
        assert!(
            Sheet::parse("/* hi */ button, .x:focus, label.y { color: #fff;; } :root{--a:#000}")
                .strict()
                .is_ok()
        );
    }

    /// `css` parsed (in the light theme), its mistakes as (line, column), and a
    /// label's and a button's style under it.
    fn forgiving(css: &str) -> (Vec<(usize, usize)>, Style, Style) {
        let parsed = Sheet::parse(css);
        let at = parsed.errors.iter().map(|e| (e.line, e.col)).collect();
        let s = Scope::system(Arc::new(parsed.sheet), false);
        (at, style_of(&s, NodeKind::Label, json!({})), style_of(&s, NodeKind::Button, json!({})))
    }

    #[test]
    fn a_mistake_leaves_out_only_what_it_is_in() {
        // A bad declaration: the rest of its rule applies.
        let (at, _, b) = forgiving("button {\n  colour: red;\n  color: #111111; background: #222222 }");
        assert_eq!(at, [(2, 3)]);
        assert_eq!((b.color, b.background), (hex("#111111"), Some(hex("#222222"))));
        // A bad value too, and each mistake is reported, in order.
        let (at, _, b) = forgiving("button { color: reddish; background: big; border-color: #333333 }");
        assert_eq!(at, [(1, 17), (1, 38)]);
        assert_eq!((b.color, b.background, b.border), (hex("#000000"), None, Some(hex("#333333"))));
        // A bad selector drops its rule, block and all; the next rule applies.
        let (at, l, b) =
            forgiving("buton { color: #fff } label { color: #444444 } button > x { color: #fff }");
        assert_eq!(at.len(), 2);
        assert_eq!((l.color, b.color), (hex("#444444"), hex("#000000")));
        // A bad declaration's brackets and strings don't end it early.
        let (at, l, _) = forgiving("label { colour: f(a; b) \"x;}\"; color: #555555 }");
        assert_eq!(at.len(), 1);
        assert_eq!(l.color, hex("#555555"));
        // Nor does a bad selector's block.
        let (_, l, _) = forgiving("label > x { a: { b: c } } label { color: #666666 }");
        assert_eq!(l.color, hex("#666666"));
        // A rule with a :state may only set colours and borders: just that is dropped.
        let parsed = Sheet::parse("button:hover { font-weight: bold; color: #777777 }");
        assert_eq!(parsed.errors.len(), 1);
        assert_eq!(parsed.sheet.rules[0].decls.len(), 1);
        // :root sharing a rule drops the rule, and variables outside :root are dropped.
        let (at, l, b) =
            forgiving(":root, button { color: #fff } button { --x: #fff; color: #888888 } label {}");
        assert_eq!(at.len(), 2);
        assert_eq!((l.color, b.color), (hex("#000000"), hex("#888888")));
        // At-rules this dialect doesn't have are skipped, up to `;` or past a block.
        let (at, l, _) = forgiving(
            "@import url(x.css);\n@supports (display: grid) { label { color: #fff } }\nlabel { color: #999999 }",
        );
        assert_eq!(at, [(1, 1), (2, 1)]);
        assert_eq!(l.color, hex("#999999"));
        // Inside @dark too, which keeps its other rules.
        let parsed =
            Sheet::parse("@dark { @media print { label { color: #fff } } label { color: #aaaaaa } }");
        assert_eq!(parsed.errors.len(), 1);
        let dark = Scope::system(Arc::new(parsed.sheet), true);
        assert_eq!(style_of(&dark, NodeKind::Label, json!({})).color, hex("#aaaaaa"));
        // A bad selector inside @dark doesn't close it.
        let parsed = Sheet::parse("@dark { buton { color: #fff } label { color: #bbbbbb } }");
        let dark = Scope::system(Arc::new(parsed.sheet), true);
        assert_eq!(style_of(&dark, NodeKind::Label, json!({})).color, hex("#bbbbbb"));
    }

    #[test]
    fn a_sheet_that_ends_early_keeps_what_it_had() {
        // A rule that never closes keeps its declarations, as in CSS.
        let (at, l, _) = forgiving("label { color: #111111");
        assert_eq!(at.len(), 1);
        assert_eq!(l.color, hex("#111111"));
        // A comment that never ends runs to the end.
        let (at, l, _) = forgiving("label { color: #222222 } /* label { color: #fff }");
        assert_eq!(at, [(1, 26)]);
        assert_eq!(l.color, hex("#222222"));
        // An @dark that never closes keeps its rules.
        let parsed = Sheet::parse("@dark { label { color: #333333 }");
        assert_eq!(parsed.errors.len(), 1);
        let dark = Scope::system(Arc::new(parsed.sheet), true);
        assert_eq!(style_of(&dark, NodeKind::Label, json!({})).color, hex("#333333"));
        // Past the most rules, the rest are left out; past the most bytes, all of it.
        let many = "label { color: #444444 }\n".repeat(MAX_RULES + 5);
        let parsed = Sheet::parse(&many);
        assert_eq!((parsed.sheet.rules.len(), parsed.errors.len()), (MAX_RULES, 1));
        let parsed = Sheet::parse(&format!("label{{}}{}", " ".repeat(MAX_SHEET_BYTES)));
        assert_eq!((parsed.sheet.rules.len(), parsed.errors.len()), (0, 1));
        // A sheet of nothing but mistakes lists the first ones, then how many more.
        let parsed = Sheet::parse(&format!("label {{ {} color: #555555 }}", "x;".repeat(MAX_ERRORS + 50)));
        assert_eq!(parsed.errors.len(), MAX_ERRORS + 1);
        assert_eq!(parsed.errors[MAX_ERRORS].message, "and 50 more mistakes, not listed");
        assert_eq!(parsed.sheet.rules[0].decls.len(), 1, "the good declaration still applies");
    }

    #[test]
    fn colours_are_written_as_in_css() {
        let (at, l, b) = forgiving(
            ":root { --brand: hsl(210 100% 50%) }
             label { color: rebeccapurple; background: rgb(255 128 0 / 50%) }
             button { color: RGB(0, 128, 0); background: var(--brand); border-color: #f808 }",
        );
        assert_eq!(at, []);
        assert_eq!((l.color, l.background), (hex("#663399"), Some(Rgba([255, 128, 0, 128]))));
        assert_eq!(
            (b.color, b.background, b.border),
            (hex("#008000"), Some(hex("#0080ff")), Some(Rgba([255, 136, 0, 136])))
        );
        // Node colour props take them too, and $name still names a variable.
        let s = Scope::system(Arc::new(Sheet::parse(":root { --x: #123456 }").sheet), false);
        let root = s.root(None);
        assert_eq!(root.resolve("tomato"), Some(hex("#ff6347")));
        assert_eq!(root.resolve("hsl(0 100% 50%)"), Some(hex("#ff0000")));
        assert_eq!(root.resolve("$x"), Some(hex("#123456")));
        assert_eq!(root.resolve("currentcolor"), Some(root.color));
    }

    #[test]
    fn currentcolor_is_the_nodes_own_final_colour() {
        // Whichever rule sets `color`, before or after, and however specific.
        let (at, l, b) = forgiving(
            "label { background: currentcolor; border-color: CurrentColor }
             label { color: #112233 }
             button { border-color: currentcolor } button.x { color: #445566 } button { color: #778899 }",
        );
        assert_eq!(at, []);
        assert_eq!((l.background, l.border), (Some(hex("#112233")), Some(hex("#112233"))));
        assert_eq!(b.border, Some(hex("#778899")));
        // A later colour replaces it; `color: currentcolor` keeps the inherited one.
        let (_, l, _) =
            forgiving("label { background: currentcolor; background: #abcdef; color: currentcolor }");
        assert_eq!((l.background, l.color), (Some(hex("#abcdef")), hex("#000000")));
        // As a variable's fallback, and never as a variable's value.
        let (_, l, _) = forgiving("label { color: #010203; background: var(--unset, currentcolor) }");
        assert_eq!(l.background, Some(hex("#010203")));
        let parsed = Sheet::parse(":root { --x: currentcolor; --y: var(--z, currentcolor) }");
        assert_eq!(parsed.errors.len(), 2);
        assert!(parsed.errors[0].message.contains("can't hold currentcolor"), "{:?}", parsed.errors);
    }

    #[test]
    fn the_border_shorthand_sets_all_three_as_css_does() {
        let width_and_colour = |css: &str| {
            let (at, _, b) = forgiving(css);
            assert_eq!(at, [], "{css}");
            (b.border_width, b.border)
        };
        assert_eq!(width_and_colour("button { border: 2px solid red }"), (Some(2.0), Some(hex("#ff0000"))));
        assert_eq!(
            width_and_colour("button { border: rgb(0 0 255) thick solid }"),
            (Some(5.0), Some(hex("#0000ff")))
        );
        // Left out: medium (3px) and the node's colour.
        assert_eq!(
            width_and_colour("button { color: #123456; border: solid }"),
            (Some(3.0), Some(hex("#123456")))
        );
        // No style is `none`, which draws nothing, as in a browser.
        assert_eq!(width_and_colour("button { border: 2px red }"), (Some(0.0), Some(hex("#ff0000"))));
        assert_eq!(width_and_colour("button { border: none }").0, Some(0.0));
        assert_eq!(width_and_colour("button { border: 0 }").0, Some(0.0));
        // border-style on its own; `none` wins over any width, as in CSS.
        assert_eq!(width_and_colour("button { border-width: 4px; border-style: hidden }").0, Some(0.0));
        assert_eq!(width_and_colour("button { border-style: none; border-width: 4px }").0, Some(0.0));
        assert_eq!(
            width_and_colour("button { border: none } button { border-style: solid; border-width: thin }").0,
            Some(1.0)
        );
        // A :state may set borders, which never change a size.
        assert_eq!(Sheet::parse("button:hover { border: 1px solid #fff }").errors, []);
        for (css, why) in [
            ("button { border: 2px dashed red }", "dashed borders aren't drawn"),
            ("button { border: 2px 3px solid }", "each at most once"),
            ("button { border: 2 solid }", "isn't a width, a style"),
            ("button { border: 2px solid reddish }", "isn't a width, a style"),
            ("button { border-style: dotted }", "dotted borders aren't drawn"),
            ("button { border-width: wide }", "thin, medium or thick"),
        ] {
            let errors = Sheet::parse(css).errors;
            assert!(errors.len() == 1 && errors[0].message.contains(why), "{css}: {errors:?}");
        }
    }

    #[test]
    fn a_second_background_layer_goes_over_the_first_and_any_background_resets_it() {
        let sheet = |css: &str| Arc::new(Sheet::parse(css).strict().unwrap());
        let s = Scope::system(
            sheet(
                ":root { --shade: #00000080 }
                 button { background: linear-gradient(to top, var(--shade), transparent 10px),
                                      linear-gradient(#ff0000, #0000ff) #ffffff }
                 button:hover { background: linear-gradient(#00ff00, #00ff00) }
                 .pair { background-image: linear-gradient(#111111, #222222), linear-gradient(#333333, #444444) }",
            ),
            false,
        );
        let first = |g: &Option<Arc<Gradient>>| g.as_deref().map(|g| g.colors().next().unwrap());
        let b = style_of(&s, NodeKind::Button, json!({}));
        assert_eq!(first(&b.background_top), Some(hex("#00000080")));
        assert_eq!(first(&b.background_image), Some(hex("#ff0000")));
        assert_eq!(b.background, Some(hex("#ffffff")));
        assert!(!b.same(&Style { background_top: None, ..b.clone() }));
        let hover = style_of(&s, NodeKind::Button, json!({"_hover": true}));
        assert_eq!(hover.background_top, None, "one layer clears the top, as in CSS");
        let pair = style_of(&s, NodeKind::Button, json!({"class": "pair"}));
        assert_eq!(
            (first(&pair.background_top), first(&pair.background_image)),
            (Some(hex("#111111")), Some(hex("#333333")))
        );
        assert_eq!(pair.background, Some(hex("#ffffff")), "background-image leaves the colour");
    }

    #[test]
    fn background_clip_text_is_read_and_background_sets_it_back() {
        let sheet = |css: &str| Arc::new(Sheet::parse(css).strict().unwrap());
        let s = Scope::system(
            sheet(
                ".a { background: linear-gradient(red, blue); background-clip: text; color: transparent }
                 .b { -webkit-background-clip: TEXT }
                 .c { background-clip: text; background: red }
                 .d { background-clip: text } .d:hover { background-clip: border-box }",
            ),
            false,
        );
        let of = |p: Value| style_of(&s, NodeKind::Label, p).background_clip_text;
        assert_eq!(of(json!({"class": "a"})), Some(true));
        assert_eq!(of(json!({"class": "b"})), Some(true), "the -webkit- spelling, as most CSS writes it");
        assert_eq!(of(json!({"class": "c"})), Some(false), "the background shorthand sets it back");
        assert_eq!(of(json!({"class": "d", "_hover": true})), Some(false), "a state may change it");
        assert_eq!(of(json!({})), None);
        // Not inherited.
        let parent = style_of(&s, NodeKind::Label, json!({"class": "a"}));
        assert_eq!(inherit(&parent).background_clip_text, None);
    }

    #[test]
    fn backgrounds_take_gradients_through_the_cascade() {
        use crate::scene::{GradientShape, Stop};
        let sheet = |css: &str| Arc::new(Sheet::parse(css).strict().unwrap());
        let colours = |s: &Style| {
            s.background_image.as_deref().map(|g| g.stops(1.0).iter().map(|s| s.color).collect::<Vec<_>>())
        };
        let s = Scope::system(
            sheet(
                ":root { --a: #102030 } @dark { :root { --a: #405060 } }
                 button { background: linear-gradient(to right, var(--a), #ffffff) #000000 }
                 button:hover { background-image: radial-gradient(circle, #ff0000, currentcolor); color: #00ff00 }
                 .flat { background: #abcdef }
                 .keep { background-color: #111111 }
                 .keep2 { background-image: linear-gradient(#222222, #333333) }",
            ),
            false,
        );
        let b = style_of(&s, NodeKind::Button, json!({}));
        assert_eq!(b.background, Some(hex("#000000")), "the colour under it");
        assert_eq!(colours(&b), Some(vec![hex("#102030"), hex("#ffffff")]));
        assert_eq!(
            b.background_image.as_deref().map(|g| g.shape),
            Some(GradientShape::Linear { angle: 90.0 })
        );
        assert!(b.has_background());
        // A :state may set one, and currentcolor in a stop is the final colour.
        let hover = style_of(&s, NodeKind::Button, json!({"_hover": true}));
        assert_eq!(colours(&hover), Some(vec![hex("#ff0000"), hex("#00ff00")]));
        assert_eq!(hover.background, Some(hex("#000000")), "background-image leaves the colour");
        // The shorthand with a colour alone clears the image, as in CSS.
        assert_eq!(style_of(&s, NodeKind::Button, json!({"class": "flat"})).background_image, None);
        // Longhands each set only their own part.
        let both = style_of(&s, NodeKind::Button, json!({"class": "keep keep2"}));
        assert_eq!(
            (both.background, colours(&both)),
            (Some(hex("#111111")), Some(vec![hex("#222222"), hex("#333333")]))
        );
        // Themes: the dark variable.
        let dark = Scope::system(s.sheets[0].clone(), true);
        assert_eq!(
            colours(&style_of(&dark, NodeKind::Button, json!({}))).map(|c| c[0]),
            Some(hex("#405060"))
        );
        // Not inherited.
        let parent = style_of(&s, NodeKind::Button, json!({}));
        assert_eq!(
            s.compute(&parent, &NodeInfo::of(NodeKind::Label, &props(json!({})))).background_image,
            None
        );
        // A stop naming an unset variable makes the image none, as in CSS.
        let unset = Scope::system(
            sheet("label { background: linear-gradient(var(--nope), #ffffff) #123456 }"),
            false,
        );
        let l = style_of(&unset, NodeKind::Label, json!({}));
        assert_eq!((l.background, l.background_image), (Some(hex("#123456")), None));
        // Stops keep their positions.
        let placed =
            Scope::system(sheet("label { background: linear-gradient(#000000 10px, #ffffff 50%) }"), false);
        let g = (*style_of(&placed, NodeKind::Label, json!({})).background_image.unwrap()).clone();
        assert_eq!(
            g.stops(100.0),
            vec![Stop { color: hex("#000000"), at: 0.1 }, Stop { color: hex("#ffffff"), at: 0.5 }]
        );
        assert_eq!(style_of(&placed, NodeKind::Label, json!({})).background, Some(Rgba::TRANSPARENT));
    }

    #[test]
    fn a_bad_gradient_is_dropped_and_said_where() {
        let (at, l, _) = forgiving(
            "label {\n  background: #111111;\n  background: conic-gradient(red, blue 1px);\n  background-image: url(x.png) }",
        );
        assert_eq!(at, [(3, 15), (4, 21)]);
        assert_eq!((l.background, l.background_image), (Some(hex("#111111")), None));
        let errors = Sheet::parse("label { background: linear-gradient(red, 30%, 40%, blue) }").errors;
        assert!(errors[0].message.contains("colour hint"), "{errors:?}");
        let errors = Sheet::parse("label { background-image: #ff0000 }").errors;
        assert!(errors[0].message.contains("a gradient"), "{errors:?}");
    }

    #[test]
    fn gradient_borders_take_both_css_forms_through_the_cascade() {
        use crate::scene::{BorderMode, Length};
        let sheet = |css: &str| Arc::new(Sheet::parse(css).strict().unwrap());
        let s = Scope::system(
            sheet(
                ":root { --a: #102030 }
                 button { border: 4px solid transparent; border-image: linear-gradient(90deg, var(--a), #ffffff) 2 }
                 button:hover { border-image-slice: 50% }
                 .long { border-image-source: linear-gradient(#ff0000, #0000ff) }
                 .none { border-image: none }
                 .pill { border: 3px solid transparent;
                         background: linear-gradient(#ffffff, #ffffff) padding-box,
                                     linear-gradient(90deg, #ff0000, #0000ff) border-box }
                 .tinted { border-color: rgba(0, 0, 0, 0.5) }
                 .flat { background: #abcdef }",
            ),
            false,
        );
        let border = |props: Value| {
            let st = style_of(&s, NodeKind::Button, props);
            st.border_gradient
                .as_deref()
                .map(|b| (b.mode, b.gradient.stops(1.0).iter().map(|s| s.color).collect::<Vec<_>>()))
        };
        let image = border(json!({})).unwrap();
        assert_eq!(
            image,
            (BorderMode::Image { slice: Length::px(2.0) }, vec![hex("#102030"), hex("#ffffff")])
        );
        // A :state may change the slice alone; a longhand the source alone.
        assert_eq!(
            border(json!({"_hover": true})).unwrap().0,
            BorderMode::Image { slice: Length::fraction(0.5) }
        );
        assert_eq!(border(json!({"class": "long"})).unwrap().1, vec![hex("#ff0000"), hex("#0000ff")]);
        assert_eq!(border(json!({"class": "none"})), None);
        // The idiom: the top layer is the fill, the bottom the border, layered.
        let pill = style_of(&s, NodeKind::Button, json!({"class": "none pill"}));
        assert_eq!(pill.border_width, Some(3.0));
        assert_eq!(pill.background, Some(Rgba::TRANSPARENT));
        assert!(pill.background_image.is_some());
        assert_eq!(
            border(json!({"class": "none pill"})).unwrap(),
            (BorderMode::Layered, vec![hex("#ff0000"), hex("#0000ff")])
        );
        // A border image is drawn over it, so wins.
        assert!(matches!(border(json!({"class": "pill"})).unwrap().0, BorderMode::Image { .. }));
        // The border's colour lies over the layer, as CSS paints it.
        let tinted = border(json!({"class": "none pill tinted"})).unwrap().1;
        assert_eq!(tinted, vec![Rgba([127, 0, 0, 255]), Rgba([0, 0, 127, 255])], "half black over each");
        // Any other background takes the layer away.
        assert_eq!(border(json!({"class": "none pill flat"})), None);
        assert!(style_of(&s, NodeKind::Button, json!({})).has_background());
    }

    #[test]
    fn unsupported_border_images_and_clips_are_dropped_and_said_why() {
        for (css, says) in [
            ("button { border-image: linear-gradient(red, blue) 1 fill }", "fill isn't supported"),
            ("button { border-image: linear-gradient(red, blue) 1 round }", "other than stretch"),
            ("button { border-image-repeat: space }", "other than stretch"),
            ("button { border-image-width: 2px }", "border-image-width isn't supported"),
            ("button { border-image-outset: 2px }", "border-image-outset isn't supported"),
            ("button { background-clip: padding-box }", "background-clip is `text` or `border-box`"),
            ("button { background-origin: padding-box }", "background-origin isn't supported"),
            ("button { background-origin: border-box }", "background-origin isn't supported"),
            ("button { background: red padding-box, linear-gradient(red, blue) border-box }", "a colour"),
        ] {
            let errors = Sheet::parse(css).errors;
            assert!(
                errors.len() == 1 && errors[0].message.contains(says),
                "{css}: {errors:?} should say {says:?}"
            );
        }
        assert_eq!(Sheet::parse("button { border-image-repeat: stretch stretch }").errors, []);
        // What follows a dropped one still applies.
        let (_, l, _) = forgiving("label { border-image-width: 2px; background: #111111 }");
        assert_eq!(l.background, Some(hex("#111111")));
    }

    #[test]
    fn the_system_sheet_has_no_mistakes() {
        assert_eq!(Sheet::parse(SYSTEM).errors, []);
    }
}
