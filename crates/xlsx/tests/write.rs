//! What's written is read back, as it was.

use serde_json::json;
use xlsx::{Sheet, read, write};

fn back(s: &Sheet) -> Sheet {
    read(&write(s)).unwrap()
}

#[test]
fn a_sheet_comes_back_as_it_was() {
    let s: Sheet = serde_json::from_value(json!({
        "name": "Garden",
        "cells": {
            "A1": {"v": "Tom & \"Jo\" <3\nsecond line"}, "B1": {"v": 12.5}, "C1": {"v": true}, "D1": {"v": " spaces "},
            "E1": {"v": "_x0041_ and \u{1}"}, "A10": {"v": 1e21}, "A2": {"v": -0.1},
            "B2": {"v": 25.0, "f": "=B1*2"}, "C2": {"v": "a;b", "f": "=CONCAT(\"a;\",\"b\")"}, "D2": {"v": "#DIV/0!", "f": "=1/0"},
            "E2": {"f": "=TODAY()"}, "AA2": {"v": "#N/A"}, "F2": {"v": false, "f": "=1>2"},
        },
        "looks": {
            "A1": {"bold": true, "italic": true, "align": "center", "color": "#ffffff", "fill": "#223962"},
            "B1": {"format": "money", "symbol": "£", "places": 2}, "B2": {"format": "money", "symbol": "£", "places": 2},
            "A2": {"format": "percent", "places": 1}, "A10": {"format": "number", "places": 0}, "Z9": {"fill": "#ffcc00"},
            "E2": {"format": "date"}, "C1": {"places": 3},
        },
        "widths": {"B": 145, "AB": 60},
    }))
    .unwrap();
    assert_eq!(back(&s), s);
    assert_eq!(back(&Sheet { name: "Empty".into(), ..Sheet::default() }).cells.len(), 0);
}

#[test]
fn names_and_newer_functions_are_as_excel_has_them() {
    let named = |name: &str| back(&Sheet { name: name.into(), ..Sheet::default() }).name;
    assert_eq!(named("Q1/Q2: a [draft]"), "Q1 Q2  a  draft");
    assert_eq!(named("x".repeat(40).as_str()), "x".repeat(31));
    assert_eq!(
        (named(""), named("'"), named("History")),
        ("Sheet1".into(), "Sheet1".into(), "Sheet1".into())
    );
    let s: Sheet = serde_json::from_value(
        json!({"name": "", "cells": {"A1": {"f": "=textjoin(\"IFS(\";TRUE;B1)&SUMIFS(B:B,C:C,1)"}}, "looks": {}, "widths": {}}),
    )
    .unwrap();
    let bytes = write(&s);
    let file = ooxml::Package::open(&bytes).unwrap();
    let sheet = String::from_utf8(file.bytes("xl/worksheets/sheet1.xml", 9999).unwrap().unwrap()).unwrap();
    assert!(
        sheet.contains("<f>_xlfn.textjoin(&quot;IFS(&quot;,TRUE,B1)&amp;SUMIFS(B:B,C:C,1)</f>"),
        "{sheet}"
    );
}
