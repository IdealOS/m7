//! What's written is read back as the same document.

use docx::{Image, Writing, read, write};
use serde_json::{Value, json};

/// `data` written and read again.
fn again(data: &Value) -> Writing {
    let (mut w, blobs) = Writing::of(data);
    let png = |_| Image::of(b"\x89PNG\r\n\x1a\nnot really".to_vec()).unwrap();
    w.images = blobs.iter().map(png).collect();
    read(&write(&w)).unwrap()
}
/// A document of `blocks`, in order.
fn doc(blocks: Value, more: Value) -> Value {
    let all = blocks.as_array().unwrap();
    let ids: Vec<String> = (0..all.len()).map(|n| format!("w{n:x}")).collect();
    let by: serde_json::Map<String, Value> = ids.iter().cloned().zip(all.iter().cloned()).collect();
    let mut d = json!({"blocks": by, "order": ids, "title": "T & <t>",
        "page": {"paper": "a4", "margins": "normal", "landscape": false, "numbers": true}});
    d.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    d
}
/// That it all comes back.
fn same(data: &Value) {
    let back = again(data);
    let blobs = vec!["b".to_owned(); back.images.len()];
    let mut got = back.data(&blobs);
    got.as_object_mut().unwrap().remove("opening");
    assert_eq!(got["page"], data["page"]);
    for (id, block) in data["blocks"].as_object().unwrap() {
        assert_eq!(got["blocks"][id], *block, "{id}");
    }
    assert_eq!(got, *data);
}

#[test]
fn text_and_its_looks_come_back() {
    let styles = ["title", "subtitle", "h1", "h2", "h3", "body", "quote", "code"];
    let mut all: Vec<Value> =
        styles.iter().map(|s| json!({"style": s, "runs": [{"text": "Plain"}]})).collect();
    all.extend(styles.iter().map(|s| json!({"style": s, "level": 2, "runs": [{"text": "In"}]})));
    all.extend([
        json!({"style": "body", "align": "justify", "line": 2.0, "runs": [
            {"text": "a <b> & \"c\"\t"}, {"text": " bold", "bold": true}, {"text": "all", "italic": true, "strike": true,
             "underline": true, "font": "Gelasio", "size": 14.5, "color": "#c01c28", "highlight": "#fff3a3"},
        ]}),
        json!({"style": "h1", "align": "center", "runs": [{"text": "thin", "bold": false}]}),
        json!({"style": "body", "runs": [{"text": "see "}, {"text": "this", "link": "https://example.org/?a=1&b=2"},
            {"text": " or "}, {"text": "write", "link": "mailto:a@b.org", "bold": true}]}),
        json!({"style": "body", "runs": [], "end": {"bold": true, "size": 20.0}}),
        json!({"style": "body", "break": true, "runs": [{"text": "é 漢字 🌲"}]}),
    ]);
    same(&doc(json!(all), json!({})));
}

#[test]
fn lists_come_back_with_their_numbers() {
    let item = |list: &str, level: u8, on: bool| {
        let mut v = json!({"style": "body", "list": list, "runs": [{"text": "x"}]});
        if level > 0 {
            v["level"] = json!(level);
        }
        if on {
            v["goesOn"] = json!(true);
        }
        v
    };
    let gap = json!({"style": "body", "runs": [{"text": "between"}]});
    let (n, b) = ("number", "bullet");
    let all = json!([
        item(n, 0, false),
        item(n, 1, false),
        item(n, 1, false),
        item(n, 0, false),
        gap,
        item(n, 0, true),
        item(b, 1, false),
        item(n, 0, false),
        gap,
        item(n, 0, false),
        item(n, 0, false),
        gap,
        item(b, 0, false),
        item(b, 3, false),
        item(b, 0, false),
    ]);
    same(&doc(all, json!({})));
}

#[test]
fn tables_pictures_and_sections_come_back() {
    let cell = |row: &str, column: &str| json!({"table": "t1", "row": row, "column": column});
    let page = |paper: &str, landscape: bool, numbers: bool| json!({"paper": paper, "margins": "wide", "landscape": landscape, "numbers": numbers});
    let own = json!({"paper": "custom", "size": {"w": 500.0, "h": 700.0}, "margins": "custom",
        "sides": [40.0, 50.0, 60.0, 70.0], "landscape": false, "numbers": true});
    let all = json!([
        {"style": "body", "runs": [{"text": "before"}]},
        {"style": "body", "runs": [{"text": "a"}], "cell": cell("r4", "c2")},
        {"style": "body", "runs": [{"text": "more"}], "cell": cell("r4", "c2")},
        {"style": "body", "runs": [{"text": "b"}], "cell": cell("r4", "c3"), "align": "right"},
        {"style": "body", "runs": [], "cell": cell("r5", "c2")},
        {"style": "body", "list": "bullet", "runs": [{"text": "d"}], "cell": cell("r5", "c3")},
        {"style": "body", "runs": [{"text": "after"}]},
        {"style": "body", "align": "center", "picture": {"blob": {"$blob": "b"}, "w": 120.0, "h": 80.0}},
        {"style": "body", "runs": [{"text": "wide"}], "section": page("letter", true, false)},
        {"style": "body", "picture": {"blob": {"$blob": "b"}, "w": 60.0, "h": 40.0}, "section": own},
        {"style": "body", "runs": [{"text": "end"}]},
    ]);
    // As wide as the paper has room for, which is what a file says.
    let tables =
        json!({"t1": {"columns": [{"id": "c2", "w": 200.0}, {"id": "c3", "w": 402.0}], "head": true}});
    same(&doc(all, json!({"tables": tables})));
}

#[test]
fn what_cant_be_there_is_counted_and_nonsense_is_passed_over() {
    let data = json!({"blocks": {"a": {"runs": [{"text": "one"}]}, "b": 3, "c": {"runs": "x"},
        "d": {"picture": {"blob": 1}}}, "order": ["a", "gone", 4], "placed": {"p": {"kind": "rect"}, "q": null}});
    let (w, blobs) = Writing::of(&data);
    assert_eq!((w.paras.len(), blobs.len(), w.left_out["placed"]), (1, 0, 1));
    assert_eq!(read(&write(&w)).unwrap().paras[0].text(), "one");
    for data in [json!(null), json!({}), json!([])] {
        assert_eq!(read(&write(&Writing::of(&data).0)).unwrap().paras.len(), 1);
    }
}

#[test]
fn a_picture_there_isnt_is_left_out_and_the_rest_keep_theirs() {
    let picture = |b: &str| json!({"picture": {"blob": {"$blob": b}, "w": 10.0, "h": 10.0}});
    let data = doc(json!([picture("a"), picture("b"), picture("a"), picture("c")]), json!({}));
    let (mut w, blobs) = Writing::of(&data);
    assert_eq!(blobs, ["a", "b", "c"]);
    let png = |n: u8| Image::of(vec![0x89, b'P', b'N', b'G', n]);
    assert_eq!(w.keep_images(vec![None, png(1), png(2)]), 2);
    let back = read(&write(&w)).unwrap();
    let shown: Vec<_> =
        back.paras.iter().map(|p| p.picture.as_ref().map(|p| back.images[p.image].bytes[4])).collect();
    assert_eq!(shown, [None, Some(1), None, Some(2)]);
}

/// The section after a table starts after it, though Word has to say so in a paragraph.
#[test]
fn a_section_right_after_a_table_starts_there() {
    let data = doc(
        json!([
            {"runs": [{"text": "a"}], "cell": {"table": "t1", "row": "r", "column": "c"}},
            {"runs": [{"text": "after"}], "section": {"paper": "a5", "margins": "normal"}},
        ]),
        json!({"tables": {"t1": {"columns": [{"id": "c", "w": 1.0}]}}}),
    );
    let back = again(&data);
    let at = back.paras.iter().position(|p| p.section.is_some()).unwrap();
    assert_eq!(
        (back.paras[at].text(), &*back.paras[at].section.as_ref().unwrap().paper),
        ("after".into(), "a5")
    );
}
