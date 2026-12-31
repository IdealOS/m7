//! What an Excel number format comes to among the few Sheets has.

use serde::{Deserialize, Serialize};

/// How numbers are shown: Sheets' `format`, `symbol` and `places`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Format {
    /// `number`, `money`, `percent` or `date`; None shows a number as it is, but for `places`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub places: Option<u32>,
}

/// The code of a format every Excel has, by its number.
pub fn built_in(id: u32) -> Option<&'static str> {
    Some(match id {
        1 => "0",
        2 => "0.00",
        3 | 37 | 38 => "#,##0",
        4 | 39 | 40 => "#,##0.00",
        5 | 6 | 42 => "$#,##0",
        7 | 8 | 44 => "$#,##0.00",
        9 => "0%",
        10 => "0.00%",
        14..=17 | 22 | 27..=31 | 36 | 50..=58 => "yyyy-mm-dd",
        41 => "#,##0",
        43 => "#,##0.00",
        _ => return None,
    })
}

/// What format `code` comes to, by its part for numbers over 0. A time of day, a fraction or
/// an exponent has nothing here, and is shown as the plain number.
pub fn format_of(code: &str) -> Format {
    let mut symbol = None;
    // What's left once text that's only shown, colours and conditions are out of it.
    let mut bare = String::new();
    let mut chars = code.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ';' => break,
            '"' => {
                let shown: String = chars.by_ref().take_while(|&c| c != '"').collect();
                symbol = symbol.or(money(&shown));
            }
            // `[$£-809]` is a currency and where it's from; the rest are colours and such.
            '[' => {
                let inside: String = chars.by_ref().take_while(|&c| c != ']').collect();
                if let Some(s) = inside.strip_prefix('$') {
                    symbol = symbol.or(money(s.split('-').next().unwrap_or_default()));
                }
            }
            '\\' | '_' | '*' => {
                if let Some(next) = chars.next()
                    && c == '\\'
                {
                    symbol = symbol.or(money(&next.to_string()));
                }
            }
            _ => match money(&c.to_string()) {
                Some(s) => symbol = symbol.or(Some(s)),
                None => bare.push(c.to_ascii_lowercase()),
            },
        }
    }
    let bare = bare.trim();
    if bare.is_empty() || bare == "general" || bare == "@" {
        return Format::default();
    }
    let days = bare.replace("am/pm", "").replace("general", "");
    if days.contains(['y', 'd']) || days.contains("mmm") {
        return Format { format: Some("date".into()), ..Format::default() };
    }
    if days.contains(['h', 's', 'm', 'e', '/', '?']) {
        return Format::default();
    }
    let places = bare.split_once('.').map_or(0, |(_, after)| {
        after.chars().take_while(|c| matches!(c, '0' | '#')).filter(|&c| c == '0').count() as u32
    });
    let named =
        |format: &str| Format { format: Some(format.into()), symbol: None, places: Some(places.min(10)) };
    if bare.contains('%') {
        named("percent")
    } else if symbol.is_some() {
        Format { symbol, ..named("money") }
    } else if bare.contains(',') {
        named("number")
    } else {
        Format { format: None, ..named("") }
    }
}

/// The currency `s` is the sign of, if Sheets has it.
fn money(s: &str) -> Option<String> {
    ["$", "€", "£", "¥"].into_iter().find(|&m| s.trim() == m).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_the_nearest_sheets_has() {
        let of = |code: &str| {
            let f = format_of(code);
            (f.format.unwrap_or_default(), f.symbol.unwrap_or_default(), f.places)
        };
        let is = |format: &str, symbol: &str, places| (format.to_owned(), symbol.to_owned(), places);
        assert_eq!(of("General"), is("", "", None));
        assert_eq!(of("@"), is("", "", None));
        assert_eq!(of("0.00"), is("", "", Some(2)));
        assert_eq!(of("#,##0.0;[Red]-#,##0.0"), is("number", "", Some(1)));
        assert_eq!(of("0.0%"), is("percent", "", Some(1)));
        assert_eq!(of("[$£-809]#,##0.00"), is("money", "£", Some(2)));
        assert_eq!(of("\"$\"#,##0_);\\(\"$\"#,##0\\)"), is("money", "$", Some(0)));
        assert_eq!(of("_-* #,##0.00\\ [$€-407]_-"), is("money", "€", Some(2)));
        assert_eq!(of("[$-F800]dddd\\,\\ mmmm\\ dd\\,\\ yyyy"), is("date", "", None));
        assert_eq!(of("mmm-yy"), is("date", "", None));
        for plain in ["h:mm:ss", "[h]:mm", "# ?/?", "0.00E+00", "mm:ss"] {
            assert_eq!(of(plain), is("", "", None), "{plain}");
        }
        assert_eq!(of("0\" days\""), is("", "", Some(0)), "words shown aren't a date");
    }
}
