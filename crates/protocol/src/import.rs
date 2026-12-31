//! Importing: `importd` copies files into the database as typed documents, their
//! bytes as blobs.
//!
//! importd claims `import`, and apps reach it with the `service:import` grant. It
//! acts with its own rights (it writes many types). Files come from a source: a
//! USB drive (FAT or exFAT, listed by `drives`), a share on another computer (SMB:
//! computers found with `computers`, their shares listed with `shares`), or on a development machine a directory under the root
//! importd was started with. A drive or share is mounted read-only only while it's
//! browsed or imported from; a share's password is kept in `secretsd`, stored once
//! with `login`.
//!
//! Each file becomes one document: `.txt` and `.md` files a `TextDocument`,
//! an Excel file a `Spreadsheet`, and so is a `.csv` or `.tsv` file (only when it's opened),
//! images (PNG, JPEG, GIF, HEIC, WebP) an `Image`, music (MP3, FLAC, AAC/M4A,
//! Ogg, Opus, WAV, AIFF) a `Track` with what its tags say and its cover art, and
//! a PDF a `Document` with what it says about itself, its outline and a thumbnail,
//! plus a `DocumentText` for each page that has text, so search finds the page.
//! A video (MP4, M4V, MOV, MKV with H.264) becomes a `Video` with its size,
//! length and frame rate and a `poster` frame, which videod reads and decodes
//! (see [`crate::video`]); one videod can't play fails.
//! Other files are listed but not imported. Every document records where it came from in
//! `source` ([`SOURCE_FIELD`]), with the file's SHA-256, so importing the same
//! file again finds it and skips it: a large import that was interrupted resumes
//! cheaply.
//!
//! A picture's `Image` also gets what its EXIF says: `taken` (else a date in the
//! file's name, else the file's modification time), `camera`, `location` and
//! `orientation`, and a JPEG or PNG a `thumb`, a JPEG about 256 pixels on its
//! short side, upright. `refresh` reads the pictures already imported without a
//! `thumb` or `taken` again, from their stored blobs, and fills those in.
//!
//! A `Track` whose file has no cover gets the album's from another of its
//! tracks, or one looked up online (the iTunes Search API, by album title and
//! artist), stored as a blob in its `artwork`; an album with no match found gets
//! `coverChecked` (when, in ms) on its tracks and isn't asked about for 30 days.
//! That happens after an import of music and in a `refresh`, in a change set
//! of its own.

use serde::{Deserialize, Serialize};

/// The name importd claims.
pub const SERVICE: &str = "import";

/// The type of an Excel file.
pub const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

/// Sheets, the one app that may have CSV and Excel files saved, and all it may ask for.
pub const SHEETS_APP: &str = "org.moxon-os.sheets";

/// Writer, the one app that may have a Word file saved, and all it may ask for.
pub const WRITER_APP: &str = "org.moxon-os.writer";

/// Mail, which may look through drives and shares and copy a file to attach, and no more.
pub const MAIL_APP: &str = "org.moxon-os.mail";

/// The document field holding where an imported document came from: `{from,
/// path, hash, imported}` (see [`Origin`]).
pub const SOURCE_FIELD: &str = "source";

/// Largest text file imported as a `TextDocument`'s body, in bytes (a document's
/// data is at most 1 MiB).
pub const MAX_TEXT_BYTES: u64 = 512 * 1024;

/// importd's methods.
///
/// | method   | params            | result |
/// |----------|-------------------|--------|
/// | `drives` | none              | [`DrivesResult`]: the USB drives plugged in |
/// | `computers` | none           | [`ComputersResult`]: computers sharing files on the local network |
/// | `shares` | [`SharesParams`]  | [`SharesResult`]: the shares a computer offers that account |
/// | `login`  | [`LoginParams`]   | null: the password is kept for that computer and user |
/// | `logins` | none              | [`LoginsResult`]: the computers and users importd keeps a password for |
/// | `logout` | [`LogoutParams`]  | null: the kept password is forgotten (there may have been none) |
/// | `browse` | [`BrowseParams`]  | [`BrowseResult`] |
/// | `import` | [`ImportParams`]  | [`ImportStatus`]: the import has started |
/// | `status` | none              | [`ImportStatus`] |
/// | `watch`  | none, streamed    | parts: [`ImportStatus`], now and as it changes (at most every 100 ms); it never ends |
/// | `refresh` | none             | [`ImportStatus`]: the refresh has started |
/// | `find_covers` | [`FindCoversParams`], streamed | parts: a [`FoundCover`] each, as its picture arrives; it ends with [`FindCoversResult`] |
/// | `undo`   | [`crate::db::UndoParams`] | [`crate::db::UndoResult`]: an import taken back |
/// | `open`   | [`OpenPathParams`] | [`OpenResult`]: the file is a document (imported now, or before) and is open in the app for its type |
/// | `open_file` | [`OpenFileParams`] and one descriptor | [`OpenResult`]: the same, for a file another service sends (maild: an email's attachment) |
/// | `import_file` | [`OpenFileParams`] and one descriptor | [`OpenResult`]: the same, but it isn't opened; for backupd only (a file sent from another computer) |
/// | `save_pdf` | [`SavePdfParams`] and one descriptor | [`SavedPdf`]: the PDF is a document; for printd only |
/// | `save_capture` | [`OpenFileParams`] and one descriptor | [`SavedCapture`]: a picture of the screen is an `Image`, a recording of it (`.mp4`) a `Video`; for the compositor only |
/// | `save_csv` | [`SaveCsvParams`] | [`SavedCsv`]: a `Spreadsheet` as a CSV file; for Sheets only |
/// | `save_excel` | [`SaveExcelParams`] | [`SavedExcel`]: a `Spreadsheet` as an Excel file; for Sheets only |
/// | `save_word` | [`SaveWordParams`] | [`SavedWord`]: a `Writing` as a Word file; for Writer only |
/// | `copy_file` | [`OpenPathParams`] | [`CopiedFile`]: the file, read in as a blob, for the clipboard |
/// | `read_text` | [`OpenPathParams`] | [`TextFile`]: what a text file says, kept nowhere |
/// | `save_text` | [`SaveTextParams`] | null: the file is on the drive |
/// | `delete_text` | [`DeleteTextParams`] | null: the file is gone |
///
/// A `.csv` or `.tsv` file becomes a `Spreadsheet` holding its text in `csv`, which Sheets
/// makes cells of. Only `open`, `open_file` and `import_file` make one: an `import` passes
/// them by, as one in a folder may be a password manager's export.
///
/// An `.xlsx` or `.xlsm` file becomes a `Spreadsheet` too, with what its sheets have in
/// `excel` (the `xlsx` crate's `Workbook`), which Sheets makes cells of.
///
/// `read_text` is for the Passwords app only: it reads another password manager's
/// export, which mustn't end up in the database (or its backups) as a blob would.
/// Beside it, and for that app only too, are the two methods that write to a USB
/// drive: `save_text` makes a new file at its top (an export of the vault), and
/// `delete_text` deletes a `.csv` or `.json` file (an export that's been imported).
/// Shares are never written to.
///
/// `copy_file` reads one file of at most [`MAX_COPY_FILE_BYTES`] into db as a
/// blob and imports nothing: Files copies it so it can be pasted, and Mail attaches it
/// to a message. Sources stay read-only.
///
/// Mail may call only `drives`, `computers`, `logins`, `shares`, `browse` and `copy_file`.
///
/// `open` and `open_file` import one file as an import does, unless a
/// document of the same contents is there already, and then ask session to
/// open that document, which grants the app it opens in only that document.
/// They count as an import while they run, so they wait for none. `import_file`
/// is `open_file` without the opening, for files of up to [`MAX_IMPORT_FILE_BYTES`].
///
/// `save_pdf` keeps the PDF printd made of what an app shows, when the user chose
/// Save as PDF in the print dialog. Its document is as an imported file's is, unless one of
/// the same contents is there already. It isn't opened, isn't an import `status` tells
/// of, and works while one runs. One that fails leaves nothing behind.
///
/// `save_capture` keeps a picture or recording the compositor made of the screen, as an import of its
/// file would. It isn't an import `status` tells of, and works while one runs.
///
/// `save_csv` keeps the text Sheets made of a `Spreadsheet` as a `SheetFile`, `save_excel`
/// makes an Excel file of what's in one and keeps that as another, and `save_word` makes a
/// Word file of a `Writing` and keeps it as a `WordFile`. Saving the same one again as the
/// same kind of file replaces. Nothing is written to a drive. It works while an import runs.
///
/// One import (or refresh) runs at a time; `status` tells where it is and `watch` follows it. Everything one
/// import makes is one change set ([`ImportStatus::change_set`]), which `undo`
/// takes back (an app can't undo importd's change sets through db itself). A
/// refresh's `total` is the pictures it reads again, `imported` those it filled
/// something in for (all in one change set), and `skipped` those with nothing new.
///
/// `find_covers` searches iTunes and MusicBrainz for what a person typed and
/// changes nothing: the app sets a track's `artwork` to the cover they pick. It's
/// `unreachable` when neither could be asked, or looking covers up is turned off.
pub mod method {
    pub const DRIVES: &str = "drives";
    pub const COMPUTERS: &str = "computers";
    pub const SHARES: &str = "shares";
    pub const LOGIN: &str = "login";
    pub const LOGINS: &str = "logins";
    pub const LOGOUT: &str = "logout";
    pub const BROWSE: &str = "browse";
    pub const IMPORT: &str = "import";
    pub const STATUS: &str = "status";
    pub const WATCH: &str = "watch";
    pub const UNDO: &str = "undo";
    pub const REFRESH: &str = "refresh";
    pub const FIND_COVERS: &str = "find_covers";
    pub const OPEN: &str = "open";
    pub const OPEN_FILE: &str = "open_file";
    pub const IMPORT_FILE: &str = "import_file";
    pub const SAVE_PDF: &str = "save_pdf";
    pub const SAVE_CAPTURE: &str = "save_capture";
    pub const SAVE_CSV: &str = "save_csv";
    pub const SAVE_EXCEL: &str = "save_excel";
    pub const SAVE_WORD: &str = "save_word";
    pub const COPY_FILE: &str = "copy_file";
    pub const READ_TEXT: &str = "read_text";
    pub const SAVE_TEXT: &str = "save_text";
    pub const DELETE_TEXT: &str = "delete_text";
}

/// The largest file `read_text` reads, in bytes: it has to fit in one message
/// ([`crate::bus::MAX_FRAME_BYTES`]) once its quotes are escaped.
pub const MAX_READ_TEXT_BYTES: u64 = 2 * 1000 * 1000;

/// Params of `save_text`: make file `name`, which mustn't be there yet, at the top of
/// the USB drive with this `serial`.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SaveTextParams {
    pub serial: String,
    pub name: String,
    pub text: String,
}

impl std::fmt::Debug for SaveTextParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SaveTextParams({} on {}, {} bytes)", self.name, self.serial, self.text.len())
    }
}

/// Params of `delete_text`: delete the file at `path` on the USB drive with this
/// `serial`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DeleteTextParams {
    pub serial: String,
    pub path: String,
}

/// Result of `read_text`.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TextFile {
    pub text: String,
}

// It may be a file of passwords.
impl std::fmt::Debug for TextFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TextFile({} bytes)", self.text.len())
    }
}

/// The largest file `copy_file` reads, in bytes: what Gmail sends.
pub const MAX_COPY_FILE_BYTES: u64 = 25 * 1000 * 1000;

/// Result of `copy_file`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CopiedFile {
    /// Its name, without the folders.
    pub name: String,
    /// Its type, by its name's ending (`application/octet-stream` if unknown).
    pub mime: String,
    pub size: u64,
    /// The blob's SHA-256.
    pub blob: String,
}

/// A file's type by the ending of its `name`: the common ones, else
/// `application/octet-stream`.
pub fn mime_of(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "pdf" => "application/pdf",
        "txt" | "text" | "log" => "text/plain",
        "md" | "markdown" => "text/markdown",
        "csv" => "text/csv",
        "tsv" => "text/tab-separated-values",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "zip" => "application/zip",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "doc" => "application/msword",
        "xls" => "application/vnd.ms-excel",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => XLSX,
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}

/// The kinds of file importd imports, by the endings of their names.
pub const EXTENSIONS: &[(Kind, &[&str])] = &[
    (Kind::Text, &["txt", "text", "md", "markdown", "opml"]),
    (Kind::Table, &["csv", "tsv"]),
    (Kind::Image, &["png", "jpg", "jpeg", "gif", "heic", "heif", "webp"]),
    (Kind::Audio, &["mp3", "flac", "m4a", "aac", "ogg", "oga", "opus", "wav", "aiff", "aif", "alac"]),
    (Kind::Pdf, &["pdf"]),
    (Kind::Word, &["docx", "docm", "doc"]),
    (Kind::Excel, &["xlsx", "xlsm", "xls"]),
    (Kind::Video, &["mp4", "m4v", "mov", "mkv"]),
];

/// The kind of file `name` is, by its extension: [`Kind::Other`] isn't imported.
pub fn kind_of(name: &str) -> Kind {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    EXTENSIONS.iter().find(|(_, all)| all.contains(&ext.as_str())).map_or(Kind::Other, |(kind, _)| *kind)
}

/// The largest file `open_file` takes, in bytes (Gmail's attachments are at
/// most 25 MB).
pub const MAX_OPEN_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// The largest file `import_file` takes, in bytes: a video of some minutes.
pub const MAX_IMPORT_FILE_BYTES: u64 = 1024 * 1024 * 1024;

/// Params of `open`: file `path` of `source`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OpenPathParams {
    pub source: Source,
    pub path: String,
}

/// Params of `open_file`, `import_file` and `save_capture`: the file sent with it is called `name` (its
/// extension says its kind) and came `from` somewhere ("Mail"), as its
/// document's [`Origin`] says.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OpenFileParams {
    pub name: String,
    pub from: String,
}

/// Params of `save_pdf`: the PDF sent with it is `title`'s (its document's name, unless
/// the PDF gives one), and app `from` showed it ("Mail"), as its document's [`Origin`] says.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SavePdfParams {
    pub title: String,
    pub from: String,
}

/// Result of `save_pdf`: the PDF's document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SavedPdf {
    pub doc: String,
}

/// Result of `save_capture`: its document, and the file's own blob.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SavedCapture {
    pub doc: String,
    /// The blob's SHA-256.
    pub blob: String,
}

/// Params of `save_csv`: the `Spreadsheet`, and what its file is to say.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SaveCsvParams {
    pub doc: String,
    pub text: String,
}

/// Result of `save_csv`: the `SheetFile`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SavedCsv {
    pub doc: String,
}

/// Params of `save_excel`: the `Spreadsheet`, and what's in it, as the `xlsx` crate's `Workbook`:
/// its sheets' cells with what their formulas come to, which only Sheets works out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SaveExcelParams {
    pub doc: String,
    pub book: serde_json::Value,
}

/// Result of `save_excel`: the `SheetFile`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SavedExcel {
    pub doc: String,
}

/// Params of `save_word`: the `Writing` to make a file of.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SaveWordParams {
    pub doc: String,
}

/// Result of `save_word`: the `WordFile`, and what isn't in it, by kind (`placed`,
/// `picture`), and how many of each there were.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SavedWord {
    pub doc: String,
    #[serde(default)]
    pub left_out: std::collections::BTreeMap<String, u32>,
}

/// Result of `open`, `open_file` and `import_file`: the file's document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OpenResult {
    pub doc: String,
}

/// The longest search `find_covers` takes, in characters.
pub const MAX_COVER_SEARCH: usize = 200;

/// Params of `find_covers`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FindCoversParams {
    /// What to search for: an album's title, its artist, or both.
    pub text: String,
    /// A `Track` of the album. An app that may read it may read the covers found,
    /// which are cached for it for a day ([`crate::db`], `cache_blob`).
    pub track: String,
}

/// A part of `find_covers`: an album found, and its cover.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FoundCover {
    pub title: String,
    pub artist: String,
    /// The cover, 500 or 600 pixels square: a blob's hash.
    pub blob: String,
}

/// How `find_covers` ends.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FindCoversResult {
    /// The places that couldn't be asked (`iTunes`, `MusicBrainz`): a search
    /// again later may find more.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
}

/// Error codes importd sends, besides the broker's.
pub mod code {
    /// No such folder or file in the source, or no such drive plugged in.
    pub const NOT_FOUND: &str = "not_found";
    /// The share couldn't be mounted: it's unreachable, the password is wrong or
    /// missing (see `login`), or there's no such share.
    pub const UNREACHABLE: &str = "unreachable";
    /// An import is already running.
    pub const BUSY: &str = "busy";
    /// The disk documents are kept on is nearly full, or these files wouldn't fit.
    pub const NO_ROOM: &str = "no_room";
}

/// Where files come from.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// A share on another computer, over SMB: macOS File Sharing, Windows, a NAS.
    Share {
        /// The computer's address (or a name it resolves to).
        host: String,
        /// The share's name (a shared folder on a Mac).
        share: String,
        user: String,
        /// The SMB port, if not 445.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        port: Option<u16>,
    },
    /// A directory on this machine, under the root importd was started with
    /// (`--dir`); for development and tests.
    Dir { path: String },
    /// A USB drive, by its volume serial number ([`UsbDrive::serial`]), which stays
    /// the same from one plug-in to the next.
    Drive { serial: String },
}

impl Source {
    /// The source as a URL-like name, for documents' `source.from` and for people:
    /// `smb://user@host/share`, `smb://user@host:1445/share`, `dir:/path` or
    /// `usb:1A2B-3C4D`.
    pub fn name(&self) -> String {
        match self {
            Source::Share { host, share, user, port: None } => format!("smb://{user}@{host}/{share}"),
            Source::Share { host, share, user, port: Some(p) } => format!("smb://{user}@{host}:{p}/{share}"),
            Source::Dir { path } => format!("dir:{path}"),
            Source::Drive { serial } => format!("usb:{serial}"),
        }
    }

    /// The source a name from [`Source::name`] stands for.
    pub fn parse(name: &str) -> Result<Source, String> {
        if let Some(path) = name.strip_prefix("dir:") {
            return Ok(Source::Dir { path: path.into() });
        }
        if let Some(serial) = name.strip_prefix("usb:") {
            return if is_serial(serial) {
                Ok(Source::Drive { serial: serial.into() })
            } else {
                Err(format!("{name:?} isn't usb: and a serial number like 1A2B-3C4D"))
            };
        }
        let bad = || format!("{name:?} isn't smb://user@host[:port]/share or dir:/path");
        let rest = name.strip_prefix("smb://").ok_or_else(bad)?;
        let (user, rest) = rest.split_once('@').ok_or_else(bad)?;
        let (authority, share) = rest.split_once('/').ok_or_else(bad)?;
        let share = share.trim_end_matches('/');
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, p)) if !h.contains(']') || h.ends_with(']') => {
                (h.trim_matches(['[', ']']), Some(p.parse::<u16>().map_err(|_| bad())?))
            }
            _ => (authority.trim_matches(['[', ']']), None),
        };
        if user.is_empty() || host.is_empty() || share.is_empty() || share.contains('/') {
            return Err(bad());
        }
        Ok(Source::Share { host: host.into(), share: share.into(), user: user.into(), port })
    }
}

/// Whether `s` is written as a volume serial number: `1A2B-3C4D`.
pub fn is_serial(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 9
        && b[4] == b'-'
        && b.iter().enumerate().all(|(i, c)| i == 4 || c.is_ascii_digit() || (b'A'..=b'F').contains(c))
}

/// A USB drive that's plugged in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UsbDrive {
    /// Its volume serial number, as Windows shows it (`1A2B-3C4D`): what
    /// [`Source::Drive`] names it by.
    pub serial: String,
    /// Its name, if it has one importd can read (FAT drives usually do).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Its size in bytes.
    pub bytes: u64,
}

/// Result of `drives`: the USB drives plugged in that nothing else is using,
/// by serial number.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DrivesResult {
    pub drives: Vec<UsbDrive>,
}

/// A computer sharing files over SMB, found on the local network with Bonjour
/// (mDNS, `_smb._tcp`): macOS File Sharing, a NAS, Samba.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Computer {
    /// The name it shows: "Joshua's MacBook Air".
    pub name: String,
    /// Its host name: "Joshuas-MacBook-Air.local".
    pub host: String,
    pub port: u16,
    /// Its IPv4 address, if it gave one: what a share's address should use,
    /// since the device can't look up `.local` names itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
}

/// Result of `computers`: the ones that answered within a second or two, by name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ComputersResult {
    pub computers: Vec<Computer>,
}

/// Params of `shares`: list the shares computer `host` offers `user`. With a
/// `password`, importd signs in with it and, if that works, keeps it (as
/// `login` does); without one it uses the password it kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SharesParams {
    /// Its address or name: what a share's address would use.
    pub host: String,
    pub user: String,
    /// SMB's port, 445, if not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
}

/// A folder a computer shares.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteShare {
    /// What a share's address ends with: `Music`.
    pub name: String,
    /// What the computer says about it, if anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
}

/// Result of `shares`: the computer's folders, by name (not its hidden or
/// administrative shares, like `IPC$` or `C$`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SharesResult {
    pub shares: Vec<RemoteShare>,
}

/// Params of `login`: keep `password` for `user` on computer `host`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LoginParams {
    pub host: String,
    pub user: String,
    pub password: String,
}

/// A computer and user importd keeps a password for (in secretsd, where only
/// importd can read it): what [`LoginsResult`] lists. Apps learn who is logged
/// in where, never the password.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Login {
    /// The computer's address or name, as `login` or `shares` was given it.
    pub host: String,
    pub user: String,
}

/// Result of `logins`, by computer and then user.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LoginsResult {
    pub logins: Vec<Login>,
}

/// Params of `logout`: forget the password kept for `user` on computer `host`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LogoutParams {
    pub host: String,
    pub user: String,
}

/// Params of `browse`: what's in folder `path` of `source` (`""` is its top).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BrowseParams {
    pub source: Source,
    /// A path inside the source, folders separated by `/`; no `..`.
    #[serde(default)]
    pub path: String,
}

/// What a file is, by its name, and so what importing it makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Folder,
    /// `.txt`, `.md` and `.opml`: a `TextDocument`.
    Text,
    /// `.csv` and `.tsv`: a `Spreadsheet`, when one is opened.
    Table,
    /// An `Image`.
    Image,
    /// Music: a `Track`.
    Audio,
    /// `.pdf`: a `Document`, and a `DocumentText` per page with text.
    Pdf,
    /// `.docx`: a `Writing`, one of Writer's documents. `.doc` too, which is refused.
    Word,
    /// `.xlsx`: a `Spreadsheet`. `.xls` too, which is refused.
    Excel,
    /// `.mp4`, `.m4v`, `.mov` and `.mkv`: a `Video`.
    Video,
    /// Anything else, not imported.
    Other,
}

/// One entry of a folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
    /// Bytes (0 for a folder).
    pub size: u64,
    /// When it was last changed, in ms since the epoch, if the source says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<i64>,
    /// Whether a file of this name and size has been imported (from anywhere) and
    /// is still there. A guess for people: importing goes by the file's contents.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub imported: bool,
}

/// Result of `browse`: the folder's entries, folders first, then by name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BrowseResult {
    pub entries: Vec<Entry>,
}

/// Params of `import`: copy in `paths` of `source`, files and whole folders.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ImportParams {
    pub source: Source,
    pub paths: Vec<String>,
}

/// What importd is doing, or last did.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ImportStatus {
    /// Whether an import is running.
    pub running: bool,
    /// The source of the running (or last) import, as [`Source::name`] gives it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Files found to import, and how many have been dealt with.
    pub total: u64,
    pub done: u64,
    /// Of those: new documents, ones already there, and ones that failed.
    pub imported: u64,
    pub skipped: u64,
    pub failed: u64,
    /// Files not imported for their kind.
    pub ignored: u64,
    /// The change set holding everything this import made, once it's made something.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_set: Option<i64>,
    /// The file being imported now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    /// How far it has got, in files (for a refresh, pictures): `step` is the
    /// one under way and `item` how much of it has been read, in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<crate::progress::Progress>,
    /// Why files failed, the most recent last (at most [`MAX_ERRORS`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
}

/// Most failures [`ImportStatus::errors`] keeps.
pub const MAX_ERRORS: usize = 20;

/// Where an imported document came from: its `source` field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Origin {
    /// The source, as [`Source::name`] gives it.
    pub from: String,
    /// The file's path in the source.
    pub path: String,
    /// The file's SHA-256, in hex.
    pub hash: String,
    /// The file's size in bytes. Documents imported before this was kept have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// When it was imported, in milliseconds since the Unix epoch.
    pub imported: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_have_names_that_parse_back() {
        for s in [
            Source::Share { host: "10.0.2.2".into(), share: "Music".into(), user: "josh".into(), port: None },
            Source::Share {
                host: "mac.local".into(),
                share: "Shared".into(),
                user: "a b".into(),
                port: Some(1445),
            },
            Source::Dir { path: "/data/inbox".into() },
            Source::Drive { serial: "1A2B-3C4D".into() },
        ] {
            assert_eq!(Source::parse(&s.name()), Ok(s));
        }
        assert_eq!(
            Source::parse("smb://me@[::1]:1445/x/"),
            Ok(Source::Share { host: "::1".into(), share: "x".into(), user: "me".into(), port: Some(1445) })
        );
        for bad in [
            "smb://host/share",
            "smb://me@host",
            "smb://me@host/a/b",
            "smb://me@host:big/x",
            "ftp://x",
            "usb:",
            "usb:1a2b-3c4d",
            "usb:1A2B3C4D",
            "usb:../x",
        ] {
            assert!(Source::parse(bad).is_err(), "{bad}");
        }
        let json = serde_json::to_value(Source::Dir { path: "/x".into() }).unwrap();
        assert_eq!(json, serde_json::json!({"dir": {"path": "/x"}}));
        let json = serde_json::to_value(Source::Drive { serial: "0000-00FF".into() }).unwrap();
        assert_eq!(json, serde_json::json!({"drive": {"serial": "0000-00FF"}}));
    }
}
