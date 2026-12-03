//! Small PDFs written byte by byte, for tests here and in importd: no PDF files in
//! the repository, and every feature the reader handles in one place.
//!
//! The default is three pages with text in a standard font (the last turned a
//! quarter), an information dictionary in UTF-16 and PDFDocEncoding, and an
//! outline that reaches its pages by an explicit destination, a GoTo action and
//! a name in the `/Dests` name tree, plus one entry whose name goes nowhere.

/// What to put in a sample PDF.
#[derive(Debug, Clone, Default)]
pub struct Spec {
    /// Encrypted so that it needs a password (the empty one is wrong).
    pub encrypted: bool,
    /// The last outline entry's `/Next` goes back to the first.
    pub looped_outline: bool,
}

/// A sample PDF as bytes.
pub fn pdf(spec: &Spec) -> Vec<u8> {
    let text = |lines: &[&str]| {
        let mut s = String::from("BT /F1 18 Tf 72 720 Td");
        for (i, l) in lines.iter().enumerate() {
            if i > 0 {
                s.push_str(" 0 -24 Td");
            }
            s.push_str(&format!(" ({l}) Tj"));
        }
        s + " ET"
    };
    let stream = |body: String| format!("<< /Length {} >>\nstream\n{body}\nendstream", body.len());
    // "Garden Notes — Spring" in UTF-16BE, with its byte order mark.
    let title: String = std::iter::once(0xfeffu16)
        .chain("Garden Notes — Spring".encode_utf16())
        .map(|u| format!("{u:04X}"))
        .collect();
    let next = if spec.looped_outline { " /Next 8 0 R" } else { "" };
    let mut objects = vec![
        // 1: the catalog, with a name tree of destinations and a PDF 1.1 /Dests.
        "<< /Type /Catalog /Pages 2 0 R /Outlines 7 0 R \
         /Names << /Dests << /Names [(chap3) [5 0 R /Fit]] >> >> /Dests << /other [3 0 R /Fit] >> >>"
            .to_owned(),
        // 2: the page tree, its resources inherited by the pages.
        "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 /MediaBox [0 0 612 792] \
         /Resources << /Font << /F1 6 0 R >> >> >>"
            .to_owned(),
        "<< /Type /Page /Parent 2 0 R /Contents 12 0 R >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /Contents 13 0 R >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /Rotate 90 /Contents 14 0 R >>".to_owned(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_owned(),
        // 7–11: the outline.
        "<< /Type /Outlines /First 8 0 R /Last 11 0 R /Count 2 >>".to_owned(),
        "<< /Title (Spring) /Parent 7 0 R /Dest [3 0 R /Fit] /First 9 0 R /Last 10 0 R /Next 11 0 R /Count 2 >>"
            .to_owned(),
        "<< /Title (Tomatoes) /Parent 8 0 R /A << /S /GoTo /D [4 0 R /XYZ 0 792 0] >> /Next 10 0 R >>".to_owned(),
        "<< /Title (By name) /Parent 8 0 R /Prev 9 0 R /Dest (chap3) >>".to_owned(),
        format!("<< /Title (Nowhere) /Parent 7 0 R /Prev 8 0 R /Dest /nowhere{next} >>"),
        // 12–14: the pages' text.
        stream(text(&["Beans and peas", "Sow in March"])),
        stream(text(&["Tomatoes"])),
        stream(text(&["Peppers"])),
        // 15: the information dictionary. "Ann Gärtner" in PDFDocEncoding.
        format!(
            "<< /Title <{title}> /Author (Ann G\\344rtner) /Subject ( ) /CreationDate (D:20240301130000+01'00') >>"
        ),
    ];
    let mut trailer = String::from("/Root 1 0 R /Info 15 0 R");
    if spec.encrypted {
        // AES-256 (R6) with keys of zeros: no password opens it.
        let zeros = |n: usize| "00".repeat(n);
        objects.push(format!(
            "<< /Filter /Standard /V 5 /R 6 /Length 256 /P -4 /O <{}> /U <{}> /OE <{}> /UE <{}> /Perms <{}> \
             /CF << /StdCF << /CFM /AESV3 /AuthEvent /DocOpen /Length 32 >> >> /StmF /StdCF /StrF /StdCF >>",
            zeros(48),
            zeros(48),
            zeros(32),
            zeros(32),
            zeros(16)
        ));
        trailer.push_str(&format!(" /Encrypt 16 0 R /ID [<{0}> <{0}>]", zeros(16)));
    }
    write(&objects, &trailer)
}

/// A PDF of `objects` (numbered from 1) with a cross-reference table and
/// `trailer` (the trailer dictionary's entries besides `/Size`).
fn write(objects: &[String], trailer: &str) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for at in offsets {
        out.extend(format!("{at:010} 00000 n \n").bytes());
    }
    out.extend(
        format!("trailer\n<< /Size {} {trailer} >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).bytes(),
    );
    out
}
