//! Whole files, made here: what comes across, what's said to be left out, and that nothing
//! in one gets past the limits.

use std::io::{Cursor, Write};

use docx::{Error, Para, Writing, read};
use zip::write::SimpleFileOptions;

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nnot really";

fn zipped(parts: &[(&str, &[u8])]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in parts {
        z.start_file(*name, SimpleFileOptions::default()).unwrap();
        z.write_all(bytes).unwrap();
    }
    z.finish().unwrap().into_inner()
}

fn rels(all: &[(&str, &str, &str)]) -> String {
    let one = |(id, kind, to): &(&str, &str, &str)| {
        let mode = if to.contains(':') { " TargetMode='External'" } else { "" };
        format!("<Relationship Id='{id}' Type='{REL}/{kind}' Target='{to}'{mode}/>")
    };
    format!("<Relationships>{}</Relationships>", all.iter().map(one).collect::<String>())
}

const STYLES: &str = "<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii='Calibri'/><w:sz w:val='23'/></w:rPr></w:rPrDefault></w:docDefaults>
  <w:style w:type='paragraph' w:default='1' w:styleId='N'><w:name w:val='Normal'/></w:style>
  <w:style w:type='paragraph' w:styleId='U1'><w:name w:val='heading 1'/><w:basedOn w:val='N'/><w:rPr><w:b/><w:sz w:val='40'/><w:color w:val='1A4F8B'/></w:rPr></w:style>
  <w:style w:type='paragraph' w:styleId='U7'><w:name w:val='heading 7'/></w:style>
  <w:style w:type='paragraph' w:styleId='Mine'><w:name w:val='Mine'/><w:basedOn w:val='U1'/></w:style>
  <w:style w:type='paragraph' w:styleId='A'><w:name w:val='A'/><w:basedOn w:val='B'/></w:style>
  <w:style w:type='paragraph' w:styleId='B'><w:name w:val='B'/><w:basedOn w:val='A'/><w:rPr><w:i/></w:rPr></w:style>
  <w:style w:type='character' w:styleId='Loud'><w:rPr><w:b/><w:caps/></w:rPr></w:style>
  <w:style w:type='table' w:styleId='Grid'><w:tblPr><w:tblBorders><w:top w:val='single'/></w:tblBorders></w:tblPr></w:style>";
const LISTS: &str = "<w:abstractNum w:abstractNumId='5'><w:lvl w:ilvl='0'><w:numFmt w:val='bullet'/></w:lvl><w:lvl w:ilvl='1'><w:numFmt w:val='lowerLetter'/></w:lvl></w:abstractNum>
  <w:abstractNum w:abstractNumId='6'><w:lvl w:ilvl='0'><w:numFmt w:val='decimal'/><w:lvlText w:val='%1.'/></w:lvl><w:lvl w:ilvl='1'><w:numFmt w:val='lowerLetter'/><w:lvlText w:val='(%2)'/></w:lvl></w:abstractNum>
  <w:num w:numId='2'><w:abstractNumId w:val='5'/></w:num><w:num w:numId='3'><w:abstractNumId w:val='6'/></w:num>
  <w:num w:numId='4'><w:abstractNumId w:val='6'/><w:lvlOverride w:ilvl='0'><w:startOverride w:val='1'/></w:lvlOverride></w:num>";

fn file(body: &str) -> Vec<u8> {
    let wrap = |name: &str, inside: &str| {
        format!("<?xml version='1.0'?><w:{name} xmlns:w='{W}'>{inside}</w:{name}>")
    };
    let footer = wrap(
        "ftr",
        "<w:p><w:r><w:t>Page </w:t></w:r><w:fldSimple w:instr=' PAGE '><w:r><w:t>1</w:t></w:r></w:fldSimple></w:p>",
    );
    zipped(&[
        ("_rels/.rels", rels(&[("a", "officeDocument", "word/document.xml")]).as_bytes()),
        ("word/document.xml", wrap("document", &format!("<w:body>{body}</w:body>")).as_bytes()),
        ("word/styles.xml", wrap("styles", STYLES).as_bytes()),
        ("word/numbering.xml", wrap("numbering", LISTS).as_bytes()),
        ("word/header1.xml", wrap("hdr", "<w:p><w:r><w:t>Secret plans</w:t></w:r></w:p>").as_bytes()),
        ("word/footer1.xml", footer.as_bytes()),
        ("word/media/a.png", PNG),
        ("word/media/b.emf", b"\x01\0\0\0"),
        (
            "word/_rels/document.xml.rels",
            rels(&[
                ("s", "styles", "styles.xml"),
                ("n", "numbering", "numbering.xml"),
                ("h", "header", "header1.xml"),
                ("f", "footer", "footer1.xml"),
                ("web", "hyperlink", "https://example.org/a?b"),
                ("bad", "hyperlink", "file:///etc/passwd"),
                ("png", "image", "media/a.png"),
                ("emf", "image", "media/b.emf"),
            ])
            .as_bytes(),
        ),
    ])
}
fn written(body: &str) -> Writing {
    read(&file(body)).unwrap()
}
fn p(inside: &str) -> String {
    format!("<w:p>{inside}</w:p>")
}
fn r(text: &str) -> String {
    format!("<w:r><w:t>{text}</w:t></w:r>")
}
fn texts(w: &Writing) -> Vec<String> {
    w.paras.iter().map(Para::text).collect()
}
fn left(w: &Writing) -> Vec<(&str, u32)> {
    w.left_out.iter().map(|(k, n)| (k.as_str(), *n)).collect()
}

#[test]
fn styles_are_writers_and_the_rest_is_a_look() {
    let styled = |id: &str| p(&format!("<w:pPr><w:pStyle w:val='{id}'/></w:pPr>{}", r("x")));
    let w = written(&["N", "U1", "U7", "Mine", "A", "gone"].map(styled).concat());
    let styles: Vec<&str> = w.paras.iter().map(|p| &*p.style).collect();
    assert_eq!(styles, ["body", "h1", "h3", "h1", "body", "body"]);
    // As Writer's are: nothing to say of them.
    for i in [0, 1, 3, 5] {
        assert_eq!(w.paras[i].runs[0].look, docx::Look::default(), "{i}");
    }
    assert_eq!(w.paras[2].runs[0].look.size, Some(11.5), "it isn't the size a heading 3 is");
    assert_eq!(w.paras[4].runs[0].look.italic, Some(true), "styles based on each other end");
}

#[test]
fn looks_lists_and_links_come_across() {
    let w = written(&[
        p("<w:pPr><w:jc w:val='both'/><w:spacing w:line='480' w:lineRule='auto'/></w:pPr><w:r><w:rPr><w:rStyle w:val='Loud'/><w:i w:val='0'/><w:color w:val='FF0000'/><w:highlight w:val='yellow'/><w:rFonts w:ascii='Georgia'/></w:rPr><w:t>a &amp; b</w:t></w:r><w:r><w:tab/><w:t>c</w:t></w:r>"),
        p(&format!("<w:pPr><w:numPr><w:ilvl w:val='0'/><w:numId w:val='2'/></w:numPr></w:pPr>{}<w:r><w:br/></w:r>{}", r("one"), r("more"))),
        p(&format!("<w:pPr><w:numPr><w:ilvl w:val='1'/><w:numId w:val='2'/></w:numPr></w:pPr>{}", r("two"))),
        p(&format!("<w:hyperlink r:id='web'>{}</w:hyperlink><w:hyperlink r:id='bad'>{}</w:hyperlink>", r("site"), r("file"))),
        p(&format!("<w:r><w:fldChar w:fldCharType='begin'/></w:r><w:r><w:instrText> HYPERLINK \"mailto:a@b.org\" </w:instrText></w:r><w:r><w:fldChar w:fldCharType='separate'/></w:r>{}<w:r><w:fldChar w:fldCharType='end'/></w:r>{}", r("mail"), r(" after"))),
    ].concat());
    assert_eq!(texts(&w), ["a & b\tc", "one", "more", "two", "sitefile", "mail after"]);
    let first = &w.paras[0];
    assert_eq!((first.align.as_deref(), first.line), (Some("justify"), Some(2.0)));
    let look = &first.runs[0].look;
    assert_eq!((look.bold, look.italic, look.font.as_deref()), (Some(true), None, Some("Gelasio")));
    assert_eq!((look.color.as_deref(), look.highlight.as_deref()), (Some("#ff0000"), Some("#ffff00")));
    let marks: Vec<_> = w.paras[1..4].iter().map(|p| (p.list.as_deref(), p.level)).collect();
    assert_eq!(marks, [(Some("bullet"), None), (None, Some(1)), (Some("number"), Some(1))]);
    let links: Vec<_> = w.paras[4..].iter().flat_map(|p| &p.runs).map(|r| r.look.link.as_deref()).collect();
    assert_eq!(links, [Some("https://example.org/a?b"), None, Some("mailto:a@b.org"), None]);
    assert!(w.left_out.is_empty() && w.fonts.is_empty());
}

#[test]
fn numbers_go_on_as_they_do_in_the_file() {
    let item = |list: u8, level: u8, text: &str| {
        p(&format!(
            "<w:pPr><w:numPr><w:ilvl w:val='{level}'/><w:numId w:val='{list}'/></w:numPr></w:pPr>{}",
            r(text)
        ))
    };
    let said = |w: &Writing| w.paras.iter().map(|p| p.goes_on).collect::<Vec<_>>();
    // List 3 counts from 1, and 4 is of its kind, starting again.
    let w = written(
        &[item(3, 0, "1"), item(3, 0, "2"), p(&r("between")), item(3, 0, "3"), item(3, 1, "a")].concat(),
    );
    assert_eq!((said(&w), left(&w)), (vec![false, false, false, true, false], vec![]));
    let w = written(&[item(3, 0, "1"), p(&r("between")), item(4, 0, "1"), item(4, 0, "2")].concat());
    assert_eq!((said(&w), left(&w)), (vec![false; 4], vec![]));
    // A line break in one makes a paragraph of the rest, and the next is still the next.
    let broken = item(3, 0, "1").replace("</w:p>", "<w:r><w:br/><w:t>more</w:t></w:r></w:p>");
    let w = written(&[broken, item(3, 0, "2")].concat());
    assert_eq!((said(&w), left(&w)), (vec![false, false, true], vec![]));
    let w = written(&[item(3, 0, "1"), p(&r("between")), item(3, 1, "a"), item(3, 0, "2")].concat());
    assert_eq!((said(&w), left(&w)), (vec![false, false, true, false], vec![]));
    // Starting at 1 right after another list's end can't be, and is said.
    let w = written(&[item(3, 0, "1"), item(4, 0, "1")].concat());
    assert_eq!(left(&w), [("numbering", 1)]);
}

#[test]
fn changes_are_as_if_accepted_and_what_cant_be_shown_is_counted() {
    let w = written(&[
        p(&format!("<w:ins>{}</w:ins><w:del><w:r><w:delText>old</w:delText></w:r></w:del>{}", r("new"), r("!"))),
        p("<w:r><w:t>x</w:t><w:footnoteReference w:id='1'/><w:commentReference w:id='1'/><w:footnoteReference w:id='2'/></w:r><m:oMath><m:r><m:t>e=mc</m:t></m:r></m:oMath>"),
        p("<w:r><w:rPr><w:vanish/></w:rPr><w:t>unseen</w:t></w:r><w:r><w:sym w:font='Wingdings' w:char='F04A'/></w:r>"),
        "<w:sdt><w:sdtContent>".into(), p(&r("in a control")), "</w:sdtContent></w:sdt>".into(),
    ].concat());
    assert_eq!(texts(&w), ["new!", "x", "", "in a control"]);
    assert_eq!(left(&w), [("comment", 1), ("equation", 1), ("footnote", 2), ("hidden", 1), ("symbol", 1)]);
}

#[test]
fn pictures_are_paragraphs_and_text_boxes_come_after() {
    let pic = |id: &str| {
        format!(
            "<w:r><w:drawing><wp:inline><wp:extent cx='952500' cy='476250'/><a:graphic><pic:pic><pic:blipFill><a:blip r:embed='{id}'/></pic:blipFill></pic:pic></a:graphic></wp:inline></w:drawing></w:r>"
        )
    };
    let boxed = format!(
        "<w:r><mc:AlternateContent><mc:Choice><w:drawing><wps:wsp><wps:txbx><w:txbxContent>{}</w:txbxContent></wps:txbx></wps:wsp></w:drawing></mc:Choice><mc:Fallback><w:pict><v:textbox><w:txbxContent>{}</w:txbxContent></v:textbox></w:pict></mc:Fallback></mc:AlternateContent></w:r>",
        p(&r("boxed")),
        p(&r("boxed"))
    );
    let w = written(
        &[
            p(&[r("before"), pic("png"), r("after"), pic("emf"), pic("nowhere"), boxed].concat()),
            p(&pic("png")),
            p("<w:r><w:drawing><wps:wsp/></w:drawing><w:drawing><c:chart/></w:drawing></w:r>"),
        ]
        .concat(),
    );
    assert_eq!(texts(&w), ["before", "", "after", "boxed", "", ""]);
    let pics: Vec<_> =
        w.paras.iter().filter_map(|p| p.picture.as_ref()).map(|p| (p.image, p.w, p.h)).collect();
    assert_eq!(pics, [(0, 100.0, 50.0); 2]);
    assert_eq!((w.images.len(), w.images[0].mime), (1, "image/png"), "it's kept once");
    assert_eq!(left(&w), [("chart", 1), ("picture", 2), ("shape", 1)]);
    let data = w.data(&["f00d".into()]);
    assert_eq!(data["blocks"]["w1"]["picture"]["blob"]["$blob"], "f00d");
    assert_eq!(data["order"].as_array().unwrap().len(), 6);
    assert_eq!(data["opening"], "before");
}

#[test]
fn tables_have_a_paragraph_in_every_cell() {
    let tc = |pr: &str, text: &str| format!("<w:tc><w:tcPr>{pr}</w:tcPr>{}</w:tc>", p(&r(text)));
    let table = format!(
        "<w:tbl><w:tblPr><w:tblStyle w:val='Grid'/></w:tblPr><w:tblGrid><w:gridCol w:w='1500'/><w:gridCol w:w='3000'/><w:gridCol w:w='1500'/></w:tblGrid>
         <w:tr><w:trPr><w:tblHeader/></w:trPr>{}{}</w:tr><w:tr>{}{}{}</w:tr><w:tr>{}{}</w:tr></w:tbl>",
        tc("<w:gridSpan w:val='2'/>", "wide"), tc("", "c"),
        tc("<w:vMerge w:val='restart'/>", "tall"), tc("", "b"), tc("", "<![CDATA[<c>]]>"),
        tc("<w:vMerge/>", "under"), tc("<w:gridSpan w:val='2'/>", "end"),
    );
    let w = written(&format!("{table}{table}"));
    let one = ["wide", "", "c", "tall", "b", "<c>", "", "end", ""];
    assert_eq!(texts(&w), [&one[..], &[""], &one[..], &[""]].concat());
    assert_eq!(w.tables.len(), 2, "two together stay two");
    let t = &w.tables[&w.paras[0].cell.as_ref().unwrap().table];
    assert_eq!(t.columns.iter().map(|c| c.w).collect::<Vec<_>>(), [100.0, 200.0, 100.0]);
    assert!(t.head && !t.bare);
    let nested = format!("<w:tbl><w:tr><w:tc>{}{table}</w:tc></w:tr></w:tbl>", p(&r("outer")));
    let w = written(&nested);
    assert_eq!((w.tables.len(), w.tables.values().next().unwrap().bare), (1, true));
    assert_eq!(&texts(&w)[..3], ["outer", "wide", "c"], "one in another is its words");
}

#[test]
fn sections_are_paper_and_pages_break() {
    let sect = |w: u32, h: u32, more: &str| {
        format!(
            "<w:sectPr>{more}<w:pgSz w:w='{w}' w:h='{h}'/><w:pgMar w:top='1440' w:right='1440' w:bottom='1440' w:left='1440'/></w:sectPr>"
        )
    };
    let w = written(
        &[
            p(&r("one")),
            p(&format!("{}<w:r><w:br w:type='page'/></w:r>{}", r("two"), r("three"))),
            p(&format!(
                "<w:pPr>{}</w:pPr>{}",
                sect(12240, 15840, "<w:footerReference r:id='f'/><w:headerReference r:id='h'/>"),
                r("four")
            )),
            p(&format!("<w:pPr>{}</w:pPr>{}", sect(16838, 11906, ""), r("five"))),
            p(&r("six")),
            sect(5000, 9000, "<w:cols w:num='2'/>"),
        ]
        .concat(),
    );
    assert_eq!(
        (&*w.page.paper, &*w.page.margins, w.page.landscape, w.page.numbers),
        ("letter", "normal", false, true)
    );
    let breaks: Vec<bool> = w.paras.iter().map(|p| p.breaks).collect();
    assert_eq!(breaks, [false, false, true, false, false, false]);
    let five = w.paras[4].section.as_ref().unwrap();
    assert_eq!((&*five.paper, five.landscape, five.numbers), ("a4", true, true));
    let six = w.paras[5].section.as_ref().unwrap();
    assert_eq!((&*six.paper, six.size.unwrap().w), ("custom", 333.0));
    assert_eq!(left(&w), [("columns", 1), ("header", 1)]);
}

#[test]
fn an_empty_one_is_a_blank_page() {
    let w = written("");
    assert_eq!((w.paras.len(), &*w.paras[0].style), (1, "body"));
}

#[test]
fn what_isnt_one_says_why() {
    assert_eq!(read(b"hello"), Err(Error::NotWord));
    assert_eq!(read(b""), Err(Error::NotWord));
    let old = [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1];
    assert_eq!(read(&old), Err(Error::Old));
    let name: Vec<u8> = "EncryptedPackage".encode_utf16().flat_map(u16::to_le_bytes).collect();
    assert_eq!(read(&[&old[..], &name].concat()), Err(Error::Locked));
    // Another program's zip, and a spreadsheet.
    assert_eq!(read(&zipped(&[("a.txt", b"a")])), Err(Error::NotWord));
    let sheet = [
        ("_rels/.rels", rels(&[("a", "officeDocument", "xl/workbook.xml")])),
        ("xl/workbook.xml", "<workbook><body/></workbook>".into()),
    ];
    assert_eq!(read(&zipped(&sheet.each_ref().map(|(n, x)| (*n, x.as_bytes())))), Err(Error::NotWord));
}

#[test]
fn too_much_is_refused() {
    let start = rels(&[("a", "officeDocument", "d.xml")]);
    let with = |doc: &[u8]| read(&zipped(&[("_rels/.rels", start.as_bytes()), ("d.xml", doc)]));
    // Small in the file, and huge out of it.
    assert_eq!(with(&vec![b' '; 40 << 20]), Err(Error::TooBig));
    assert_eq!(with("<a>".repeat(5_000).as_bytes()), Err(Error::TooBig));
    let many: Vec<(String, &[u8])> = (0..4_001).map(|n| (n.to_string(), &b""[..])).collect();
    let many: Vec<(&str, &[u8])> = many.iter().map(|(n, b)| (n.as_str(), *b)).collect();
    assert_eq!(read(&zipped(&many)), Err(Error::TooBig));
    assert_eq!(read(&file(&p(&r(&"word ".repeat(200_000))))), Err(Error::TooLong));
    assert_eq!(read(&file(&"<w:p/>".repeat(60_000))), Err(Error::TooLong));
}

/// Damaged anywhere, it's refused or read, and never worse.
#[test]
fn damage_never_panics() {
    let whole = file(&[p(&r("one")), p(&r("two"))].concat());
    for cut in (0..whole.len()).step_by(7) {
        let _ = read(&whole[..cut]);
        let mut bad = whole.clone();
        bad[cut] ^= 0x55;
        let _ = read(&bad);
    }
    // And in the XML itself, which a zip's checks would catch.
    let body = [
        p(&r("one")),
        "<w:tbl><w:tblGrid><w:gridCol w:w='15'/></w:tblGrid><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl>".into(),
    ]
    .concat();
    for at in 0..body.len() {
        for with in ["", "<", "'", "-1e39", "99999999999999999999", "\u{fffc}"] {
            if body.is_char_boundary(at + 1) {
                let _ = read(&file(&format!("{}{with}{}", &body[..at], &body[at + 1..])));
            }
        }
    }
}
