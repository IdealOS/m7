//! `formatToParts`: an ICU4X `Writeable`'s annotated output as ECMA-402 parts.
//!
//! ICU4X marks spans of its output with nested [`Part`]s (a number's integer
//! digits inside a date's year, its group separators inside the integer...). Each
//! formatter says which parts it knows and what ECMA-402 calls them; every byte
//! takes the innermost known part around it, and what no known part covers is a
//! `literal`.

use std::fmt;

use writeable::{Part, PartsWrite, Writeable};

/// The parts of `w`'s output, as `[[type, value], ...]`, typed by `name`.
pub fn parts(
    w: &impl Writeable,
    name: impl Fn(&Part) -> Option<&'static str>,
) -> Vec<(&'static str, String)> {
    let mut sink = Sink::default();
    let _ = w.write_to_parts(&mut sink);
    let text = sink.text;
    // The innermost known span over each byte. Spans are recorded outer before
    // inner and siblings don't overlap, so a later span over a byte is inside an
    // earlier one.
    let mut owner: Vec<Option<usize>> = vec![None; text.len()];
    for (i, (start, end, part)) in sink.spans.iter().enumerate() {
        if name(part).is_some() {
            owner[*start..*end].fill(Some(i));
        }
    }
    let mut out: Vec<(&'static str, String)> = Vec::new();
    let mut run_start = 0;
    for i in 1..=text.len() {
        if i == text.len() || owner[i] != owner[run_start] {
            let kind = owner[run_start].and_then(|j| name(&sink.spans[j].2)).unwrap_or("literal");
            out.push((kind, text[run_start..i].to_owned()));
            run_start = i;
        }
    }
    out
}

/// Parts as `intl.js` wants them: JSON `[{"type": ..., "value": ...}]`.
pub fn to_json(parts: &[(&'static str, String)]) -> String {
    let list: Vec<_> = parts.iter().map(|(t, v)| serde_json::json!({"type": t, "value": v})).collect();
    serde_json::Value::Array(list).to_string()
}

/// Collects the text and every span (byte range and part).
#[derive(Default)]
struct Sink {
    text: String,
    spans: Vec<(usize, usize, Part)>,
}

impl fmt::Write for Sink {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.text.push_str(s);
        Ok(())
    }
}

impl PartsWrite for Sink {
    type SubPartsWrite = Self;
    fn with_part(&mut self, part: Part, mut f: impl FnMut(&mut Self) -> fmt::Result) -> fmt::Result {
        let start = self.text.len();
        let at = self.spans.len();
        // Reserve the slot first so outer spans come before inner ones.
        self.spans.push((start, start, part));
        f(self)?;
        self.spans[at].1 = self.text.len();
        Ok(())
    }
}
