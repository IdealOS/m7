//! What a formula can call cells by, other than where they are: names a workbook gives
//! (`TaxRate`), columns of its tables (`Costs[Amount]`), and the sheet's own name before a
//! cell (`Quote!B4`). Sheets has no names, so formulas come with the cells instead.

use std::collections::HashMap;

use ooxml::Element;

use crate::read::{letters, place};

/// The longest a formula gets this way, and how many names deep it goes.
const LONGEST: usize = 4_000;
const DEEPEST: usize = 8;

pub struct Names<'a> {
    /// The name of the sheet whose formulas these are.
    sheet: String,
    /// What each name stands for, by the name in lower case.
    given: HashMap<String, String>,
    tables: &'a HashMap<String, Table>,
}

/// A table, on any of the sheets.
pub struct Table {
    sheet: String,
    /// The first and last rows with things in them, not headings or totals.
    top: u32,
    bottom: u32,
    left: u32,
    columns: Vec<String>,
}

impl<'t> Names<'t> {
    /// Those of `book` that sheet `index`, called `sheet`, can use, and all its `tables`.
    pub fn of(book: &Element, index: usize, sheet: &str, tables: &'t HashMap<String, Table>) -> Names<'t> {
        let all = || book.child("definedNames").into_iter().flat_map(|d| d.all("definedName"));
        let mut given = HashMap::new();
        // A sheet's own go before the workbook's.
        for own in [false, true] {
            for n in all().filter(|n| n.attr("localSheetId").is_some() == own) {
                let here = n.attr("localSheetId").is_none_or(|i| i.parse() == Ok(index));
                if let (true, Some(name)) = (here, n.attr("name")) {
                    given.insert(name.to_lowercase(), n.text.trim().to_owned());
                }
            }
        }
        Names { sheet: sheet.to_owned(), given, tables }
    }

    /// `formula`, in a cell of row `row`, with cells for all the names it can be.
    pub fn plain(&self, formula: &str, row: u32) -> String {
        self.expanded(formula, row, 0)
    }

    fn expanded(&self, formula: &str, row: u32, deep: usize) -> String {
        let mut out = String::with_capacity(formula.len());
        let mut rest = formula;
        while let Some(c) = rest.chars().next() {
            if out.len() > LONGEST {
                return formula.to_owned();
            }
            let before = out.chars().last();
            match c {
                '"' => {
                    let end = quoted(rest, '"');
                    out += &rest[..end];
                    rest = &rest[end..];
                }
                '\'' => {
                    let end = quoted(rest, '\'');
                    let name = rest[1..end].trim_end_matches('\'').replace("''", "'");
                    let after = rest[end..].strip_prefix('!');
                    match after {
                        Some(after) if name.eq_ignore_ascii_case(&self.sheet) && before != Some(':') => {
                            rest = after
                        }
                        _ => {
                            out += &rest[..end];
                            rest = &rest[end..];
                        }
                    }
                }
                c if c.is_alphabetic() || c == '_' || c == '\\' => {
                    let end = rest
                        .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '.' | '\\')))
                        .unwrap_or(rest.len());
                    let (word, after) = rest.split_at(end);
                    // Part of a cell's place, or of something on another sheet.
                    let part = matches!(before, Some('$' | '!' | '\''));
                    let next = after.chars().next();
                    if next == Some('!') && word.eq_ignore_ascii_case(&self.sheet) && before != Some(':') {
                        rest = &after[1..];
                    } else if part || matches!(next, Some('!' | '(' | '$')) {
                        out += word;
                        rest = after;
                    } else {
                        let (said, after) = self.stands_for(word, after, row, deep);
                        out += &said;
                        rest = after;
                    }
                }
                // The rest of a number's or a place's digits.
                c if c.is_ascii_digit() => {
                    let end =
                        rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '.')).unwrap_or(rest.len());
                    out += &rest[..end];
                    rest = &rest[end..];
                }
                c => {
                    out.push(c);
                    rest = &rest[c.len_utf8()..];
                }
            }
        }
        out
    }

    /// What `word` stands for, or itself, and what's left of the formula `after` it.
    fn stands_for<'a>(&self, word: &str, after: &'a str, row: u32, deep: usize) -> (String, &'a str) {
        let key = word.to_lowercase();
        if let Some(t) = self.tables.get(&key) {
            let inside = after.strip_prefix('[').and_then(|_| closing(after));
            let here = t.sheet.eq_ignore_ascii_case(&self.sheet);
            let cells = |inside: &str| {
                let c = t.cells(inside, here.then_some(row))?;
                Some(if here { c } else { format!("'{}'!{c}", t.sheet.replace('\'', "''")) })
            };
            let cells = match inside {
                Some(end) => cells(&after[1..end]).map(|c| (c, &after[end + 1..])),
                None => cells("").map(|c| (c, after)),
            };
            return cells.unwrap_or((word.to_owned(), after));
        }
        match self.given.get(&key).filter(|_| deep < DEEPEST) {
            Some(is) => {
                let is = self.expanded(is, row, deep + 1);
                let cells =
                    is.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '$' | ':' | '.' | '!' | '_'));
                (if cells || one_call(&is) { is } else { format!("({is})") }, after)
            }
            None => (word.to_owned(), after),
        }
    }
}

impl Table {
    /// The table `t` on the sheet called `sheet`, with its own name in lower case.
    pub fn named(t: &Element, sheet: &str) -> Option<(String, Table)> {
        let name = t.attr("displayName").or(t.attr("name"))?;
        Some((name.to_lowercase(), Table::of(t, sheet)?))
    }

    fn of(t: &Element, sheet: &str) -> Option<Table> {
        let (from, to) = t.attr("ref")?.split_once(':')?;
        let ((top, left), (bottom, _)) = (place(from)?, place(to)?);
        let rows = |name: &str, usual| t.attr(name).and_then(|v| v.parse().ok()).unwrap_or(usual);
        let (top, bottom) =
            (top.checked_add(rows("headerRowCount", 1))?, bottom.checked_sub(rows("totalsRowCount", 0))?);
        let names = t.child("tableColumns")?.all("tableColumn").map(|c| c.attr("name").unwrap_or_default());
        // A line's end in a heading is written so.
        let columns = names.map(|n| n.replace("_x000a_", "\n").to_lowercase()).collect();
        (top <= bottom).then_some(Table { sheet: sheet.to_owned(), top, bottom, left, columns })
    }

    /// The cells `inside` its brackets means: `Amount`, `[#This Row],[Amount]`, `[From]:[To]`,
    /// or nothing for them all. Not headings or totals. `row` is the formula's, if it's on the
    /// same sheet.
    fn cells(&self, inside: &str, row: Option<u32>) -> Option<String> {
        let (this_row, inside) = match inside.strip_prefix("[#This Row]") {
            Some(rest) => (true, rest.strip_prefix(',').unwrap_or(rest)),
            None => (false, inside.strip_prefix("[#Data],").unwrap_or(inside)),
        };
        let column = |name: &str| {
            let name = name.trim();
            let name = name.strip_prefix('[').unwrap_or(name);
            let name = name.strip_suffix(']').filter(|n| !n.ends_with('\'')).unwrap_or(name);
            // `'` is before each character that means something there.
            let name = name.replace("''", "\0").replace('\'', "").replace('\0', "'").to_lowercase();
            self.columns.iter().position(|c| *c == name).map(|i| self.left + i as u32)
        };
        let (from, to) = if inside.is_empty() {
            (self.left, self.left + self.columns.len().checked_sub(1)? as u32)
        } else if let Some((from, to)) = inside.split_once("]:[") {
            (column(from)?, column(to)?)
        } else {
            let one = column(inside)?;
            (one, one)
        };
        let (from, to) = (letters(from), letters(to));
        Some(if !this_row {
            format!("${from}${}:${to}${}", self.top + 1, self.bottom + 1)
        } else {
            let row = row.filter(|r| (self.top..=self.bottom).contains(r))? + 1;
            if from == to { format!("${from}{row}") } else { format!("${from}{row}:${to}{row}") }
        })
    }
}

/// Whether `f` is one function and what it's given, which needs no brackets round it.
fn one_call(f: &str) -> bool {
    let Some((name, given)) = f.split_once('(') else { return false };
    let mut open = 1;
    let end = given.find(|c| {
        open += i32::from(c == '(') - i32::from(c == ')');
        open == 0
    });
    let plain = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.');
    plain && !given.contains(['"', '\'']) && end == Some(given.len() - 1)
}

/// Where the text in `mark`s that `s` starts with ends. A doubled one is part of it.
fn quoted(s: &str, mark: char) -> usize {
    let mut at = 1;
    while let Some(i) = s[at..].find(mark) {
        at += i + 1;
        if !s[at..].starts_with(mark) {
            return at;
        }
        at += 1;
    }
    s.len()
}

/// Where the bracket `s` starts with is closed.
fn closing(s: &str) -> Option<usize> {
    let (mut open, mut skip) = (0, false);
    for (i, c) in s.char_indices() {
        match c {
            _ if skip => skip = false,
            '\'' => skip = true,
            '[' => open += 1,
            ']' => {
                open -= 1;
                if open == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_the_cells_they_stand_for() {
        let xml = |s: &str| Element::parse(s.as_bytes()).unwrap();
        let book = xml(r#"<workbook><definedNames>
            <definedName name="Rate">Quote!$B$1</definedName><definedName name="Rate" localSheetId="1">Other!$Z$9</definedName>
            <definedName name="Total">SUM(Costs[Amount])</definedName><definedName name="Twice">Total*2</definedName>
            <definedName name="Round">Round+1</definedName><definedName name="Far">Other!$A$1</definedName>
            </definedNames></workbook>"#);
        let table = xml(r#"<table displayName="Costs" ref="B4:D9" totalsRowCount="1"><tableColumns>
            <tableColumn name="Item"/><tableColumn name="Amount"/><tableColumn name="Tax [%]"/></tableColumns></table>"#);
        let tables = Table::named(&table, "Quote").into_iter().collect();
        let n = Names::of(&book, 0, "Quote", &tables);
        let is = |f: &str| n.plain(f, 5);
        assert_eq!(is("A1*rate"), "A1*$B$1");
        assert_eq!(is("Total"), "SUM($C$5:$C$8)");
        assert_eq!(is("Total-Total/2"), "SUM($C$5:$C$8)-SUM($C$5:$C$8)/2");
        assert_eq!(is("Twice^2"), "(SUM($C$5:$C$8)*2)^2");
        assert_eq!(is("SUM(Costs[Tax '[%']])"), "SUM($D$5:$D$8)");
        assert_eq!(is("Costs[[#This Row],[Amount]]*Costs[[#This Row],[Tax '[%']]]"), "$C6*$D6");
        assert_eq!(is("SUM(Costs[[Item]:[Amount]])+ROWS(Costs)"), "SUM($B$5:$C$8)+ROWS($B$5:$D$8)");
        assert_eq!(is("Quote!A1+'quote'!$B$2+Other!Rate"), "A1+$B$2+Other!Rate");
        assert_eq!(is("SUM(First:Quote!A1)"), "SUM(First:Quote!A1)");
        assert_eq!(
            is("\"Rate is \"\"Rate\"\"\"&Rate(1)&1E5&$A$1"),
            "\"Rate is \"\"Rate\"\"\"&Rate(1)&1E5&$A$1"
        );
        // What it has nothing for stays, and isn't a formula Sheets can read.
        assert_eq!(is("Costs[Nothing]+Costs[#Totals]+Far"), "Costs[Nothing]+Costs[#Totals]+Other!$A$1");
        // Another sheet's has its name before it.
        let other = Names::of(&book, 1, "Bob's", &tables);
        assert_eq!(other.plain("SUM(Costs[Amount])*Rate", 5), "SUM('Quote'!$C$5:$C$8)*Other!$Z$9");
        assert_eq!(other.plain("Costs[[#This Row],[Amount]]", 5), "Costs[[#This Row],[Amount]]");
        assert_eq!(n.plain("Costs[[#This Row],[Amount]]", 20), "Costs[[#This Row],[Amount]]");
        // Neither one that's itself, nor odd ends, goes on for ever.
        assert!(is("Round").len() <= LONGEST + 100);
        for odd in ["'", "\"", "Costs[", "Costs[[", "'x'!", "é!A1", "Costs['"] {
            is(odd);
        }
    }
}
