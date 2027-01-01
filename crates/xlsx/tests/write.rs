//! What's written is read back, as it was.

use serde_json::json;
use xlsx::{Sheet, Workbook, read, write};

fn book(sheets: &[&Sheet]) -> Workbook {
    Workbook { sheets: sheets.iter().map(|&s| s.clone()).collect(), ..Workbook::default() }
}

fn back(s: &Sheet) -> Sheet {
    read(&write(&book(&[s]))).unwrap().sheets.remove(0)
}

#[test]
fn several_sheets_come_back_in_order() {
    let sheet = |name: &str, f: &str, fill: &str| -> Sheet {
        let look = json!({"fill": fill});
        serde_json::from_value(json!({"name": name, "cells": {"A1": {"v": 1.0, "f": f}}, "looks": {"A1": look}, "widths": {"A": 60}})).unwrap()
    };
    let (a, b) = (sheet("Costs", "=1", "#ffcc00"), sheet("Bob's & co", "=Costs!A1+'Costs'!A1", "#223962"));
    let both = book(&[&a, &b, &sheet("Last", "='Bob''s & co'!A1", "#ffcc00")]);
    assert_eq!(read(&write(&both)).unwrap(), both);
    let same =
        read(&write(&book(&[&a, &sheet("COSTS", "=1", "#ffcc00"), &sheet("Sheet2", "=1", "#ffcc00")])))
            .unwrap();
    assert_eq!(same.sheets.iter().map(|s| &*s.name).collect::<Vec<_>>(), ["Costs", "Sheet2", "Sheet3"]);
    assert_eq!(read(&write(&Workbook::default())).unwrap().sheets.len(), 1);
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
            "D4": {"top": "1", "right": "2 #c92a2a", "bottom": "3", "left": "1 #1971c2"}, "D5": {"bottom": "2"}, "C2": {"wrap": true}, "D1": {"wrap": true, "align": "right"},
        },
        "widths": {"B": 145, "AB": 60},
        "heights": {"1": 41, "7": 600, "12": 12},
        "frozen": {"rows": 3, "cols": 1},
        "merged": {"A1": "C1", "E6": "F9"},
    }))
    .unwrap();
    assert_eq!(back(&s), s);
    for one in ["rows", "cols"] {
        let s = Sheet { frozen: [(one.to_owned(), 2)].into(), ..s.clone() };
        assert_eq!(back(&s), s);
    }
    assert_eq!(back(&Sheet { name: "Empty".into(), ..Sheet::default() }).cells.len(), 0);
}

#[test]
fn a_cell_can_be_plain_in_a_column_thats_not() {
    let s: Sheet = serde_json::from_value(json!({
        "name": "A", "cells": {"B1": {"v": 1.0}, "B2": {"v": 2.0}}, "looks": {"B2": {}, "B3": {}}, "columns": {"B": {"bold": true}}, "widths": {},
    }))
    .unwrap();
    assert_eq!(back(&s), s);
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
    let bytes = write(&book(&[&s]));
    let file = ooxml::Package::open(&bytes).unwrap();
    let sheet = String::from_utf8(file.bytes("xl/worksheets/sheet1.xml", 9999).unwrap().unwrap()).unwrap();
    assert!(
        sheet.contains("<f>_xlfn.textjoin(&quot;IFS(&quot;,TRUE,B1)&amp;SUMIFS(B:B,C:C,1)</f>"),
        "{sheet}"
    );
}

#[test]
fn charts_come_back_as_they_were() {
    let s: Sheet = serde_json::from_value(json!({
        "name": "Bob's", "looks": {"B2": {"format": "money", "symbol": "£", "places": 2}}, "widths": {},
        "cells": {"A1": {"v": "Item"}, "B1": {"v": "Sold & kept"}, "A2": {"v": "Nails"}, "B2": {"v": 3.5}, "A3": {"v": "Paint"}, "B3": {"v": 5.0}},
        "charts": [
            {"kind": "column", "names": "A2:A3", "series": [{"name": "B1", "values": "B2:B3"}], "from": {"cell": "D2", "x": 10, "y": 3}, "size": [480, 300]},
            {"kind": "line", "title": "A <b>", "names": "A2:A3", "series": [{"name": "B1", "values": "B2:B3"}, {"called": "Column \"C\"", "values": "C2:C3"}], "from": {"cell": "A9", "x": 0, "y": 0}, "size": [300, 200]},
            {"kind": "pie", "title": "", "series": [{"values": "B2:B3"}], "from": {"cell": "A30", "x": 0, "y": 0}, "size": [300, 200]},
        ],
    }))
    .unwrap();
    let other = Sheet { name: "Other".into(), ..s.clone() };
    let both = book(&[&s, &Sheet { name: "None".into(), ..Sheet::default() }, &other]);
    let bytes = write(&both);
    assert_eq!(read(&bytes).unwrap(), both);
    let file = ooxml::Package::open(&bytes).unwrap();
    let part = |name: &str| String::from_utf8(file.bytes(name, 99_999).unwrap().unwrap()).unwrap();
    let first = part("xl/charts/chart1.xml");
    // What's in the cells is there too, for programs that don't look in them.
    for has in ["<c:f>'Bob''s'!$A$2:$A$3</c:f>", "<c:v>Sold &amp; kept</c:v>", "<c:v>3.5</c:v>", "£"] {
        assert!(first.contains(has), "{has} in {first}");
    }
    assert!(part("xl/charts/chart6.xml").contains("'Other'!"));
    // Each part that's there has its type said, or is of a kind that's known.
    let types = part("[Content_Types].xml");
    for name in ["drawings/drawing1", "drawings/drawing3", "charts/chart1", "charts/chart6"] {
        assert!(types.contains(&format!("/xl/{name}.xml")), "{name}");
    }
}
