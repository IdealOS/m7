//! How app-host prints a log record, for session to read back (see
//! `crates/session/src/applog.rs`): one line `LEVEL message`, and each further
//! line of a message (a stack trace's) after a tab, so the record can be told
//! apart from other output and kept whole. session stamps the time itself.

/// A record of `level` saying `message`, as app-host prints it, ending in a newline.
pub fn format(level: log::Level, message: &str) -> String {
    let mut out = String::with_capacity(message.len() + 8);
    out.push_str(level.as_str());
    out.push(' ');
    for (i, line) in message.trim_end_matches('\n').split('\n').enumerate() {
        if i > 0 {
            out.push_str("\n\t");
        }
        out.push_str(line);
    }
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_starts_with_its_level() {
        assert_eq!(format(log::Level::Warn, "low on space"), "WARN low on space\n");
    }

    #[test]
    fn further_lines_start_with_a_tab() {
        assert_eq!(
            format(log::Level::Error, "TypeError: x is undefined\n    at f (app.js:3)\n"),
            "ERROR TypeError: x is undefined\n\t    at f (app.js:3)\n"
        );
    }
}
