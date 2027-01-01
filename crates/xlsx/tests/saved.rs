//! Files Excel saved: see `files/README.md`.

use xlsx::{Error, Value, Workbook, read};

fn file(name: &str) -> Result<Workbook, Error> {
    read(&std::fs::read(format!("{}/tests/files/poi/{name}.xlsx", env!("CARGO_MANIFEST_DIR"))).unwrap())
}

/// How many cells, formulas and copies of formulas each sheet has, and what was left out.
fn sum(name: &str) -> (Vec<(usize, usize, usize)>, String) {
    let b = file(name).unwrap();
    let left: Vec<String> = b.left_out.iter().map(|(k, n)| format!("{n} {k}")).collect();
    let sheets = b.sheets.iter().map(|s| {
        let formulas = s.cells.values().filter(|c| c.formula.is_some()).count();
        let copies = s.cells.values().filter(|c| c.copy_of.is_some()).count();
        (s.cells.len(), formulas, copies)
    });
    (sheets.collect(), left.join(", "))
}

#[test]
fn each_has_its_cells_and_says_what_was_left_out() {
    let is = |name, sheets: &[(usize, usize, usize)], left: &str| {
        assert_eq!(sum(name), (sheets.to_vec(), left.to_owned()), "{name}");
    };
    const NONE: (usize, usize, usize) = (0, 0, 0);
    is("50784-font_theme_colours", &[(2, 0, 0), NONE, NONE], "");
    is("55906-MultiSheetRefs", &[(16, 13, 0), (4, 0, 0), (3, 0, 0)], "");
    is("AverageTaxRates", &[(384, 0, 0), (362, 0, 0), (364, 0, 0)], "");
    is("DateFormatTests", &[(10, 0, 0), (184, 6, 39)], "");
    is("InlineStrings", &[(28, 6, 0), NONE, NONE], "");
    is("NumberFormatTests", &[(10, 0, 0), (1304, 64, 261)], "");
    is("SampleSS.strict", &[(4, 0, 0), (11, 1, 0), NONE], "");
    is("TwoSheetsOneHidden", &[(1, 0, 0), (1, 0, 0)], "1 hidden");
    is("WithChart", &[(12, 0, 0), NONE, NONE], "1 chart");
    is("WithVariousData", &[(21, 0, 0), NONE, NONE], "2 comment");
    is("comments", &[(4, 0, 0), NONE, NONE], "3 comment");
    is("shared_formulas", &[(81, 1, 39)], "");
    is("simple-monthly-budget", &[(49, 5, 0)], "1 chart, 1 shape");
    is("xlookup", &[(39, 1, 0), (38, 2, 0), (20, 1, 0)], "");
}

#[test]
fn merged_cells_come_too() {
    let merged = |name| file(name).unwrap().sheets.iter().map(|s| s.merged.len()).collect::<Vec<_>>();
    assert_eq!(merged("AverageTaxRates").iter().sum::<usize>(), 9);
    assert_eq!(merged("simple-monthly-budget"), [5]);
}

#[test]
fn one_with_a_password_is_refused() {
    assert_eq!(file("protected_passtika").unwrap_err(), Error::Locked);
}

#[test]
fn names_and_tables_are_cells() {
    let s = &file("simple-monthly-budget").unwrap().sheets[0];
    let cell = |name: &str| {
        let c = &s.cells[name];
        (c.formula.as_deref().unwrap_or_default(), c.value.clone())
    };
    assert_eq!(cell("E9"), ("=SUM($C$5:$C$7)", Some(Value::Number(3750.0))));
    assert_eq!(cell("G9"), ("=SUM($C$5:$C$7)-SUM($C$11:$C$23)", Some(Value::Number(1414.0))));
}
