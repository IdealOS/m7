//! Files Excel saved: see `files/README.md`.

use xlsx::{Error, Sheet, Value, read};

fn file(name: &str) -> Result<Sheet, Error> {
    read(&std::fs::read(format!("{}/tests/files/poi/{name}.xlsx", env!("CARGO_MANIFEST_DIR"))).unwrap())
}

/// How many cells, formulas and copies of formulas it has, and what was left out.
fn sum(name: &str) -> (usize, usize, usize, String) {
    let s = file(name).unwrap();
    let left: Vec<String> = s.left_out.iter().map(|(k, n)| format!("{n} {k}")).collect();
    let formulas = s.cells.values().filter(|c| c.formula.is_some()).count();
    let copies = s.cells.values().filter(|c| c.copy_of.is_some()).count();
    (s.cells.len(), formulas, copies, left.join(", "))
}

#[test]
fn each_has_its_cells_and_says_what_was_left_out() {
    let is = |name, cells, formulas, copies, left: &str| {
        assert_eq!(sum(name), (cells, formulas, copies, left.to_owned()), "{name}");
    };
    is("50784-font_theme_colours", 2, 0, 0, "");
    is("55906-MultiSheetRefs", 16, 13, 0, "2 sheet");
    is("AverageTaxRates", 384, 0, 0, "3 merged, 2 sheet");
    is("DateFormatTests", 10, 0, 0, "1 sheet");
    is("InlineStrings", 28, 6, 0, "");
    is("NumberFormatTests", 10, 0, 0, "1 sheet");
    is("SampleSS.strict", 4, 0, 0, "1 sheet");
    is("TwoSheetsOneHidden", 1, 0, 0, "1 sheet");
    is("WithChart", 12, 0, 0, "1 sheet");
    is("WithVariousData", 21, 0, 0, "2 comment");
    is("comments", 4, 0, 0, "3 comment");
    is("shared_formulas", 81, 1, 39, "");
    is("simple-monthly-budget", 49, 5, 0, "1 chart, 5 merged, 1 shape");
    is("xlookup", 39, 1, 0, "2 sheet");
}

#[test]
fn one_with_a_password_is_refused() {
    assert_eq!(file("protected_passtika").unwrap_err(), Error::Locked);
}

#[test]
fn names_and_tables_are_cells() {
    let s = file("simple-monthly-budget").unwrap();
    let cell = |name: &str| {
        let c = &s.cells[name];
        (c.formula.as_deref().unwrap_or_default(), c.value.clone())
    };
    assert_eq!(cell("E9"), ("=SUM($C$5:$C$7)", Some(Value::Number(3750.0))));
    assert_eq!(cell("G9"), ("=SUM($C$5:$C$7)-SUM($C$11:$C$23)", Some(Value::Number(1414.0))));
}
