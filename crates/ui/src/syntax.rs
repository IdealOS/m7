//! Styling text as it's typed: Markdown, and code in a few languages.
//!
//! A text area with a `syntax` prop (`markdown`, or a language: `rust`,
//! `javascript`, `typescript`, `python`, `json`, `shell`, `css`, `c`, `go`)
//! has its text styled by the compositor as it's laid out, so the styles match
//! what's on screen however fast someone types. Styling goes a line (a
//! paragraph) at a time: [`line`] takes a line and the [`State`] the line
//! before left (inside a code fence, a block comment, a string running over
//! lines) and gives the line's [`Span`]s and the state after it. An edit
//! restyles from the changed line until the state after a line comes out as it
//! was (see `paragraphs.rs`), so typing restyles a line or two.
//!
//! Markdown keeps its markup visible but muted, as iA Writer does: headings are
//! bold and larger, emphasis is italic or bold, code is monospaced, links are
//! underlined, and fenced code blocks naming a language are highlighted as
//! that language. Code highlighting knows keywords, types, strings, comments,
//! numbers and function calls; it's a tokenizer, not a parser, which is what
//! highlighting needs. No dependencies.

use std::ops::Range;

use crate::scene::Rgba;

/// The colours styled text uses, from the theme (`--syntax-*` in system.css).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub text: Rgba,
    pub muted: Rgba,
    pub accent: Rgba,
    /// A task's `- [ ]`: clear where a checkbox is drawn over it.
    pub task: Rgba,
    pub code: Rgba,
    pub keyword: Rgba,
    pub string: Rgba,
    pub comment: Rgba,
    pub number: Rgba,
    pub kind: Rgba,
    pub function: Rgba,
}

impl Default for Palette {
    /// Grey for everything: enough where only the layout matters (carets and clicks).
    fn default() -> Palette {
        let grey = Rgba([128, 128, 128, 255]);
        Palette {
            text: grey,
            muted: grey,
            accent: grey,
            task: grey,
            code: grey,
            keyword: grey,
            string: grey,
            comment: grey,
            number: grey,
            kind: grey,
            function: grey,
        }
    }
}

/// How a text area's text is styled: its syntax, and the colours.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Highlight {
    pub syntax: Syntax,
    pub palette: Palette,
}

/// How a role looks, beyond the text's own font.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub color: Rgba,
    pub bold: bool,
    pub italic: bool,
    pub monospace: bool,
}

/// How `role` looks in `palette`. In Markdown, code's roles are monospaced
/// (in code, the text area's own font is the code's).
pub fn look(role: Role, palette: &Palette, markdown: bool) -> Look {
    let plain = Look { color: palette.text, bold: false, italic: false, monospace: false };
    let code = |color| Look { color, monospace: markdown, ..plain };
    match role {
        Role::Markup | Role::Url => Look { color: palette.muted, ..plain },
        Role::Heading(_) | Role::Strong => Look { bold: true, ..plain },
        Role::Emphasis => Look { italic: true, ..plain },
        Role::StrongEmphasis => Look { bold: true, italic: true, ..plain },
        Role::Quote => Look { color: palette.muted, italic: true, ..plain },
        Role::Task => Look { color: palette.task, ..plain },
        Role::Link | Role::ListMarker => Look { color: palette.accent, ..plain },
        Role::Code => code(palette.code),
        Role::CodeBlock => code(palette.text),
        Role::Keyword => code(palette.keyword),
        Role::String => code(palette.string),
        Role::Comment => Look { italic: true, ..code(palette.comment) },
        Role::Number => code(palette.number),
        Role::Type => code(palette.kind),
        Role::Function => code(palette.function),
    }
}

/// How much bigger a heading's line is than the text, by level.
pub fn heading_scale(level: u8) -> f32 {
    match level {
        1 => 1.5,
        2 => 1.3,
        3 => 1.15,
        4 => 1.05,
        _ => 1.0,
    }
}

/// How a text area's text is styled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Syntax {
    Markdown,
    Code(Lang),
}

impl Syntax {
    /// The syntax a text area's props name in `syntax`, if they name one.
    pub fn of(props: &protocol::Props) -> Option<Syntax> {
        props.get("syntax").and_then(serde_json::Value::as_str).and_then(Syntax::named)
    }

    /// The syntax a `syntax` prop names, if it names one.
    pub fn named(name: &str) -> Option<Syntax> {
        if name.eq_ignore_ascii_case("markdown") || name.eq_ignore_ascii_case("md") {
            return Some(Syntax::Markdown);
        }
        Lang::named(name).map(Syntax::Code)
    }
}

impl Syntax {
    /// How a line is commented out: what starts the comment, and what ends it
    /// (empty where the line's end does). None where nothing comments (JSON).
    pub fn comment(self) -> Option<(&'static str, &'static str)> {
        match self {
            Syntax::Markdown => Some(("<!--", "-->")),
            Syntax::Code(lang) => {
                let def = lang.def();
                match def.line_comments.first() {
                    Some(open) => Some((open, "")),
                    None => def.block_comment,
                }
            }
        }
    }

    /// Which characters of `text` are in strings or comments, where brackets
    /// don't count. None for Markdown, whose brackets are prose.
    pub fn quoted(self, text: &str) -> Option<Vec<bool>> {
        let Syntax::Code(_) = self else { return None };
        let mut out = Vec::with_capacity(text.len());
        let mut state = State::Normal;
        for (i, row) in text.split('\n').enumerate() {
            if i > 0 {
                out.push(false);
            }
            let (spans, next) = line(self, row, state);
            state = next;
            let mut spans =
                spans.iter().filter(|s| matches!(s.role, Role::String | Role::Comment)).peekable();
            for (at, _) in row.char_indices() {
                while spans.peek().is_some_and(|s| s.range.end <= at) {
                    spans.next();
                }
                out.push(spans.peek().is_some_and(|s| s.range.contains(&at)));
            }
        }
        Some(out)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lang {
    Rust,
    JavaScript,
    TypeScript,
    Python,
    Json,
    Shell,
    Css,
    C,
    Go,
}

impl Lang {
    /// A language by its name or a usual short name (a code fence's info
    /// string: `rs`, `js`, `ts`, `py`, `sh`).
    pub fn named(name: &str) -> Option<Lang> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "rust" | "rs" => Lang::Rust,
            "javascript" | "js" | "jsx" | "mjs" => Lang::JavaScript,
            "typescript" | "ts" | "tsx" => Lang::TypeScript,
            "python" | "py" => Lang::Python,
            "json" => Lang::Json,
            "shell" | "sh" | "bash" | "zsh" | "console" => Lang::Shell,
            "css" => Lang::Css,
            "c" | "h" | "cpp" | "c++" => Lang::C,
            "go" | "golang" => Lang::Go,
            _ => return None,
        })
    }

    fn def(self) -> &'static LangDef {
        match self {
            Lang::Rust => &RUST,
            Lang::JavaScript | Lang::TypeScript => &JAVASCRIPT,
            Lang::Python => &PYTHON,
            Lang::Json => &JSON,
            Lang::Shell => &SHELL,
            Lang::Css => &CSS,
            Lang::C => &C,
            Lang::Go => &GO,
        }
    }
}

/// What a stretch of text is, which decides how it looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// Markdown's own characters (`#`, `**`, `` ` ``, `[`, `](`): muted.
    Markup,
    /// A heading's text, level 1 to 6.
    Heading(u8),
    Strong,
    Emphasis,
    StrongEmphasis,
    /// Inline code.
    Code,
    /// A fenced code block's text that's nothing in particular: monospaced,
    /// in the text's colour, so the highlighted parts stand out.
    CodeBlock,
    /// A link's text, or a bare URL.
    Link,
    /// Where a link goes.
    Url,
    /// A block quote's text.
    Quote,
    /// A list item's bullet or number.
    ListMarker,
    /// A task's `- [ ]`, which a checkbox is drawn over.
    Task,
    Keyword,
    Type,
    String,
    Comment,
    Number,
    Function,
}

/// Bytes `range` of a line are `role`. A line's spans are in order and don't
/// overlap; text in none is plain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub range: Range<usize>,
    pub role: Role,
}

/// Where a line starts: what the lines before it left open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum State {
    #[default]
    Normal,
    /// Inside a fenced code block opened by `count` of `fence` (`` ` `` or
    /// `~`), in `lang` if its info string named one, `code` being where the
    /// code itself is.
    Fence { fence: u8, count: u8, lang: Option<Lang>, code: Code },
    /// Code (not in Markdown) in the middle of something.
    Code(Code),
}

/// Where code is, between lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Code {
    #[default]
    Normal,
    /// Inside a block comment.
    Comment,
    /// Inside a string that runs over lines, ended by this language's
    /// `multiline[i]`.
    String(u8),
}

/// Style one line of `syntax` text, starting in `state`: its spans, and the
/// state the next line starts in.
pub fn line(syntax: Syntax, text: &str, state: State) -> (Vec<Span>, State) {
    match syntax {
        Syntax::Markdown => markdown_line(text, state),
        Syntax::Code(lang) => {
            let start = if let State::Code(c) = state { c } else { Code::Normal };
            let (spans, end) = code_line(lang, text, start, 0);
            (spans, if end == Code::Normal { State::Normal } else { State::Code(end) })
        }
    }
}

// --- Markdown ---------------------------------------------------------------------

fn markdown_line(text: &str, state: State) -> (Vec<Span>, State) {
    let indent = text.len() - text.trim_start_matches(' ').len();
    let rest = &text[indent..];
    if let State::Fence { fence, count, lang, code } = state {
        // The closing fence: at least as many of the same character, alone.
        let run = rest.bytes().take_while(|&b| b == fence).count();
        if indent < 4 && run >= count as usize && rest[run..].trim().is_empty() {
            return (vec![span(0..text.len(), Role::Markup)], State::Normal);
        }
        return match lang {
            Some(lang) => {
                let (spans, code) = code_line(lang, text, code, 0);
                // Plain code in a block is still code: monospaced.
                (
                    fill(spans, 0..text.len(), Role::CodeBlock),
                    State::Fence { fence, count, lang: Some(lang), code },
                )
            }
            None => (
                vec![span(0..text.len(), Role::CodeBlock)]
                    .into_iter()
                    .filter(|s| !s.range.is_empty())
                    .collect(),
                state,
            ),
        };
    }
    if indent < 4 {
        // A code fence opening: three or more backticks or tildes, then a language.
        for fence in *b"`~" {
            let run = rest.bytes().take_while(|&b| b == fence).count();
            if run >= 3 && !(fence == b'`' && rest[run..].contains('`')) {
                let lang = Lang::named(rest[run..].split_whitespace().next().unwrap_or(""));
                let count = run.min(255) as u8;
                return (
                    vec![span(0..text.len(), Role::Markup)],
                    State::Fence { fence, count, lang, code: Code::Normal },
                );
            }
        }
        // A heading: one to six #s, then a space or the end.
        let hashes = rest.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) && rest[hashes..].chars().next().is_none_or(|c| c == ' ') {
            let mark = indent + hashes + rest[hashes..].len().min(1);
            let mut spans = vec![span(0..mark, Role::Markup)];
            if mark < text.len() {
                spans.push(span(mark..text.len(), Role::Heading(hashes as u8)));
            }
            return (spans, State::Normal);
        }
        // A rule: three or more of one of * - _, with spaces between.
        let marks: String = rest.chars().filter(|c| !c.is_whitespace()).collect();
        if marks.len() >= 3 && ["*", "-", "_"].iter().any(|m| marks.chars().all(|c| c.to_string() == *m)) {
            return (vec![span(0..text.len(), Role::Markup)], State::Normal);
        }
        // A block quote: its markers muted, its text styled inline over Quote.
        if rest.starts_with('>') {
            let quoted = rest.bytes().take_while(|&b| b == b'>' || b == b' ').count();
            let mark = indent + quoted;
            let mut spans = vec![span(0..mark, Role::Markup)];
            spans.extend(fill(inline(text, mark), mark..text.len(), Role::Quote));
            return (spans, State::Normal);
        }
    }
    // A list item, however deep: - * + or a number and . or ), then a space; and a
    // task's box. A bullet goes with its box, which stands for both.
    let indent = text.len() - text.trim_start_matches([' ', '\t']).len();
    if let Some(marker) = list_marker(&text[indent..]) {
        let mut mark = indent + marker;
        let mut spans = Vec::new();
        if task(text).is_some() {
            let numbered = text.as_bytes()[indent].is_ascii_digit();
            if numbered {
                spans.push(span(indent..mark, Role::ListMarker));
            }
            spans.push(span(if numbered { mark } else { indent }..mark + 4, Role::Task));
            mark += 4;
        } else {
            spans.push(span(indent..mark, Role::ListMarker));
        }
        spans.extend(inline(text, mark));
        return (spans, State::Normal);
    }
    (inline(text, 0), State::Normal)
}

/// The box of the task that line `text` is (`- [ ] milk`), if it is one: the byte its
/// `[` is at, and whether it's checked.
pub fn task(text: &str) -> Option<(usize, bool)> {
    let indent = text.len() - text.trim_start_matches([' ', '\t']).len();
    let at = indent + list_marker(&text[indent..])?;
    match text.as_bytes().get(at..at + 4)? {
        b"[ ] " => Some((at, false)),
        b"[x] " | b"[X] " => Some((at, true)),
        _ => None,
    }
}

/// The length of a list item's marker and the space after it, if `rest` starts with one.
pub fn list_marker(rest: &str) -> Option<usize> {
    let b = rest.as_bytes();
    if matches!(b.first(), Some(b'-' | b'*' | b'+')) && b.get(1) == Some(&b' ') {
        return Some(2);
    }
    let digits = b.iter().take_while(|c| c.is_ascii_digit()).count();
    if (1..=9).contains(&digits)
        && matches!(b.get(digits), Some(b'.' | b')'))
        && b.get(digits + 1) == Some(&b' ')
    {
        return Some(digits + 2);
    }
    None
}

/// Inline Markdown in `text` from byte `from`: code, emphasis, links and bare URLs.
fn inline(text: &str, from: usize) -> Vec<Span> {
    let b = text.as_bytes();
    let mut spans = Vec::new();
    let mut i = from;
    let word = |j: usize| j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] >= 0x80);
    while i < b.len() {
        let c = b[i];
        // `code`, with as many backticks to close as opened it.
        if c == b'`' {
            let run = b[i..].iter().take_while(|&&x| x == b'`').count();
            let ticks = &text[i..i + run];
            if let Some(end) = find_run(text, i + run, ticks, b'`') {
                spans.push(span(i..i + run, Role::Markup));
                if end > i + run {
                    spans.push(span(i + run..end, Role::Code));
                }
                spans.push(span(end..end + run, Role::Markup));
                i = end + run;
            } else {
                i += run;
            }
            continue;
        }
        // [text](url) and ![alt](url).
        if c == b'[' || (c == b'!' && b.get(i + 1) == Some(&b'[')) {
            let open = if c == b'!' { i + 1 } else { i };
            if let Some(close) = text[open + 1..].find("](").map(|k| open + 1 + k)
                && let Some(end) = text[close + 2..].find(')').map(|k| close + 2 + k)
            {
                spans.push(span(i..open + 1, Role::Markup));
                if close > open + 1 {
                    spans.push(span(open + 1..close, Role::Link));
                }
                spans.push(span(close..close + 2, Role::Markup));
                if end > close + 2 {
                    spans.push(span(close + 2..end, Role::Url));
                }
                spans.push(span(end..end + 1, Role::Markup));
                i = end + 1;
                continue;
            }
        }
        // A bare URL, to the next space.
        if (text[i..].starts_with("https://") || text[i..].starts_with("http://")) && (i == 0 || !word(i - 1))
        {
            let end = text[i..].find(char::is_whitespace).map_or(text.len(), |k| i + k);
            let end = end - text[i..end].chars().rev().take_while(|c| ".,;:!?)".contains(*c)).count();
            spans.push(span(i..end, Role::Link));
            i = end;
            continue;
        }
        // Emphasis: *a* _a_ **a** __a__ ***a***. It opens before a non-space and
        // closes after one; _ only between words' edges, so snake_case isn't.
        if c == b'*' || c == b'_' {
            let run = b[i..].iter().take_while(|&&x| x == c).count().min(3);
            let opens = b.get(i + run).is_some_and(|x| !x.is_ascii_whitespace())
                && (c == b'*' || i == 0 || !word(i - 1));
            if opens {
                let marks = &text[i..i + run];
                let mut search = i + run;
                let mut found = None;
                while let Some(k) = text[search..].find(marks) {
                    let end = search + k;
                    let closes = end > i + run
                        && !b[end - 1].is_ascii_whitespace()
                        && b.get(end + run) != Some(&c)
                        && (c == b'*' || !word(end + run));
                    if closes {
                        found = Some(end);
                        break;
                    }
                    search = end + run;
                }
                if let Some(end) = found {
                    let role = match run {
                        1 => Role::Emphasis,
                        2 => Role::Strong,
                        _ => Role::StrongEmphasis,
                    };
                    spans.push(span(i..i + run, Role::Markup));
                    spans.push(span(i + run..end, role));
                    spans.push(span(end..end + run, Role::Markup));
                    i = end + run;
                    continue;
                }
            }
            i += run;
            continue;
        }
        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
    spans
}

/// Where `marks` (a run of `c`) comes next in `text` from `from`, as a run of
/// exactly that length.
fn find_run(text: &str, from: usize, marks: &str, c: u8) -> Option<usize> {
    let b = text.as_bytes();
    let mut search = from;
    while let Some(k) = text[search..].find(marks) {
        let at = search + k;
        let end = at + marks.len();
        if b.get(end) != Some(&c) && (at == 0 || b[at - 1] != c || at == from) {
            return Some(at);
        }
        search = end + b[end..].iter().take_while(|&&x| x == c).count();
    }
    None
}

/// `spans` with the gaps between them in `range` given `role`.
fn fill(spans: Vec<Span>, range: Range<usize>, role: Role) -> Vec<Span> {
    let mut out = Vec::with_capacity(spans.len() * 2 + 1);
    let mut at = range.start;
    for s in spans {
        if s.range.start > at {
            out.push(span(at..s.range.start, role));
        }
        at = at.max(s.range.end);
        out.push(s);
    }
    if at < range.end {
        out.push(span(at..range.end, role));
    }
    out
}

fn span(range: Range<usize>, role: Role) -> Span {
    Span { range, role }
}

// --- Code ---------------------------------------------------------------------------

/// What a language's tokens look like.
struct LangDef {
    line_comments: &'static [&'static str],
    block_comment: Option<(&'static str, &'static str)>,
    /// String delimiters that end on the same line, longest first.
    strings: &'static [&'static str],
    /// Delimiters of strings that may run over lines.
    multiline: &'static [&'static str],
    keywords: &'static [&'static str],
    /// Built-in types, and constants shown like them.
    types: &'static [&'static str],
    /// Whether a capitalized name is a type (Rust, Go, TypeScript).
    capitalized_types: bool,
}

const RUST: LangDef = LangDef {
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    strings: &["\""],
    multiline: &[],
    keywords: &[
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
        "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref",
        "return", "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use",
        "where", "while",
    ],
    types: &[
        "bool", "char", "str", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128",
        "isize", "f32", "f64", "String", "Vec", "Option", "Result", "Box", "Some", "None", "Ok", "Err",
    ],
    capitalized_types: true,
};

const JAVASCRIPT: LangDef = LangDef {
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    strings: &["\"", "'"],
    multiline: &["`"],
    keywords: &[
        "as",
        "async",
        "await",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "default",
        "delete",
        "do",
        "else",
        "export",
        "extends",
        "false",
        "finally",
        "for",
        "from",
        "function",
        "if",
        "implements",
        "import",
        "in",
        "instanceof",
        "interface",
        "let",
        "new",
        "null",
        "of",
        "private",
        "public",
        "readonly",
        "return",
        "static",
        "super",
        "switch",
        "this",
        "throw",
        "true",
        "try",
        "type",
        "typeof",
        "undefined",
        "var",
        "void",
        "while",
        "yield",
    ],
    types: &["string", "number", "boolean", "unknown", "any", "never", "object", "bigint", "symbol"],
    capitalized_types: true,
};

const PYTHON: LangDef = LangDef {
    line_comments: &["#"],
    block_comment: None,
    strings: &["\"", "'"],
    multiline: &["\"\"\"", "'''"],
    keywords: &[
        "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif", "else",
        "except", "False", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "None",
        "nonlocal", "not", "or", "pass", "raise", "return", "self", "True", "try", "while", "with", "yield",
    ],
    types: &["int", "float", "str", "bool", "list", "dict", "set", "tuple", "bytes", "object"],
    capitalized_types: true,
};

const JSON: LangDef = LangDef {
    line_comments: &[],
    block_comment: None,
    strings: &["\""],
    multiline: &[],
    keywords: &["true", "false", "null"],
    types: &[],
    capitalized_types: false,
};

const SHELL: LangDef = LangDef {
    line_comments: &["#"],
    block_comment: None,
    strings: &["\"", "'"],
    multiline: &[],
    keywords: &[
        "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac", "in",
        "function", "return", "exit", "export", "local", "readonly", "set", "unset", "cd", "echo", "source",
    ],
    types: &[],
    capitalized_types: false,
};

const CSS: LangDef = LangDef {
    line_comments: &[],
    block_comment: Some(("/*", "*/")),
    strings: &["\"", "'"],
    multiline: &[],
    keywords: &["important", "inherit", "initial", "none", "auto", "media", "import", "root"],
    types: &[],
    capitalized_types: false,
};

const C: LangDef = LangDef {
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    strings: &["\"", "'"],
    multiline: &[],
    keywords: &[
        "break",
        "case",
        "class",
        "const",
        "continue",
        "default",
        "do",
        "else",
        "enum",
        "extern",
        "for",
        "goto",
        "if",
        "inline",
        "namespace",
        "new",
        "delete",
        "return",
        "sizeof",
        "static",
        "struct",
        "switch",
        "template",
        "typedef",
        "union",
        "using",
        "volatile",
        "while",
        "true",
        "false",
        "NULL",
        "nullptr",
    ],
    types: &[
        "void", "char", "short", "int", "long", "float", "double", "signed", "unsigned", "bool", "size_t",
        "uint8_t", "uint16_t", "uint32_t", "uint64_t", "int8_t", "int16_t", "int32_t", "int64_t", "auto",
    ],
    capitalized_types: false,
};

const GO: LangDef = LangDef {
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    strings: &["\"", "'"],
    multiline: &["`"],
    keywords: &[
        "break",
        "case",
        "chan",
        "const",
        "continue",
        "default",
        "defer",
        "else",
        "fallthrough",
        "for",
        "func",
        "go",
        "goto",
        "if",
        "import",
        "interface",
        "map",
        "package",
        "range",
        "return",
        "select",
        "struct",
        "switch",
        "type",
        "var",
        "true",
        "false",
        "nil",
        "iota",
    ],
    types: &[
        "bool",
        "byte",
        "complex64",
        "complex128",
        "error",
        "float32",
        "float64",
        "int",
        "int8",
        "int16",
        "int32",
        "int64",
        "rune",
        "string",
        "uint",
        "uint8",
        "uint16",
        "uint32",
        "uint64",
        "uintptr",
        "any",
    ],
    capitalized_types: false,
};

/// Highlight one line of `lang` code from byte `from`, starting in `start`:
/// its spans, and where the code is at the line's end.
fn code_line(lang: Lang, text: &str, start: Code, from: usize) -> (Vec<Span>, Code) {
    let def = lang.def();
    let b = text.as_bytes();
    let mut spans = Vec::new();
    let mut i = from;
    // Finish what the line before left open.
    match start {
        Code::Normal => {}
        Code::Comment => {
            let (_, end) = def.block_comment.expect("only languages with block comments get here");
            match text.find(end) {
                Some(k) => {
                    spans.push(span(0..k + end.len(), Role::Comment));
                    i = k + end.len();
                }
                None => return (vec![span(0..text.len(), Role::Comment)], Code::Comment),
            }
        }
        Code::String(d) => {
            let delim = def.multiline[d as usize];
            match find_close(text, 0, delim) {
                Some(end) => {
                    spans.push(span(0..end, Role::String));
                    i = end;
                }
                None => {
                    return (
                        vec![span(0..text.len(), Role::String)]
                            .into_iter()
                            .filter(|s| !s.range.is_empty())
                            .collect(),
                        start,
                    );
                }
            }
        }
    }
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80;
    // The last word, so the name after `fn` (`def`, `function`, `func`) is a function's.
    let mut last_word = "";
    while i < b.len() {
        let rest = &text[i..];
        if let Some(c) = def.line_comments.iter().find(|c| rest.starts_with(**c)) {
            // A shell # starts a comment only after a space or at the start.
            if !(lang == Lang::Shell && i > 0 && !b[i - 1].is_ascii_whitespace()) || c.len() > 1 {
                spans.push(span(i..text.len(), Role::Comment));
                return (spans, Code::Normal);
            }
        }
        if let Some((open, close)) = def.block_comment
            && rest.starts_with(open)
        {
            match text[i + open.len()..].find(close) {
                Some(k) => {
                    let end = i + open.len() + k + close.len();
                    spans.push(span(i..end, Role::Comment));
                    i = end;
                    continue;
                }
                None => {
                    spans.push(span(i..text.len(), Role::Comment));
                    return (spans, Code::Comment);
                }
            }
        }
        if let Some((d, delim)) = def.multiline.iter().enumerate().find(|(_, d)| rest.starts_with(**d)) {
            match find_close(text, i + delim.len(), delim) {
                Some(end) => {
                    spans.push(span(i..end, Role::String));
                    i = end;
                    continue;
                }
                None => {
                    spans.push(span(i..text.len(), Role::String));
                    return (spans, Code::String(d as u8));
                }
            }
        }
        // Rust's 'a' is a character but 'a (no closing quote) a lifetime.
        if lang == Lang::Rust && b[i] == b'\'' {
            let close = rest
                .char_indices()
                .skip(1)
                .take(3)
                .find(|&(k, c)| c == '\'' && !(k == 1 && rest[1..].starts_with('\\')));
            match close {
                Some((k, _)) if !rest[1..k].is_empty() => {
                    spans.push(span(i..i + k + 1, Role::String));
                    i += k + 1;
                }
                _ => {
                    let end = i + 1 + rest[1..].bytes().take_while(|&c| ident(c)).count();
                    spans.push(span(i..end, Role::Type));
                    i = end;
                }
            }
            continue;
        }
        if let Some(delim) = def.strings.iter().find(|d| rest.starts_with(**d)) {
            let end = find_close(text, i + delim.len(), delim).unwrap_or(text.len());
            // A JSON key reads as a name, its value as a string.
            let key = lang == Lang::Json && text[end..].trim_start().starts_with(':');
            spans.push(span(i..end, if key { Role::Function } else { Role::String }));
            i = end;
            continue;
        }
        let c = b[i];
        if c.is_ascii_digit() && (i == 0 || !ident(b[i - 1])) {
            let end = i + rest.bytes().take_while(|&x| ident(x) || x == b'.').count();
            spans.push(span(i..end, Role::Number));
            i = end;
            continue;
        }
        // CSS: a #colour and a number with its unit.
        if lang == Lang::Css && c == b'#' && b.get(i + 1).is_some_and(|x| x.is_ascii_hexdigit()) {
            let end = i + 1 + rest[1..].bytes().take_while(|x| x.is_ascii_alphanumeric()).count();
            spans.push(span(i..end, Role::Number));
            i = end;
            continue;
        }
        if lang == Lang::Shell && c == b'$' {
            let end = i + 1 + rest[1..].bytes().take_while(|&x| ident(x) || x == b'{' || x == b'}').count();
            spans.push(span(i..end, Role::Type));
            i = end;
            continue;
        }
        if ident(c) && (i == 0 || !ident(b[i - 1])) {
            let end = i + rest.bytes().take_while(|&x| ident(x) || (lang == Lang::Css && x == b'-')).count();
            let word = &text[i..end];
            let declared = matches!(last_word, "fn" | "def" | "function" | "func");
            last_word = word;
            let role = if def.keywords.contains(&word) {
                Some(Role::Keyword)
            } else if def.types.contains(&word)
                || (def.capitalized_types && word.as_bytes()[0].is_ascii_uppercase() && word.len() > 1)
            {
                Some(Role::Type)
            } else if declared
                || text[end..].starts_with('(')
                || (lang == Lang::Rust && text[end..].starts_with('!'))
            {
                Some(Role::Function)
            } else if lang == Lang::Css && text[end..].trim_start().starts_with(':') {
                Some(Role::Keyword)
            } else {
                None
            };
            if let Some(role) = role {
                spans.push(span(i..end, role));
            }
            i = end;
            continue;
        }
        i += rest.chars().next().map_or(1, char::len_utf8);
    }
    (spans, Code::Normal)
}

/// The end (past the closing delimiter) of a string in `text` whose content
/// starts at `from`, if it closes on this line. A backslash escapes.
fn find_close(text: &str, from: usize, delim: &str) -> Option<usize> {
    let b = text.as_bytes();
    let mut i = from;
    while i < b.len() {
        if b[i] == b'\\' {
            i += 2;
            continue;
        }
        if text[i..].starts_with(delim) {
            return Some(i + delim.len());
        }
        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each span as its text and role, for reading in an assertion.
    fn roles(syntax: Syntax, text: &str, state: State) -> (Vec<(String, Role)>, State) {
        let (spans, out) = line(syntax, text, state);
        let mut at = 0;
        for s in &spans {
            assert!(s.range.start >= at && s.range.end <= text.len() && !s.range.is_empty(), "{spans:?}");
            at = s.range.end;
        }
        (spans.into_iter().map(|s| (text[s.range].to_owned(), s.role)).collect(), out)
    }

    fn md(text: &str) -> Vec<(String, Role)> {
        roles(Syntax::Markdown, text, State::Normal).0
    }

    fn pairs(v: &[(&str, Role)]) -> Vec<(String, Role)> {
        v.iter().map(|(t, r)| (t.to_string(), *r)).collect()
    }

    #[test]
    fn markdown_headings_quotes_lists_and_rules() {
        use Role::*;
        assert_eq!(md("## Plans"), pairs(&[("## ", Markup), ("Plans", Heading(2))]));
        assert_eq!(md("#hashtag"), vec![], "no space: not a heading");
        assert_eq!(
            md("> said *so*"),
            pairs(&[("> ", Markup), ("said ", Quote), ("*", Markup), ("so", Emphasis), ("*", Markup)])
        );
        assert_eq!(md("- milk"), pairs(&[("- ", ListMarker)]));
        assert_eq!(md("  12. eggs"), pairs(&[("12. ", ListMarker)]));
        assert_eq!(md("- [x] done"), pairs(&[("- [x] ", Task)]));
        // Under another item too, and a number stays beside its box.
        assert_eq!(md("    - [ ] later"), pairs(&[("- [ ] ", Task)]));
        assert_eq!(md("1. [ ] first"), pairs(&[("1. ", ListMarker), ("[ ] ", Task)]));
        assert_eq!(md("- [ ]"), pairs(&[("- ", ListMarker)]));
        assert_eq!(md("---"), pairs(&[("---", Markup)]));
        assert_eq!(md("* * *"), pairs(&[("* * *", Markup)]));
    }

    #[test]
    fn markdown_emphasis_code_and_links() {
        use Role::*;
        assert_eq!(
            md("a **bold** and _it_ and ***both***"),
            pairs(&[
                ("**", Markup),
                ("bold", Strong),
                ("**", Markup),
                ("_", Markup),
                ("it", Emphasis),
                ("_", Markup),
                ("***", Markup),
                ("both", StrongEmphasis),
                ("***", Markup)
            ])
        );
        assert_eq!(md("snake_case_name and 2 * 3 * 4"), vec![], "not emphasis");
        assert_eq!(
            md("run `cargo **test**` now"),
            pairs(&[("`", Markup), ("cargo **test**", Code), ("`", Markup)])
        );
        assert_eq!(md("``a ` b``"), pairs(&[("``", Markup), ("a ` b", Code), ("``", Markup)]));
        assert_eq!(
            md("see [the plan](doc:12) or ![a cat](blob:ab)"),
            pairs(&[
                ("[", Markup),
                ("the plan", Link),
                ("](", Markup),
                ("doc:12", Url),
                (")", Markup),
                ("![", Markup),
                ("a cat", Link),
                ("](", Markup),
                ("blob:ab", Url),
                (")", Markup)
            ])
        );
        assert_eq!(md("at https://example.com/a, then"), pairs(&[("https://example.com/a", Link)]));
        assert_eq!(md("an *open emphasis"), vec![], "unclosed: plain");
        assert_eq!(md("café **naïve**"), pairs(&[("**", Markup), ("naïve", Strong), ("**", Markup)]));
    }

    #[test]
    fn a_fenced_block_is_highlighted_in_its_language_and_ends_at_its_fence() {
        use Role::*;
        let (open, state) = roles(Syntax::Markdown, "```rust", State::Normal);
        assert_eq!(open, pairs(&[("```rust", Markup)]));
        assert!(matches!(state, State::Fence { lang: Some(Lang::Rust), .. }));
        let (code, state) = roles(Syntax::Markdown, "let n = 1; // one", state);
        assert_eq!(
            code,
            pairs(&[
                ("let", Keyword),
                (" n = ", CodeBlock),
                ("1", Number),
                ("; ", CodeBlock),
                ("// one", Comment)
            ])
        );
        let (heading, state) = roles(Syntax::Markdown, "# not a heading", state);
        assert_eq!(heading, pairs(&[("# not a heading", CodeBlock)]), "inside a fence, Markdown isn't");
        let (close, state) = roles(Syntax::Markdown, "```", state);
        assert_eq!((close, state), (pairs(&[("```", Markup)]), State::Normal));
        // No language: plain monospaced code.
        let (_, state) = roles(Syntax::Markdown, "~~~~", State::Normal);
        assert_eq!(roles(Syntax::Markdown, "*x*", state).0, pairs(&[("*x*", CodeBlock)]));
        assert_eq!(roles(Syntax::Markdown, "~~~", state).1, state, "a shorter fence doesn't close it");
    }

    fn code(lang: Lang, text: &str) -> Vec<(String, Role)> {
        roles(Syntax::Code(lang), text, State::Normal).0
    }

    #[test]
    fn code_keywords_types_strings_numbers_calls_and_comments() {
        use Role::*;
        assert_eq!(
            code(Lang::Rust, "pub fn len(s: &str) -> usize { s.len() } // bytes"),
            pairs(&[
                ("pub", Keyword),
                ("fn", Keyword),
                ("len", Function),
                ("str", Type),
                ("usize", Type),
                ("len", Function),
                ("// bytes", Comment)
            ])
        );
        assert_eq!(
            code(Lang::Rust, "let c = 'x'; fn f<'a>(v: Vec<u8>) { println!(\"{}\\\"\", 0x1F); }"),
            pairs(&[
                ("let", Keyword),
                ("'x'", String),
                ("fn", Keyword),
                ("f", Function),
                ("'a", Type),
                ("Vec", Type),
                ("u8", Type),
                ("println", Function),
                ("\"{}\\\"\"", String),
                ("0x1F", Number)
            ])
        );
        assert_eq!(
            code(Lang::Python, "def go(n): return n > 1  # yes"),
            pairs(&[
                ("def", Keyword),
                ("go", Function),
                ("return", Keyword),
                ("1", Number),
                ("# yes", Comment)
            ])
        );
        assert_eq!(
            code(Lang::Json, r#"{"name": "Ada", "age": 36, "ok": true}"#),
            pairs(&[
                ("\"name\"", Function),
                ("\"Ada\"", String),
                ("\"age\"", Function),
                ("36", Number),
                ("\"ok\"", Function),
                ("true", Keyword)
            ])
        );
        assert_eq!(
            code(Lang::Shell, "echo \"$HOME\" # where"),
            pairs(&[("echo", Keyword), ("\"$HOME\"", String), ("# where", Comment)])
        );
        assert_eq!(code(Lang::Shell, "ls a#b"), vec![], "# inside a word isn't a comment");
        assert_eq!(code(Lang::Css, "a { color: #fff; }"), pairs(&[("color", Keyword), ("#fff", Number)]));
        assert_eq!(code(Lang::Go, "func main() {}"), pairs(&[("func", Keyword), ("main", Function)]));
        assert_eq!(
            code(Lang::TypeScript, "const x: number = y ?? 2"),
            pairs(&[("const", Keyword), ("number", Type), ("2", Number)])
        );
    }

    #[test]
    fn block_comments_and_multiline_strings_carry_over_lines() {
        use Role::*;
        let rust = Syntax::Code(Lang::Rust);
        let (a, s) = roles(rust, "let x = 1; /* starts", State::Normal);
        assert_eq!(a.last().unwrap(), &("/* starts".to_owned(), Comment));
        assert_eq!(s, State::Code(super::Code::Comment));
        let (b, s) = roles(rust, "still in it", s);
        assert_eq!((b, s), (pairs(&[("still in it", Comment)]), State::Code(super::Code::Comment)));
        let (c, s) = roles(rust, "ends */ fn", s);
        assert_eq!((c, s), (pairs(&[("ends */", Comment), ("fn", Keyword)]), State::Normal));

        let py = Syntax::Code(Lang::Python);
        let (_, s) = roles(py, "doc = \"\"\"First", State::Normal);
        assert_eq!(s, State::Code(super::Code::String(0)));
        assert_eq!(roles(py, "def not_code", s).0, pairs(&[("def not_code", String)]));
        let (d, s) = roles(py, "end\"\"\" + x", s);
        assert_eq!((d, s), (pairs(&[("end\"\"\"", String)]), State::Normal));

        let js = Syntax::Code(Lang::JavaScript);
        let (_, s) = roles(js, "const t = `a", State::Normal);
        assert_eq!(roles(js, "b` + 1", s), (pairs(&[("b`", String), ("1", Number)]), State::Normal));
    }

    #[test]
    fn names_pick_syntaxes() {
        assert_eq!(Syntax::named("markdown"), Some(Syntax::Markdown));
        assert_eq!(Syntax::named("RS"), Some(Syntax::Code(Lang::Rust)));
        assert_eq!(Syntax::named("tsx"), Some(Syntax::Code(Lang::TypeScript)));
        assert_eq!(Syntax::named("cobol"), None);
    }
    #[test]
    fn comments_and_quoted_text_by_language() {
        let code = |l| Syntax::Code(l);
        assert_eq!(code(Lang::Rust).comment(), Some(("//", "")));
        assert_eq!(code(Lang::Python).comment(), Some(("#", "")));
        assert_eq!(code(Lang::Css).comment(), Some(("/*", "*/")));
        assert_eq!(code(Lang::Json).comment(), None);
        assert_eq!(Syntax::Markdown.comment(), Some(("<!--", "-->")));
        let q = code(Lang::Rust).quoted("f(\")\") // (\nx").unwrap();
        let shown: String = q.iter().map(|&b| if b { 'q' } else { '.' }).collect();
        assert_eq!(shown, "..qqq..qqqq..");
        assert_eq!(Syntax::Markdown.quoted("(x)"), None);
    }
}
