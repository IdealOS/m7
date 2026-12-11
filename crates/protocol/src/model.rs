//! On-device models: `modeld` runs them in the background over documents, one
//! at a time, at idle priority (see `docs/pdf-indexer-plan.md`).
//!
//! modeld claims `model`. It answers no methods yet: it follows live queries and
//! writes what it finds as documents that link to what they describe. Its first
//! job is OCR: for each `Document` whose PDF has no text of its own (a scan), it
//! reads the words from pictures of its pages into `DocumentText`s with `ocr`
//! set, and records what it did in a `DocumentOcr`.

/// The name modeld claims.
pub const SERVICE: &str = "model";

/// The most pages of one document modeld reads with OCR. A 20-page scan is the
/// plan's example; this leaves room for a long one without one book holding the
/// queue for a day.
pub const MAX_OCR_PAGES: usize = 100;

/// A page whose own text is shorter than this, in characters, is a picture as far
/// as OCR is concerned: a scanned page's PDF text is empty or a stamp.
pub const MIN_PAGE_CHARS: usize = 50;
