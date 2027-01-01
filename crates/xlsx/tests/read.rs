//! Workbooks written out part by part, as a file's are.

use ooxml::packed;
use serde_json::{Value as Json, json};
use xlsx::{Error, Sheet, Workbook, read};

const START: &str = r#"<Relationships><Relationship Id="a" Type="http://x/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;
const LINKS: &str = r#"<Relationships xmlns="p">
  <Relationship Id="r1" Type="http://x/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="r2" Type="http://x/relationships/worksheet" Target="/xl/worksheets/sheet2.xml"/>
  <Relationship Id="r3" Type="http://x/relationships/sharedStrings" Target="sharedStrings.xml"/>
  <Relationship Id="r4" Type="http://x/relationships/styles" Target="styles.xml"/>
  <Relationship Id="r5" Type="http://x/relationships/theme" Target="theme/theme1.xml"/>
</Relationships>"#;
const BOOK: &str = r#"<workbook xmlns:r="r"><sheets><sheet name="Notes" state="hidden" r:id="r2"/><sheet name="Budget" r:id="r1"/></sheets></workbook>"#;
const STRINGS: &str = r#"<sst><si><t>Item</t></si><si><r><t>Cedar </t></r><r><rPr><b/></rPr><t>boards</t></r><rPh><t>no</t></rPh></si><si><t>two_x000D_
lines</t></si></sst>"#;
const STYLES: &str = r##"<styleSheet>
  <numFmts><numFmt numFmtId="164" formatCode="[$£-809]#,##0.00"/></numFmts>
  <fonts><font/><font><b/><i val="0"/><color theme="0"/></font><font><color rgb="FF000000"/></font></fonts>
  <fills><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="solid"><fgColor theme="4" tint="-0.5"/></patternFill></fill></fills>
  <cellXfs>
    <xf numFmtId="0" fontId="0" fillId="0"/>
    <xf numFmtId="0" fontId="1" fillId="1"><alignment horizontal="center"/></xf>
    <xf numFmtId="164" fontId="2" fillId="0"/>
    <xf numFmtId="14" fontId="0" fillId="0"/>
  </cellXfs>
</styleSheet>"##;
const BESIDE: &str = r#"<Relationships>
  <Relationship Id="r1" Type="http://x/relationships/drawing" Target="../drawings/drawing1.xml"/>
  <Relationship Id="r2" Type="http://x/relationships/comments" Target="../comments1.xml"/>
</Relationships>"#;
const DRAWN: &str = r#"<wsDr><twoCellAnchor><from/><pic/></twoCellAnchor><oneCellAnchor><pic/></oneCellAnchor>
  <twoCellAnchor><graphicFrame/></twoCellAnchor><twoCellAnchor><sp/></twoCellAnchor></wsDr>"#;
const THEME: &str = r#"<a:theme xmlns:a="a"><a:themeElements><a:clrScheme>
  <a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1>
  <a:accent1><a:srgbClr val="4472C4"/></a:accent1></a:clrScheme></a:themeElements></a:theme>"#;

/// The sheet called Budget of the workbook `book`, with `sheet` in it.
fn opened(book: &str, sheet: &str) -> Result<Sheet, Error> {
    whole(book, sheet, "<worksheet/>")
        .map(|b| b.sheets.into_iter().find(|s| s.name == "Budget").unwrap_or_default())
}

fn whole(book: &str, sheet: &str, notes: &str) -> Result<Workbook, Error> {
    let sheet = format!("<worksheet>{sheet}</worksheet>");
    read(&packed([
        ("_rels/.rels", START.as_bytes()),
        ("xl/workbook.xml", book.as_bytes()),
        ("xl/_rels/workbook.xml.rels", LINKS.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("xl/worksheets/sheet2.xml", notes.as_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", BESIDE.as_bytes()),
        ("xl/drawings/drawing1.xml", DRAWN.as_bytes()),
        ("xl/comments1.xml", b"<comments><authors/><commentList><comment/></commentList></comments>"),
        ("xl/sharedStrings.xml", STRINGS.as_bytes()),
        ("xl/styles.xml", STYLES.as_bytes()),
        ("xl/theme/theme1.xml", THEME.as_bytes()),
    ]))
}

fn cells(rows: &str) -> Json {
    serde_json::to_value(opened(BOOK, &format!("<sheetData>{rows}</sheetData>")).unwrap().cells).unwrap()
}

#[test]
fn cells_of_every_kind_are_read() {
    let got = cells(
        r#"<row r="1"><c r="A1" t="s"><v>0</v></c><c r="C1" t="s"><v>1</v></c><c r="D1" t="s"><v>2</v></c></row>
        <row r="3"><c r="A3"><v>12.5</v></c><c r="B3" t="b"><v>1</v></c><c r="C3" t="inlineStr"><is><t>here</t></is></c>
        <c r="D3" t="e"><v>#N/A</v></c><c r="E3" t="s"><v>99</v></c><c r="F3"/><c r="AA3"><v>1e3</v></c></row>"#,
    );
    let want = json!({
        "A1": {"v": "Item"}, "C1": {"v": "Cedar boards"}, "D1": {"v": "two\nlines"},
        "A3": {"v": 12.5}, "B3": {"v": true}, "C3": {"v": "here"}, "D3": {"v": "#N/A"}, "AA3": {"v": 1000.0},
    });
    assert_eq!(got, want);
    let unnamed = cells("<row><c><v>1</v></c><c><v>2</v></c></row><row><c><v>3</v></c></row>");
    assert_eq!(unnamed, json!({"A1": {"v": 1.0}, "B1": {"v": 2.0}, "A2": {"v": 3.0}}));
}

#[test]
fn formulas_come_with_their_answers_and_copies_say_whose() {
    let got = cells(
        r#"<row r="1"><c r="A1"><v>2</v></c><c r="B1"><f t="shared" ref="B1:B2" si="0">A1*2</f><v>4</v></c></row>
        <row r="2"><c r="A2"><v>3</v></c><c r="B2"><f t="shared" si="0"/><v>6</v></c>
        <c r="C2" t="str"><f>_xlfn.CONCAT(A1,"&amp;")</f><v>2&amp;</v></c></row>"#,
    );
    assert_eq!(got["B1"], json!({"v": 4.0, "f": "=A1*2"}));
    assert_eq!(got["B2"], json!({"v": 6.0, "of": "B1"}));
    assert_eq!(got["C2"], json!({"v": "2&", "f": "=CONCAT(A1,\"&\")"}));
}

#[test]
fn rows_and_columns_kept_in_view_are_read() {
    let frozen = |view: &str| {
        let s = opened(BOOK, &format!("<sheetViews>{view}</sheetViews><sheetData/>")).unwrap();
        serde_json::to_value(&s.frozen).unwrap()
    };
    let pane = r#"<sheetView><pane xSplit="1" ySplit="3" topLeftCell="B40" state="frozen"/></sheetView>"#;
    assert_eq!(frozen(pane), json!({"rows": 3, "cols": 1}));
    // Frozen when rows 1 and 2 were scrolled away.
    let scrolled = r#"<sheetView topLeftCell="A3"><pane ySplit="1" state="frozenSplit"/></sheetView>"#;
    assert_eq!(frozen(scrolled), json!({"rows": 3}));
    // Split in two, not frozen: that's in twentieths of a point.
    assert_eq!(frozen(r#"<sheetView><pane xSplit="2400" ySplit="900"/></sheetView>"#), json!({}));
    assert_eq!(
        frozen(r#"<sheetView><pane ySplit="1e30" state="frozen"/></sheetView>"#),
        json!({"rows": 9999})
    );
}

#[test]
fn only_rows_that_were_set_have_a_height() {
    let s = opened(
        BOOK,
        r#"<sheetData><row r="1" ht="30" customHeight="1"><c r="A1"><v>1</v></c></row><row r="2" ht="45"/>
        <row ht="3.75" customHeight="true"/><row r="5" customHeight="1"/><row r="90000" ht="30" customHeight="1"/></sheetData>"#,
    )
    .unwrap();
    assert_eq!(s.heights, [(1, 40), (3, 12)].into());
}

#[test]
fn looks_and_widths_are_sheets_own() {
    let s = opened(
        BOOK,
        r#"<cols><col min="2" max="3" width="20"/><col min="5" max="16384" width="9"/></cols><sheetData><row r="1">
        <c r="A1" s="1" t="s"><v>0</v></c><c r="B1" s="1"/><c r="C1" s="2"><v>4.5</v></c><c r="D1" s="2"/><c r="E1" s="3"><v>46102</v></c>
        </row></sheetData>"#,
    )
    .unwrap();
    let looks = serde_json::to_value(&s.looks).unwrap();
    let head = json!({"bold": true, "align": "center", "color": "#ffffff", "fill": "#223962"});
    let want = json!({"A1": head, "B1": head, "C1": {"format": "money", "symbol": "£", "places": 2}, "E1": {"format": "date"}});
    assert_eq!(looks, want, "an empty cell's is kept if it shows, and black is as usual");
    assert_eq!((s.widths["B"], s.widths["C"], s.widths.get("D"), s.widths.len()), (145, 145, None, 254));
}

#[test]
fn whats_not_here_is_counted() {
    let b = whole(
        BOOK,
        r#"<sheetData><row r="1"><c r="A1"><v>1</v></c><c r="IX1"><v>1</v></c></row><row r="10001"><c r="A10001"><v>1</v></c></row>
        <row r="10002"><c r="A10002" s="1"/></row></sheetData><mergeCells><mergeCell ref="A1:B1"/><mergeCell ref="C2:IX2"/></mergeCells>"#,
        r#"<worksheet><sheetData><row r="10001"><c r="A10001"><v>1</v></c></row></sheetData></worksheet>"#,
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(&b.left_out).unwrap(),
        json!({"hidden": 1, "column": 2, "row": 2, "merged": 1, "picture": 2, "chart": 1, "shape": 1, "comment": 1})
    );
    assert_eq!(b.sheets[1].cells.len(), 1);
    assert!(b.sheets.iter().any(|s| s.merged == [("A1".to_owned(), "B1".to_owned())].into()));
}

#[test]
fn every_sheet_comes_that_fits() {
    let names = |b: &Workbook| b.sheets.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
    let long = |n: usize| {
        let text = "x".repeat(1000);
        let row = |r| format!(r#"<row r="{r}"><c r="A{r}" t="inlineStr"><is><t>{text}</t></is></c></row>"#);
        format!("<sheetData>{}</sheetData>", (1..=n).map(row).collect::<String>())
    };
    let notes = |n| format!("<worksheet>{}</worksheet>", long(n));
    let b = whole(BOOK, &long(400), &notes(400)).unwrap();
    assert_eq!(names(&b), ["Notes", "Budget"], "in the order of their tabs");
    // The first that shows goes first, and it's no good without it.
    let b = whole(BOOK, &long(500), &notes(500)).unwrap();
    assert_eq!((names(&b), &b.left_out["sheet"]), (vec!["Budget".to_owned()], &1));
    let b = whole(BOOK, &long(5), "not xml").unwrap();
    assert_eq!((names(&b), b.left_out.get("sheet")), (vec!["Budget".to_owned()], Some(&1)));
    assert_eq!(whole(BOOK, &long(1000), &notes(1)).err(), Some(Error::TooLong));
}

#[test]
fn days_counted_from_1904_are_moved() {
    let book = BOOK.replace("<sheets>", r#"<workbookPr date1904="1"/><sheets>"#);
    let s = opened(
        &book,
        r#"<sheetData><row r="1"><c r="A1" s="3"><v>1</v></c><c r="B1"><v>1</v></c></row></sheetData>"#,
    )
    .unwrap();
    assert_eq!(serde_json::to_value(&s.cells).unwrap(), json!({"A1": {"v": 1463.0}, "B1": {"v": 1.0}}));
}

#[test]
fn what_isnt_a_workbook_or_is_too_much_is_refused() {
    assert_eq!(read(b"hello").err(), Some(Error::NotExcel));
    assert_eq!(read(&packed([("a.txt", &b"a"[..])])).err(), Some(Error::NotExcel));
    assert_eq!(read(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1 and more").err(), Some(Error::Old));
    let word = include_bytes!("../../docx/tests/files/trip.docx");
    assert_eq!(read(word).err(), Some(Error::NotExcel));
    assert_eq!(opened("<workbook><sheets/></workbook>", "").err(), Some(Error::NotExcel));
    assert_eq!(opened("not xml", "").err(), Some(Error::NotExcel));
    let row = |r: usize| {
        format!(r#"<row r="{r}"><c r="A{r}" t="inlineStr"><is><t>{}</t></is></c></row>"#, "x".repeat(1000))
    };
    let long: String = (1..1000).map(row).collect();
    assert_eq!(opened(BOOK, &format!("<sheetData>{long}</sheetData>")).err(), Some(Error::TooLong));
    let odd = r#"<sheetData><row r="0"><c r="0"/><c r="ZZZZ1"><v>NaN</v></c></row><row r="4294967295"><c><v>1</v></c></row><row><c><v>1</v></c></row></sheetData>"#;
    assert!(opened(BOOK, odd).is_ok());
}

#[test]
fn only_charts_like_ours_are_read() {
    let of = |chart: &str, links: &str| {
        let start = r#"<Relationships><Relationship Id="a" Type="http://x/relationships/officeDocument" Target="b.xml"/></Relationships>"#;
        let link = |kind: &str, to: &str| {
            format!(
                r#"<Relationships><Relationship Id="r1" Type="http://x/relationships/{kind}" Target="{to}"/></Relationships>"#
            )
        };
        let drawing = r#"<wsDr><twoCellAnchor><from><col>1</col><colOff>9525</colOff><row>2</row><rowOff>0</rowOff></from>
          <to><col>5</col><colOff>0</colOff><row>9</row><rowOff>19050</rowOff></to>
          <graphicFrame><graphic><graphicData><chart id="r1"/></graphicData></graphic></graphicFrame></twoCellAnchor></wsDr>"#;
        let chart = format!("<chartSpace><chart>{chart}</chart></chartSpace>");
        let b = read(&packed([
            ("_rels/.rels", start.as_bytes()),
            ("b.xml", r#"<workbook><sheets><sheet name="My data" id="r1"/></sheets></workbook>"#.as_bytes()),
            ("_rels/b.xml.rels", link("worksheet", "s.xml").as_bytes()),
            ("s.xml", b"<worksheet/>"),
            ("_rels/s.xml.rels", link("drawing", "d.xml").as_bytes()),
            ("d.xml", drawing.as_bytes()),
            ("_rels/d.xml.rels", link("chart", links).as_bytes()),
            ("c.xml", chart.as_bytes()),
        ]))
        .unwrap();
        (b.sheets[0].charts.first().cloned(), b.left_out.get("chart").copied().unwrap_or(0))
    };
    let ser = |f: &str| format!("<ser><val><numRef><f>{f}</f></numRef></val></ser>");
    let plot =
        |kind: &str, more: &str, f: &str| format!("<plotArea><{kind}>{more}{}</{kind}></plotArea>", ser(f));
    let good = plot("barChart", r#"<grouping val="clustered"/>"#, "'my Data'!$B$2:$B$6");
    let titled = format!(
        "<title><tx><rich><p><r><t>Sales </t></r><r><t>so far</t></r></p><p><r><t>2026</t></r></p></rich></tx></title>{good}"
    );
    let (chart, left) = of(&titled, "c.xml");
    let chart = serde_json::to_value(chart.unwrap()).unwrap();
    let want = json!({
        "kind": "column", "title": "Sales so far 2026", "series": [{"values": "B2:B6"}],
        "from": {"cell": "B3", "x": 1, "y": 0}, "to": {"cell": "F10", "x": 0, "y": 2},
    });
    assert_eq!((chart, left), (want, 0));
    let stacked = plot("barChart", r#"<grouping val="stacked"/>"#, "'My data'!$B$2:$B$6");
    let two = "<plotArea><barChart/><lineChart/></plotArea>".to_owned();
    for bad in [
        stacked,
        two,
        plot("areaChart", "", "'My data'!$B$2:$B$6"),
        plot("lineChart", "", "Other!$B$2:$B$6"),
        plot("lineChart", "", "('My data'!$B$2,'My data'!$B$6)"),
        plot("lineChart", "", "'My data'!$B$2:$B$99999"),
        plot("lineChart", "", "Sales"),
        "<plotArea><pieChart/></plotArea>".to_owned(),
        String::new(),
    ] {
        assert_eq!(of(&bad, "c.xml"), (None, 1), "{bad}");
    }
    assert_eq!(of(&good, "gone.xml"), (None, 1));
}
