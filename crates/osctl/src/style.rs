//! `osctl style ...`: read and edit style sheets live.
//!
//! Edits to a sheet are a `StyleSheet` document (`target` is `system` or
//! `app:<id>`), which the compositor follows: setting one restyles the screen at
//! once. `set` checks the sheet with the compositor first and lists each mistake, with
//! where it is; as in a browser, a mistake leaves out only what it's in and the
//! rest applies.
//! `FILE` may be `-` for standard input (as `tools/style-watch.ts` sends it).

use std::io::{Read, Write};

use bus_client::Client;
use protocol::scene::{CheckStyleResult, STYLE_SHEET_TYPE, SystemStyleResult, method};
use serde_json::{Value, json};

/// The sheet's text from `file`, or standard input for `-`.
pub fn read(file: &str) -> Result<String, String> {
    if file == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s).map_err(|e| format!("standard input: {e}"))?;
        Ok(s)
    } else {
        std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))
    }
}

/// Whether `target` names a sheet: `system`, or `app:` and an app id.
pub fn valid_target(target: &str) -> bool {
    target == "system"
        || target.strip_prefix("app:").is_some_and(|id| {
            id.split('.').count() >= 2
                && id
                    .split('.')
                    .all(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        })
}

async fn call(bus: &Client, to: &str, method: &str, params: Value) -> Result<Value, String> {
    bus.request(to, method, params).await.map_err(|e| e.to_string())
}

/// The newest `StyleSheet` document for `target`, if any (by when it last changed).
async fn find(bus: &Client, target: &str) -> Result<Option<Value>, String> {
    let q = json!({"type": STYLE_SHEET_TYPE, "where": {"target": target}, "limit": 100});
    let found = call(bus, "db", "query", q).await?;
    let docs = found["docs"].as_array().cloned().unwrap_or_default();
    Ok(docs.into_iter().max_by_key(|d| d["updated"].as_i64().unwrap_or(0)))
}

/// Check `css` with the compositor: each mistake in it, with where it is. A
/// mistake leaves out only what it's in; the rest of the sheet applies.
pub async fn check(bus: &Client, css: &str) -> Result<Vec<String>, String> {
    let r: CheckStyleResult =
        serde_json::from_value(call(bus, "compositor", method::CHECK_STYLE, json!({"css": css})).await?)
            .map_err(|e| format!("the compositor answered oddly: {e}"))?;
    Ok(mistakes(r))
}

/// A check's mistakes, one line each. An older compositor gives only the first.
fn mistakes(r: CheckStyleResult) -> Vec<String> {
    let errors = if r.errors.is_empty() { r.error.into_iter().collect() } else { r.errors };
    errors.into_iter().map(|e| format!("line {}, column {}: {}", e.line, e.col, e.message)).collect()
}

/// Print `target`'s edits (or, with `builtin`, the built-in system sheet).
pub async fn get(bus: &Client, target: &str, out: &mut impl Write) -> Result<(), String> {
    let css = if target == "builtin" {
        let r: SystemStyleResult =
            serde_json::from_value(call(bus, "compositor", method::SYSTEM_STYLE, json!({})).await?)
                .map_err(|e| e.to_string())?;
        r.css
    } else {
        find(bus, target)
            .await?
            .and_then(|d| d["data"]["css"].as_str().map(str::to_owned))
            .unwrap_or_default()
    };
    out.write_all(css.as_bytes()).map_err(|e| e.to_string())?;
    if !css.ends_with('\n') && !css.is_empty() {
        writeln!(out).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Set `target`'s edits to `css`, after checking it: what a mistake leaves out
/// is listed, and the rest applies, as in a browser.
pub async fn set(bus: &Client, target: &str, css: &str, out: &mut impl Write) -> Result<(), String> {
    for m in check(bus, css).await? {
        writeln!(out, "left out {m}").map_err(|e| e.to_string())?;
    }
    match find(bus, target).await? {
        Some(doc) => {
            let id = doc["id"].as_str().unwrap_or_default();
            call(bus, "db", "update", json!({"id": id, "patch": {"css": css}})).await?;
        }
        None => {
            call(
                bus,
                "db",
                "create",
                json!({"type": STYLE_SHEET_TYPE, "data": {"target": target, "css": css}}),
            )
            .await?;
        }
    }
    writeln!(out, "{target}: {} bytes of edits applied", css.len()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_checks_mistakes_are_listed_from_either_compositor() {
        use protocol::scene::StyleError;
        let e = |line, message: &str| StyleError { line, col: 3, message: message.into() };
        let both = CheckStyleResult { error: Some(e(1, "a")), errors: vec![e(1, "a"), e(2, "b")] };
        assert_eq!(mistakes(both), ["line 1, column 3: a", "line 2, column 3: b"]);
        // An older compositor gives only the first.
        let old = CheckStyleResult { error: Some(e(4, "c")), errors: vec![] };
        assert_eq!(mistakes(old), ["line 4, column 3: c"]);
        assert!(mistakes(CheckStyleResult { error: None, errors: vec![] }).is_empty());
    }

    #[test]
    fn targets_are_the_system_or_an_app() {
        assert!(valid_target("system"));
        assert!(valid_target("app:org.moxon-os.notes"));
        for bad in ["", "app:", "app:notes", "app:org..x", "System", "app:org.x/y"] {
            assert!(!valid_target(bad), "{bad}");
        }
    }
}
