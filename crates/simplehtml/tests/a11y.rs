//! The accessibility tree: roles and names from the markup and ARIA, what
//! only places things left out, and hidden things gone.

use simplehtml::a11y::{dump, tree};
use simplehtml::layout::{FixedMeasure, layout};
use simplehtml::{Role, normalize};

fn read(html: &str) -> String {
    let doc = normalize(html);
    dump(&tree(&doc, &layout(&doc, 600.0, &mut FixedMeasure, &|_| None)))
}

#[test]
fn layout_tables_and_boxes_read_as_what_they_hold() {
    let t = read(
        "<table width='600'><tr><td><div><h1>Sale</h1></div></td><td><p>Ends <strong>Friday</strong></p></td></tr></table>",
    );
    assert_eq!(
        t,
        "Document\n  Heading(1) \"Sale\"\n    Text \"Sale\"\n  Paragraph\n    Text \"Ends\"\n    Strong\n      Text \"Friday\"\n"
    );
}

#[test]
fn data_tables_keep_their_structure() {
    let t = read("<table><tr><th>Day</th><th>Time</th></tr><tr><td>Mon</td><td>9:00</td></tr></table>");
    assert!(t.contains("Table\n"), "{t}");
    assert!(t.contains("ColumnHeader \"Day\""), "{t}");
    assert!(t.contains("Cell \"9:00\""), "{t}");
}

#[test]
fn names_come_from_labels_alt_text_and_content() {
    let t = read(
        "<a href='https://x.example/a'><img src='cid:logo' alt='Acme'></a>\
         <a href='https://x.example/b' aria-label='Open your account'>Click here</a>\
         <span role='button' title='Sends it now'>Send</span>\
         <img src='cid:spacer' alt=''>",
    );
    assert!(t.contains("Link \"Acme\" -> https://x.example/a\n    Image \"Acme\""), "{t}");
    assert!(t.contains("Link \"Open your account\" -> https://x.example/b"), "{t}");
    assert!(t.contains("Button \"Send\" (Sends it now)"), "{t}");
    // A decorative image is left out.
    assert!(!t.contains("Image\n"), "{t}");
}

#[test]
fn hidden_things_and_closed_details_are_left_out() {
    let t = read(
        "<p style='display:none'>gone</p><p aria-hidden='true'>also gone</p>\
         <span style='visibility:hidden'>invisible</span>\
         <details><summary>More</summary><p>inside</p></details>",
    );
    assert!(!t.contains("gone") && !t.contains("invisible") && !t.contains("inside"), "{t}");
    assert!(t.contains("Group collapsed\n    Button \"More\""), "{t}");
}

#[test]
fn landmarks_and_roles_from_aria() {
    let doc = normalize(
        "<div role='navigation' aria-label='Menu'><a href='#a'>A</a></div><div role='main'><h2>Hi</h2></div>",
    );
    let l = layout(&doc, 600.0, &mut FixedMeasure, &|_| None);
    let nodes = tree(&doc, &l);
    let nav = nodes.iter().find(|n| n.role == Role::Navigation).expect("a navigation landmark");
    assert_eq!(nav.name.as_deref(), Some("Menu"));
    assert!(nav.bounds.is_some_and(|b| b.h > 0.0), "with where it is");
    assert!(nodes.iter().any(|n| n.role == Role::Main));
}
