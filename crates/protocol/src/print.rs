//! Printing: `printd` finds the AirPrint and IPP Everywhere printers on the network
//! and prints documents and pictures on them, so an app hands one over and can quit.
//!
//! printd claims `print`, and apps reach it with the `service:print` grant. An app
//! can't print by itself: it uses `ask`, and the compositor shows the user a dialog,
//! drawn where no app can draw, with the printer and how to print. What the user
//! chose there is what's printed. printd reads the document from `db` as the app that
//! asked, so an app prints only what it may read. What has no pages of its own, an
//! email or a note, the app hands over as it shows it (a [`PrintPage`]), and printd
//! splits it into pages of the paper chosen. The user may save those as a PDF instead,
//! which importd makes a `Document` of; the app hears only that it was saved.
//!
//! Tools and system services may `print` without asking, and give a printer's
//! `ipp://` address instead of naming one of those found.
//!
//! Jobs wait in a queue for each printer. An app sees and cancels only its own jobs,
//! unless it's granted `printers`; tools and system services see all of them.
//! Finished jobs are listed for a while, and nothing outlasts printd: jobs waiting
//! when it stops aren't printed.
//!
//! The default printer is the one the [`DEFAULT_KEY`] setting names, a
//! [`DefaultPrinter`]; with no such setting, the only printer there is, if there's
//! just one that can be used.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The name printd claims.
pub const SERVICE: &str = "print";

/// The setting that says which printer is the default: a [`DefaultPrinter`].
pub const DEFAULT_KEY: &str = "print.default";

/// The papers a PDF can be saved for, by [`Paper::name`]. The first is what a page is
/// split for until another is chosen.
pub const SAVED_PAPERS: &[&str] = &["na_letter_8.5x11in", "iso_a4_210x297mm", "na_legal_8.5x14in"];

/// The types of document that can be printed: PDFs, and pictures (JPEG or PNG), which
/// fill a page.
pub const PRINTABLE: &[&str] = &["Document", "Image"];

/// Most jobs waiting or printing at once, for every app together.
pub const MAX_JOBS: usize = 50;
/// Most copies of one job.
pub const MAX_COPIES: u32 = 99;
/// How many finished jobs `jobs` still lists.
pub const KEPT_JOBS: usize = 20;

/// printd's methods.
///
/// | method     | params           | result |
/// |------------|------------------|--------|
/// | `printers` | none             | [`PrintersResult`]: looks on the network, which takes about 2 s, unless it did lately |
/// | `printer`  | [`PrinterParams`] | [`PrinterDetails`], asked of the printer |
/// | `ask`      | [`AskToPrintParams`] | [`AskToPrintResult`], once the user has printed, saved or cancelled |
/// | `print`    | [`PrintParams`]  | [`PrintResult`], once the job is in the queue; not for apps |
/// | `jobs`     | none             | [`PrintJobs`] |
/// | `watch`    | none             | streamed: [`PrintJobs`] now and at each change |
/// | `cancel`   | [`CancelPrintParams`] | none |
pub mod method {
    pub const PRINTERS: &str = "printers";
    pub const PRINTER: &str = "printer";
    pub const ASK: &str = "ask";
    pub const PRINT: &str = "print";
    pub const JOBS: &str = "jobs";
    pub const WATCH: &str = "watch";
    pub const CANCEL: &str = "cancel";
}

/// printd's error codes, beside the bus's own.
pub mod code {
    /// No such printer on the network, or no default to print to.
    pub const NO_PRINTER: &str = "no_printer";
    /// The printer didn't answer.
    pub const UNREACHABLE: &str = "unreachable";
    /// A page to print can't be made into pages.
    pub const UNPRINTABLE: &str = "unprintable";
    /// The user chose Save as PDF, and it couldn't be saved.
    pub const NOT_SAVED: &str = "not_saved";
}

/// The [`DEFAULT_KEY`] setting's value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DefaultPrinter {
    /// Its [`PrinterInfo::id`].
    pub id: String,
    /// What it was called when it was chosen, to show while it's off.
    pub name: String,
}

/// A printer on the network, as it advertises itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PrinterInfo {
    /// The same for as long as it's the same printer, whatever it's called.
    pub id: String,
    pub name: String,
    /// Its make and model, if it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Where it is, as its owner put it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// Its address.
    pub uri: String,
    /// Whether it prints in colour, and on both sides, if it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplex: Option<bool>,
    /// Whether printd can print to it.
    pub usable: bool,
    /// Whether it's the default printer.
    pub default: bool,
}

/// `printers`'s answer, by name.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PrintersResult {
    pub printers: Vec<PrinterInfo>,
    /// The default printer when it isn't among them: off, or on another network.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_default: Option<DefaultPrinter>,
}

/// `printer`'s params.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PrinterParams {
    /// A [`PrinterInfo::id`]; the default printer if left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printer: Option<String>,
}

/// Which sides of the paper to print on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum PrintSides {
    #[default]
    One,
    /// Both, the sheet turning over like a book's page.
    Long,
    /// Both, turning over like a notepad's.
    Short,
}

/// A paper size. Its sides are hundredths of a millimetre.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Paper {
    /// Its PWG name, such as `na_letter_8.5x11in`.
    pub name: String,
    pub width: u32,
    pub height: u32,
}

/// What a printer can do, and how it is: `printer`'s answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PrinterDetails {
    pub id: String,
    pub name: String,
    pub color: bool,
    /// The ways it can print on paper, one side first.
    pub sides: Vec<PrintSides>,
    /// The most copies it makes of a job.
    pub copies: u32,
    /// The sizes it takes.
    pub paper: Vec<Paper>,
    /// The names of the sizes it has loaded, if it knows.
    pub loaded: Vec<String>,
    /// The size it uses unless told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usual: Option<String>,
    /// Whether it has stopped until someone sees to it.
    pub stopped: bool,
    /// What's wrong or soon will be, in words: `toner or ink is low`.
    pub problems: Vec<String>,
}

/// `ask`'s params: one or the other.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AskToPrintParams {
    /// The document to print, one of [`PRINTABLE`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    /// What to print that isn't a document with pages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<PrintPage>,
    /// The sides of the paper it's meant for, as a folded card's are, for the dialog to
    /// start with. The user can still choose others.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sides: Option<PrintSides>,
}

/// Something an app shows that has no pages of its own, for printd to split into
/// pages: an HTML tree, as an `html` node takes, or plain text.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PrintPage {
    /// What the job is called, and the heading if there's one.
    pub title: String,
    /// Prints the title above the page, with these lines under it: `From: Ann`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heading: Option<Vec<PageLine>>,
    /// The `html` node's `doc`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<Value>,
    /// Its `firstParty`: the app wrote the HTML.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub first_party: bool,
    /// Its `images`: blobs' hashes, by the name the tree gives a picture. The app must
    /// be able to read them; one it can't is left out.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub images: BTreeMap<String, String>,
    /// Plain text, its spaces and line breaks kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// What plain text is set in.
    #[serde(default)]
    pub font: PageFont,
    /// A table, such as a spreadsheet's, in place of `html` and `text`. It has no `heading`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<PrintTable>,
}

/// A table to print: cells in rows and columns, over as many pages down and then
/// across as they need. Lengths are in CSS pixels, 96 to the inch.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PrintTable {
    /// How wide each column is.
    pub columns: Vec<f32>,
    /// How many rows there are.
    pub rows: u32,
    pub row_height: f32,
    /// The rows that are of another height than `row_height`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tall_rows: Vec<PrintRow>,
    /// How big the text is.
    pub text_size: f32,
    /// How many of the first rows are at the top of every page.
    #[serde(default)]
    pub head_rows: u32,
    /// How many of the first columns are at the left of every page.
    #[serde(default)]
    pub head_columns: u32,
    /// Make it smaller, if it's too wide, so that all its columns are on each page.
    #[serde(default)]
    pub fit_width: bool,
    /// Print it with the paper on its side.
    #[serde(default)]
    pub sideways: bool,
    /// Those with something in them, in any order.
    pub cells: Vec<PrintCell>,
    /// What lies over the cells, such as charts, each over those before it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drawings: Vec<PrintDrawing>,
}

/// Something drawn over the cells of a [`PrintTable`]. Pages are split beside it, not
/// through it, if it fits on one. What's past the table's edges is left out.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PrintDrawing {
    /// From the table's left, in its own lengths.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// First to last, each over those before it, and from the drawing's own top left.
    #[serde(default)]
    pub shapes: Vec<PrintShape>,
    /// Over the shapes.
    #[serde(default)]
    pub words: Vec<PrintWords>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PrintShape {
    /// SVG path data.
    pub d: String,
    /// What it's filled with, as `#rrggbb`; nothing if left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
    /// A line along it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<PrintLine>,
}

/// A line of text in a [`PrintDrawing`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PrintWords {
    pub x: f32,
    /// The top of its line, which is half as tall again as the text.
    pub y: f32,
    /// The room it's aligned in. It's cut off there if it's wider.
    pub w: f32,
    pub text: String,
    pub size: f32,
    #[serde(default)]
    pub align: PrintAlign,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bold: bool,
    /// As `#rrggbb`; black if left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// How tall a row of a [`PrintTable`] is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PrintRow {
    /// From 0.
    pub row: u32,
    pub height: f32,
}

/// A cell of a [`PrintTable`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PrintCell {
    /// From 0.
    pub row: u32,
    /// From 0.
    pub column: u32,
    /// Its text, with a `\n` between lines. None are broken here.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// How many columns the text may go across, this one and those after it; 1 if left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<u32>,
    #[serde(default)]
    pub align: PrintAlign,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bold: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    /// The text's colour, as `#rrggbb`; black if left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// What's behind this cell, as `#rrggbb`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
    /// The lines at its sides. One between two cells can be either's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub borders: Option<PrintBorders>,
}

/// The lines round a [`PrintCell`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PrintBorders {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top: Option<PrintLine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<PrintLine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bottom: Option<PrintLine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<PrintLine>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PrintLine {
    /// How thick it is.
    pub width: f32,
    /// As `#rrggbb`; black if left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum PrintAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// A line of a [`PrintPage`]'s heading.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PageLine {
    /// Printed bold: `From:`.
    pub label: String,
    pub text: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum PageFont {
    #[default]
    Sans,
    Serif,
    Mono,
}

/// `ask`'s answer.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AskToPrintResult {
    /// The [`PrintJob::id`] to look for in `watch`; none if the user cancelled, or saved
    /// it instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<u64>,
    /// The user saved it as a PDF, which is among their documents now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub saved: bool,
}

/// `print`'s params. What's left out suits the printer.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PrintParams {
    /// The document to print, one of [`PRINTABLE`].
    pub doc: String,
    /// A [`PrinterInfo::id`]; the default printer if left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printer: Option<String>,
    /// The first and last page, from 1; all of them if left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pages: Option<(u32, u32)>,
    /// At most [`MAX_COPIES`], and what the printer makes; 1 if left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copies: Option<u32>,
    #[serde(default)]
    pub sides: PrintSides,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<bool>,
    /// A [`Paper::name`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paper: Option<String>,
    /// Dots an inch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dpi: Option<u32>,
}

/// `print`'s answer: the [`PrintJob::id`] to look for in `watch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PrintResult {
    pub job: u64,
}

/// `cancel`'s params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CancelPrintParams {
    pub job: u64,
}

/// How far a job has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum PrintState {
    /// Waiting for the jobs before it.
    Waiting,
    /// Its pages are being drawn and sent.
    Sending,
    /// The printer has all of it.
    Printing,
    /// Being cancelled: a sheet or two may still come out.
    Cancelling,
    Done,
    Cancelled,
    Failed,
}

impl PrintState {
    /// Whether nothing more will happen to the job.
    pub fn over(self) -> bool {
        matches!(self, PrintState::Done | PrintState::Cancelled | PrintState::Failed)
    }
}

/// A print job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PrintJob {
    pub id: u64,
    /// The document's title.
    pub title: String,
    /// The app that asked, if one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// The printer's id and name.
    pub printer: String,
    pub printer_name: String,
    pub state: PrintState,
    /// How many pages it has (0 until they're counted), and how many are sent.
    pub pages: u32,
    pub sent: u32,
    /// What it's held up by, in words, while that lasts: `out of paper`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// Why it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// When it was asked for, in ms since the epoch.
    pub created: i64,
}

/// `jobs`'s answer, and each part of `watch`: oldest first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PrintJobs {
    pub jobs: Vec<PrintJob>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_document_is_needed_to_print() {
        let p: PrintParams = serde_json::from_value(json!({"doc": "d"})).unwrap();
        assert_eq!(p, PrintParams { doc: "d".into(), ..PrintParams::default() });
        let p: PrintParams =
            serde_json::from_value(json!({"doc": "d", "pages": [2, 5], "sides": "long"})).unwrap();
        assert_eq!((p.pages, p.sides), (Some((2, 5)), PrintSides::Long));
    }
}
