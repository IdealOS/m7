//! Files Word itself saved, from two other projects' tests (`files/README.md`).

use docx::{read, write};

/// Each one's paragraphs, tables and pictures, the first words in it, and what's left out.
const FILES: [(&str, usize, usize, usize, &str, &str); 15] = [
    ("mammoth/footnote-hyperlink", 1, 0, 0, "", "footnote 1"),
    ("mammoth/footnotes", 1, 0, 0, "Ouch.", "footnote 2"),
    ("mammoth/simple-list", 2, 0, 0, "Apple", ""),
    ("mammoth/strict-format", 1, 0, 0, "Test", ""),
    ("mammoth/strikethrough", 1, 0, 0, "Today's Special: Salmon", ""),
    ("mammoth/tables", 6, 1, 0, "Above", ""),
    ("mammoth/text-box", 2, 0, 0, "Datum plane", ""),
    ("mammoth/tiny-picture", 1, 0, 1, "", ""),
    ("mammoth/underline", 1, 0, 0, "The Sunset Tree", ""),
    ("poi/ComplexNumberedLists", 17, 0, 0, "This is a document with", "numbering 7"),
    ("poi/SampleDoc", 7, 0, 0, "I am a test document", ""),
    ("poi/TestTableColumns", 19, 2, 0, "", ""),
    ("poi/VariousPictures", 9, 0, 2, "Sheet with various pictu", "picture 3"),
    ("poi/headerFooter", 1, 0, 0, "", "header 2"),
    ("poi/heading123", 6, 0, 0, "First paragraph", ""),
];

#[test]
fn files_word_saved_are_read_and_written_again_as_they_were() {
    for (name, paras, tables, pictures, first, left) in FILES {
        let path = format!("{}/tests/files/{name}.docx", env!("CARGO_MANIFEST_DIR"));
        let w = read(&std::fs::read(path).unwrap()).unwrap_or_else(|e| panic!("{name}: {e}"));
        let shown = w.paras.iter().filter(|p| p.picture.is_some()).count();
        assert_eq!((w.paras.len(), w.tables.len(), shown), (paras, tables, pictures), "{name}");
        let text = w.paras.iter().map(|p| p.text()).find(|t| !t.trim().is_empty()).unwrap_or_default();
        assert!(text.trim().starts_with(first), "{name}: {text}");
        let gone: Vec<String> = w.left_out.iter().map(|(k, n)| format!("{k} {n}")).collect();
        assert_eq!(gone.join(" "), left, "{name}");

        let again = read(&write(&w)).unwrap_or_else(|e| panic!("{name} again: {e}"));
        assert_eq!(again.images, w.images, "{name}");
        let blobs = vec![String::new(); w.images.len()];
        let (was, is) = (w.data(&blobs), again.data(&blobs));
        for part in ["blocks", "order", "page"] {
            assert_eq!(is[part], was[part], "{name}");
        }
        // Columns are written as wide as they're shown, which fills the page.
        for (id, t) in &w.tables {
            assert_eq!(again.tables[id].columns.len(), t.columns.len(), "{name}");
        }
    }
}
