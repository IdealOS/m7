//! Type-ahead search (`find`): what a search box that answers every keystroke
//! needs, which [`Store::search`] isn't built for.
//!
//! - **Titles first.** `titles` is a small FTS5 table of each live document's
//!   title (see [`title_of`]) with prefix indexes, so even a one-letter prefix is
//!   quick, and a contact named "Jo" ranks above every email that says "jo".
//! - **Then bodies,** from `fts`, once the prefix is long enough to rank quickly
//!   ([`FIND_BODY_MIN_CHARS`]).
//! - **Small answers:** a title, a snippet around the first match and the fields
//!   asked for, never the whole document (an Email averages tens of KB).

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::{Error, Result, Store, bodies, loro_json};
use protocol::db::{FIND_BODY_MIN_CHARS, FindParams, Hit, MAX_FIND_LIMIT, Matched};

/// The table, created by migration 10. Documents there already get their
/// titles a batch at a time after opening ([`Store::fill_titles`]), from
/// `titles_from`: reading every document's JSON took 30 to 40 s on the Pi, too
/// long for dbd to answer nothing.
pub const SCHEMA: &str = "CREATE VIRTUAL TABLE titles USING fts5 (
        title, content='', contentless_delete=1, prefix='1 2 3'
    );
    INSERT INTO meta (key, value) VALUES ('titles_from', 0);";

/// Most documents, and about the most bytes of their JSON, [`Store::fill_titles`]
/// reads at a time. Bytes are what take the time: some emails are close to a
/// megabyte, and a Pi reads its SD card at about 12 MB/s, so 32 documents at a
/// time once took 1.3 s; 256 KB is about 20 ms.
pub const FILL_BATCH: usize = 64;
pub const FILL_BATCH_BYTES: usize = 256 * 1024;

/// Hits `find` returns unless asked for another number.
pub const DEFAULT_LIMIT: u32 = 20;

/// Longest snippet, in characters, and how much of it comes before the match.
const SNIPPET_CHARS: usize = 100;
const SNIPPET_BEFORE: usize = 30;

/// Fields that hold markup, not words to show (an Email's HTML body).
const NOT_SNIPPETS: &[&str] = &["html", "htmlTree", "htmlImages"];

/// The fields a title comes from, in order of preference.
#[derive(Deserialize)]
struct TitleFields<'a> {
    #[serde(borrow, default)]
    title: Option<MaybeStr<'a>>,
    #[serde(borrow, default)]
    name: Option<MaybeStr<'a>>,
    #[serde(borrow, default)]
    subject: Option<MaybeStr<'a>>,
    #[serde(borrow, default)]
    key: Option<MaybeStr<'a>>,
}

/// A field that may hold a string, or anything else (skipped without being read
/// into memory).
#[derive(Deserialize)]
#[serde(untagged)]
enum MaybeStr<'a> {
    Str(std::borrow::Cow<'a, str>),
    Other(serde::de::IgnoredAny),
}

impl TitleFields<'_> {
    fn title(self) -> Option<String> {
        [self.title, self.name, self.subject, self.key].into_iter().flatten().find_map(|f| match f {
            MaybeStr::Str(s) if !s.is_empty() => Some(s.into_owned()),
            _ => None,
        })
    }
}

/// The fields a title comes from, in order of preference.
const TITLES: [&str; 4] = ["title", "name", "subject", "key"];

/// A document's title: the first of its `title`, `name`, `subject` and `key`
/// fields that is a non-empty string.
pub fn title_of(data: &Map<String, Value>) -> Option<&str> {
    TITLES.into_iter().find_map(|k| data.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()))
}

/// Write document `row`'s title row (after removing its old one, if `replace`).
pub(crate) fn write(tx: &Transaction, row: i64, data: &Value, replace: bool) -> Result<()> {
    if replace {
        delete(tx, row)?;
    }
    if let Some(title) = data.as_object().and_then(title_of) {
        tx.execute("INSERT INTO titles (rowid, title) VALUES (?1, ?2)", params![row, title])?;
    }
    Ok(())
}

pub(crate) fn delete(tx: &Transaction, row: i64) -> Result<()> {
    tx.execute("DELETE FROM titles WHERE rowid = ?1", [row])?;
    Ok(())
}

/// Give the documents from row `from` on their title rows (replacing any they
/// have), up to `batch` of them or until about `bytes` of their JSON has been
/// read. The next row to start from, or `None` when there are no more. Reads
/// only each document's title fields, so a database of large emails doesn't
/// fill memory.
pub fn fill_batch(tx: &Transaction, from: i64, batch: usize, bytes: usize) -> Result<Option<i64>> {
    let mut read =
        tx.prepare_cached("SELECT doc, json FROM doc_json WHERE doc >= ?1 ORDER BY doc LIMIT ?2")?;
    let mut rows = read.query(params![from, batch as i64])?;
    let (mut n, mut read_bytes) = (0, 0);
    while let Some(r) = rows.next()? {
        let row: i64 = r.get(0)?;
        let json = r.get_ref(1)?.as_str().map_err(rusqlite::Error::from)?;
        delete(tx, row)?;
        if let Ok(fields) = serde_json::from_str::<TitleFields>(json)
            && let Some(title) = fields.title()
        {
            tx.execute("INSERT INTO titles (rowid, title) VALUES (?1, ?2)", params![row, title])?;
        }
        n += 1;
        read_bytes += json.len();
        if n == batch || read_bytes >= bytes {
            return Ok(Some(row + 1));
        }
    }
    Ok(None)
}

/// SQL: `j` isn't a page of a PDF that was deleted, whose words stay for an undo (see
/// `pages`).
macro_rules! pdf_is_here {
    () => {
        "(j.type != 'DocumentText' OR EXISTS (
            SELECT 1 FROM links l JOIN documents pdf ON pdf.id = l.dst
            WHERE l.src = j.doc AND l.path = 'document' AND pdf.deleted IS NULL))"
    };
}

impl Store {
    /// Whether some documents may still lack title rows (see [`SCHEMA`]):
    /// `find` answers without them until [`Store::fill_titles`] is done.
    pub fn titles_to_fill(&self) -> Result<bool> {
        let from: Option<i64> = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = 'titles_from'", [], |r| r.get(0))
            .optional()?;
        Ok(from.is_some())
    }

    /// Give up to `batch` more documents their title rows (fewer if they're
    /// big: see [`FILL_BATCH_BYTES`]). False once every document has them.
    pub fn fill_titles(&mut self, batch: usize) -> Result<bool> {
        let tx = crate::write_tx(&mut self.conn)?;
        let from: Option<i64> =
            tx.query_row("SELECT value FROM meta WHERE key = 'titles_from'", [], |r| r.get(0)).optional()?;
        let Some(from) = from else { return Ok(false) };
        let next = fill_batch(&tx, from, batch, FILL_BATCH_BYTES)?;
        match next {
            Some(next) => tx.execute("UPDATE meta SET value = ?1 WHERE key = 'titles_from'", [next])?,
            None => tx.execute("DELETE FROM meta WHERE key = 'titles_from'", [])?,
        };
        tx.commit()?;
        Ok(next.is_some())
    }
}

/// The words of a `find` query, and whether the last is a prefix.
#[derive(Debug, PartialEq)]
struct Words {
    words: Vec<String>,
    prefix: bool,
}

impl Words {
    fn parse(text: &str) -> Option<Words> {
        let words: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
        let prefix = !text.ends_with(char::is_whitespace);
        (!words.is_empty()).then_some(Words { words, prefix })
    }

    /// As an FTS5 query: each word quoted, so `AND`, `"` and `*` in it are
    /// just text, and the last followed by `*` if it's a prefix.
    fn fts(&self) -> String {
        let last = self.words.len() - 1;
        let quoted = self.words.iter().enumerate().map(|(i, w)| {
            let star = if i == last && self.prefix { "*" } else { "" };
            format!("\"{}\"{star}", w.replace('"', "\"\""))
        });
        quoted.collect::<Vec<_>>().join(" ")
    }

    /// Whether to look beyond titles: the prefix (or with none, the whole
    /// text) has [`FIND_BODY_MIN_CHARS`] letters or digits.
    fn search_bodies(&self) -> bool {
        let alnum = |w: &String| w.chars().filter(|c| c.is_alphanumeric()).count();
        let n = if self.prefix {
            alnum(self.words.last().expect("words"))
        } else {
            self.words.iter().map(alnum).sum()
        };
        n >= FIND_BODY_MIN_CHARS
    }

    /// The words lowercased, for finding where a snippet starts.
    fn lowercase(&self) -> Vec<String> {
        self.words.iter().map(|w| w.to_lowercase()).filter(|w| !w.is_empty()).collect()
    }
}

impl Store {
    /// Documents for a search box as the user types: those whose title matches,
    /// best first, then those matching anywhere (see [`FindParams`]).
    pub fn find(&self, p: &FindParams) -> Result<Vec<Hit>> {
        find_in(&self.conn, p, Bounds::NONE)
    }

    /// [`Store::find`] within `bounds`.
    pub fn find_within(&self, p: &FindParams, bounds: Bounds) -> Result<Vec<Hit>> {
        find_in(&self.conn, p, bounds)
    }

    /// Documents containing every word of `text`, best matches first, optionally
    /// only of `doc_type`: each one's title, a snippet and `fields` of its data.
    pub fn search(
        &self,
        text: &str,
        doc_type: Option<&str>,
        limit: u32,
        fields: &[String],
    ) -> Result<Vec<Hit>> {
        self.search_within(text, doc_type, limit, fields, Bounds::NONE)
    }

    /// [`Store::search`] within `bounds`.
    pub fn search_within(
        &self,
        text: &str,
        doc_type: Option<&str>,
        limit: u32,
        fields: &[String],
        bounds: Bounds,
    ) -> Result<Vec<Hit>> {
        let Some(words) = crate::query::fts_words(text) else { return Ok(Vec::new()) };
        let limit = limit.min(protocol::db::MAX_QUERY_LIMIT);
        let mut stmt = self.conn.prepare_cached(concat!(
            "SELECT fts.rowid FROM fts JOIN doc_json j ON j.doc = fts.rowid
                 WHERE fts MATCH ?1 AND (?2 IS NULL OR j.type = ?2) AND ",
            pdf_is_here!(),
            " ORDER BY fts.rank LIMIT ?3"
        ))?;
        let rows = stmt.query_map(params![words, doc_type, limit], |r| Ok((r.get(0)?, Matched::Body)))?;
        let found: Vec<(i64, Matched)> = rows.collect::<rusqlite::Result<_>>()?;
        let lower: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
        read_hits(&self.conn, &found, &lower, fields, bounds)
    }
}

/// Which documents found may be read, and how much of them.
#[derive(Clone, Copy)]
pub struct Bounds<'a> {
    /// Whether the document with this id may be in the answer. The others are left out
    /// before anything of them is kept.
    pub allowed: &'a dyn Fn(&str) -> bool,
    /// Past this many bytes of `fields` and titles it's [`Error::TooBig`].
    pub most: usize,
}

impl Bounds<'_> {
    pub const NONE: Bounds<'static> = Bounds { allowed: &|_| true, most: usize::MAX };
}

/// [`Store::find`] on any connection with the store's tables, for `find-bench`,
/// which reads a live database through an attached copy.
pub fn find_in(conn: &Connection, p: &FindParams, bounds: Bounds) -> Result<Vec<Hit>> {
    let Some(words) = Words::parse(&p.text) else { return Ok(Vec::new()) };
    let limit = p.limit.unwrap_or(DEFAULT_LIMIT).min(MAX_FIND_LIMIT);
    let fts = words.fts();
    let types = (!p.types.is_empty()).then(|| serde_json::to_string(&p.types).expect("strings serialize"));
    let mut found: Vec<(i64, Matched)> = Vec::new();
    let run = |sql: &str, matched: Matched, found: &mut Vec<(i64, Matched)>| -> Result<()> {
        let want = limit as usize - found.len();
        if want == 0 {
            return Ok(());
        }
        let mut stmt = conn.prepare_cached(sql)?;
        // Asks for as many more as were found already, which bodies may repeat.
        let most = (want + found.len()) as i64;
        let rows = stmt.query_map(params![fts, types, most, p.archived], |r| r.get::<_, i64>(0))?;
        for row in rows {
            let row = row?;
            if found.len() < limit as usize && !found.iter().any(|(r, _)| *r == row) {
                found.push((row, matched));
            }
        }
        Ok(())
    };
    run(
        "SELECT titles.rowid FROM titles JOIN doc_json j ON j.doc = titles.rowid
         WHERE titles MATCH ?1 AND (?2 IS NULL OR j.type IN (SELECT value FROM json_each(?2)))
             AND (?4 OR j.type != 'TextDocument' OR j.json ->> '$.archived' IS NOT 1)
         ORDER BY titles.rank LIMIT ?3",
        Matched::Title,
        &mut found,
    )?;
    if words.search_bodies() {
        run(
            concat!(
                "SELECT fts.rowid FROM fts JOIN doc_json j ON j.doc = fts.rowid
                 WHERE fts MATCH ?1 AND (?2 IS NULL OR j.type IN (SELECT value FROM json_each(?2)))
                     AND (?4 OR j.type != 'TextDocument' OR j.json ->> '$.archived' IS NOT 1) AND ",
                pdf_is_here!(),
                " ORDER BY fts.rank LIMIT ?3"
            ),
            Matched::Body,
            &mut found,
        )?;
    }
    let lower = words.lowercase();
    let mut hits = read_hits(conn, &found, &lower, &p.fields, bounds)?;
    // Titles that start with what was typed first ("di": "Dinner with Sam"
    // before "Jo Dinsmore"), otherwise in rank order. Title hits come before
    // body hits, and a stable sort keeps them there.
    let first = lower.first().map(String::as_str).unwrap_or_default();
    hits.sort_by_key(|h| match h.matched {
        Matched::Title => !h.title.as_deref().is_some_and(|t| starts_with_lowercase(t, first)) as u8,
        Matched::Body => 2,
    });
    Ok(hits)
}

/// The documents `found` (row numbers, and where each matched) as hits, in that
/// order, with `fields` of their data. SQLite picks the parts out, so an email's
/// HTML is never parsed or copied here.
fn read_hits(
    conn: &Connection,
    found: &[(i64, Matched)],
    lower: &[String],
    fields: &[String],
    bounds: Bounds,
) -> Result<Vec<Hit>> {
    let mut sql = String::from("SELECT d.id, d.type, d.updated");
    for f in TITLES {
        sql.push_str(&format!(", IIF(json_type(j.json, '$.{f}') = 'text', j.json ->> '$.{f}', NULL)"));
    }
    let markup: String = NOT_SNIPPETS.iter().map(|f| format!(", '$.{f}'")).collect();
    sql.push_str(&format!(", IIF(?2, json_remove(j.json{markup}), NULL)"));
    // Words kept apart from the JSON copy.
    let apart: Vec<&String> =
        bodies::fields().iter().filter(|f| !NOT_SNIPPETS.contains(&f.as_str())).collect();
    for f in &apart {
        sql.push_str(&format!(", IIF(?2, {} -> '$.{f}', NULL)", bodies::json_with("j", f)));
    }
    let first_apart = 3 + TITLES.len() + 1;
    let first_field = first_apart + apart.len();
    let picks = crate::query::picks(fields);
    if picks {
        for f in fields {
            sql.push_str(&format!(", {} -> '$.{f}'", bodies::json_with("j", f)));
        }
    } else {
        let whole = if fields.is_empty() { "NULL, NULL".into() } else { bodies::whole_columns("j") };
        sql.push_str(&format!(", {whole}"));
    }
    sql.push_str(" FROM documents d JOIN doc_json j ON j.doc = d.doc WHERE d.doc = ?1");
    let mut stmt = conn.prepare_cached(&sql)?;
    let mut hits = Vec::with_capacity(found.len());
    let mut bytes = 0;
    for &(row, matched) in found {
        let mut rows = stmt.query(params![row, matched == Matched::Body])?;
        let Some(r) = rows.next()? else { continue };
        if !(bounds.allowed)(r.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?) {
            continue;
        }
        let mut title = None;
        for i in 0..TITLES.len() {
            title = title.or(r.get::<_, Option<String>>(3 + i)?.filter(|s| !s.is_empty()));
        }
        let words = r.get_ref(3 + TITLES.len())?.as_str_or_null().map_err(rusqlite::Error::from)?;
        let column = |i: usize| -> Result<Option<Value>> {
            let json = r.get_ref(i)?.as_str_or_null().map_err(rusqlite::Error::from)?;
            Ok(json.and_then(|j| serde_json::from_str(j).ok()))
        };
        let mut said: Option<Map<String, Value>> = words.and_then(|json| serde_json::from_str(json).ok());
        if let Some(said) = &mut said {
            for (i, f) in apart.iter().enumerate() {
                said.extend(column(first_apart + i)?.map(|v| (f.to_string(), v)));
            }
        }
        let snippet = said.and_then(|said| snippet(&said, lower));
        let mut data = Map::new();
        if picks {
            for (i, f) in fields.iter().enumerate() {
                let text = r.get_ref(first_field + i)?.as_str_or_null().map_err(rusqlite::Error::from)?;
                bytes += text.map_or(0, str::len);
                if bytes > bounds.most {
                    break;
                }
                data.extend(column(first_field + i)?.map(|v| (f.clone(), v)));
            }
        } else if let Some(json) = r.get_ref(first_field)?.as_str_or_null().map_err(rusqlite::Error::from)? {
            let apart = r.get_ref(first_field + 1)?.as_blob_or_null().map_err(rusqlite::Error::from)?;
            let mut whole = bodies::whole(json, apart)?;
            data.extend(fields.iter().filter_map(|f| whole.remove_entry(f)));
            bytes += serde_json::to_string(&data).map_or(0, |s| s.len());
        }
        bytes += title.as_ref().map_or(0, String::len);
        if bytes > bounds.most {
            return Err(Error::TooBig { most: bounds.most });
        }
        let (id, doc_type, updated) = (r.get(0)?, r.get(1)?, r.get(2)?);
        hits.push(Hit { id, doc_type, updated, matched, title, snippet, data });
    }
    Ok(hits)
}

/// A short piece of `data`'s text around the first place one of `words` starts
/// a word, ignoring case; `None` if none does (a match FTS5 made by folding
/// accents, say).
fn snippet(data: &Map<String, Value>, words: &[String]) -> Option<String> {
    let mut strings = Vec::new();
    for (k, v) in data {
        if !NOT_SNIPPETS.contains(&k.as_str()) {
            loro_json::strings(v, &mut strings);
        }
    }
    strings.iter().find_map(|s| {
        let at = word_start(s, words)?;
        Some(around(s, at))
    })
}

/// The byte offset of the first word in `s` that starts with one of `words`
/// (lowercase), ignoring case.
fn word_start(s: &str, words: &[String]) -> Option<usize> {
    let mut prev_alnum = false;
    for (i, c) in s.char_indices() {
        if !prev_alnum && c.is_alphanumeric() && words.iter().any(|w| starts_with_lowercase(&s[i..], w)) {
            return Some(i);
        }
        prev_alnum = c.is_alphanumeric();
    }
    None
}

fn starts_with_lowercase(s: &str, word: &str) -> bool {
    let mut lower = s.chars().flat_map(char::to_lowercase);
    word.chars().all(|w| lower.next() == Some(w))
}

/// Up to [`SNIPPET_CHARS`] characters of `s` around byte `at`, starting at a
/// word, with runs of white space made one space and "…" where it was cut.
fn around(s: &str, at: usize) -> String {
    let before: Vec<(usize, char)> = s[..at].char_indices().collect();
    let mut start = before.len().saturating_sub(SNIPPET_BEFORE);
    if start > 0 {
        // Start at a word: after the first space in the part kept, if there is one.
        if let Some(space) = before[start..].iter().position(|(_, c)| c.is_whitespace()) {
            start += space + 1;
        }
    }
    let from = before.get(start).map_or(at, |(i, _)| *i);
    let mut out = String::new();
    if from > 0 {
        out.push('…');
    }
    let mut chars = 0;
    let mut space = false;
    let mut rest = s[from..].chars();
    for c in rest.by_ref() {
        if c.is_whitespace() {
            space = !out.is_empty() && !out.ends_with('…');
            continue;
        }
        if space {
            if chars + 1 >= SNIPPET_CHARS {
                break;
            }
            out.push(' ');
            chars += 1;
            space = false;
        }
        out.push(c);
        chars += 1;
        if chars >= SNIPPET_CHARS {
            break;
        }
    }
    if rest.any(|c| !c.is_whitespace()) {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_quote_and_star_the_prefix() {
        let w = Words::parse("dinner wi").unwrap();
        assert_eq!(w.fts(), r#""dinner" "wi"*"#);
        assert!(!w.search_bodies());
        let w = Words::parse("dinner with ").unwrap();
        assert_eq!(w.fts(), r#""dinner" "with""#);
        assert!(w.search_bodies());
        assert_eq!(Words::parse("say \"hi\" AND*").unwrap().fts(), r#""say" """hi""" "AND*"*"#);
        assert!(Words::parse("  ").is_none());
        assert!(Words::parse("din").unwrap().search_bodies());
        assert!(!Words::parse("d.n").unwrap().search_bodies());
        assert!(Words::parse("a b c ").unwrap().search_bodies());
    }

    #[test]
    fn titles_come_from_the_first_string_field() {
        let data = |v: Value| v.as_object().unwrap().clone();
        assert_eq!(title_of(&data(serde_json::json!({"subject": "Hi", "name": "Dana"}))), Some("Dana"));
        assert_eq!(
            title_of(&data(serde_json::json!({"title": "", "key": "desktop.grain"}))),
            Some("desktop.grain")
        );
        assert_eq!(title_of(&data(serde_json::json!({"title": {"text": "x"}, "text": "body"}))), None);
        // The backfill's reader agrees.
        let json = r#"{"title": {"nested": [1, 2]}, "html": "<p>big</p>", "subject": "Lunch \"today\""}"#;
        assert_eq!(
            serde_json::from_str::<TitleFields>(json).unwrap().title().as_deref(),
            Some("Lunch \"today\"")
        );
    }

    #[test]
    fn snippets_start_at_a_word_near_the_match() {
        let words = vec!["dinner".to_owned()];
        let long = format!("{} we could have Dinner at eight {}", "word ".repeat(20), "more ".repeat(40));
        let s = around(&long, word_start(&long, &words).unwrap());
        assert!(s.starts_with("…"), "{s}");
        assert!(s.contains("Dinner at eight"), "{s}");
        assert!(s.ends_with('…'), "{s}");
        assert!(s.chars().count() <= SNIPPET_CHARS + 2, "{s}");
        // Inside a word doesn't count; white space is squeezed.
        assert_eq!(word_start("predinner dinner", &words), Some(10));
        assert_eq!(around("Lunch\n\n  then   dinner", 16), "Lunch then dinner");
        // Case folding that changes length doesn't break offsets.
        assert_eq!(word_start("İstanbul dinner", &words), Some(10));
    }
}
