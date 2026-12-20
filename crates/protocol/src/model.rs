//! On-device models: `modeld` runs them in the background over documents, one
//! at a time, at idle priority (see `docs/pdf-indexer-plan.md`).
//!
//! modeld claims `model`. In the background it follows live queries and writes
//! what it finds as documents that link to what they describe. Its first job is
//! OCR: for each `Document` whose PDF has no text of its own (a scan), it reads
//! the words from pictures of its pages into `DocumentText`s with `ocr` set, and
//! records what it did in a `DocumentOcr`.
//!
//! It also answers people: [`method::CHAT`] runs the on-device language model
//! over a conversation and streams its answer (epic #1020). Apps need
//! `service:model` to ask.

/// The name modeld claims.
pub const SERVICE: &str = "model";

/// The most pages of one document modeld reads with OCR. A 20-page scan is the
/// plan's example; this leaves room for a long one without one book holding the
/// queue for a day.
pub const MAX_OCR_PAGES: usize = 100;

/// A page whose own text is shorter than this, in characters, is a picture as far
/// as OCR is concerned: a scanned page's PDF text is empty or a stamp.
pub const MIN_PAGE_CHARS: usize = 50;

/// Methods modeld answers.
pub mod method {
    /// Streamed. Params [`ChatParams`]. Answer the conversation's last message:
    /// a [`ChatPart`] for each piece of the answer as the model writes it, then
    /// [`ChatDone`]. Cancel the request to stop it. One conversation at a time:
    /// a second waits for the first. Errors: [`super::code`].
    pub const CHAT: &str = "chat";
    /// Params none. [`ChatStatus`]: whether there is a model, and whether it is
    /// loaded.
    pub const CHAT_STATUS: &str = "chat_status";
    /// Params [`ClassifyEmailParams`]. [`EmailClass`]: which of
    /// [`super::EMAIL_CATEGORIES`] an email is, as the language model sees it.
    /// The first one loads the model, which takes a while (~20 s on a Pi 4).
    /// Errors: [`super::code`].
    pub const CLASSIFY_EMAIL: &str = "classify_email";
    /// Params [`WriteSqlParams`]. [`WrittenSql`]: a SQLite query that answers
    /// the question over the tables dbd's `sql` reads (`emails`, `contacts`,
    /// `tracks`). The model is small: check what it wrote. Loads the model the
    /// first time, as [`CLASSIFY_EMAIL`] does. Errors: [`super::code`].
    pub const WRITE_SQL: &str = "write_sql";
    /// Params none; sent streamed. Parts [`crate::progress::Part`] as it
    /// downloads; answers [`InstalledModel`]. Fetches the language model IdealOS
    /// uses (its size is [`ChatStatus::download`]) into the models directory,
    /// checking its SHA-256. Cancelling stops it and leaves nothing behind.
    /// Errors: [`super::code`], `busy` while one is under way.
    pub const INSTALL_MODEL: &str = "install_model";
    /// Params [`SummarizeParams`]. [`Summary`]: two to four sentences on what a
    /// text says, from its start (about 4,000 characters). Loads the model the
    /// first time, as [`CLASSIFY_EMAIL`] does. Errors: [`super::code`].
    pub const SUMMARIZE: &str = "summarize";
}

/// Error codes of [`method::CHAT`].
pub mod code {
    /// No language model is installed in the models directory.
    pub const NO_MODEL: &str = "no_model";
    /// There isn't memory enough free to load the model now.
    pub const LOW_MEMORY: &str = "low_memory";
    /// The conversation is too long for the model's context.
    pub const TOO_LONG: &str = "too_long";
    /// The model, or the process running it, failed.
    pub const FAILED: &str = "failed";
    /// An install is already under way.
    pub const BUSY: &str = "busy";
}

/// What [`method::CLASSIFY_EMAIL`] sorts email into: the categories the model
/// was trained on (Gmail's tabs, without Primary's "sent").
pub const EMAIL_CATEGORIES: [&str; 5] = ["personal", "social", "promotions", "updates", "forums"];

/// [`method::CLASSIFY_EMAIL`]'s params: the parts of an email the model reads.
/// Only the start of the text is read.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClassifyEmailParams {
    /// Who sent it, as `Name <address>`.
    pub from: String,
    pub subject: String,
    /// The plain-text body.
    pub text: String,
}

/// [`method::CLASSIFY_EMAIL`]'s answer.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EmailClass {
    /// One of [`EMAIL_CATEGORIES`].
    pub category: String,
    /// How long it took, loading the model included.
    pub seconds: f64,
}

/// The most characters of a text for [`method::SUMMARIZE`]: only its start is
/// read, but an app may send more.
pub const MAX_SUMMARIZE_CHARS: usize = 65_536;

/// [`method::SUMMARIZE`]'s params.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SummarizeParams {
    /// The text: a document's pages, an email's body.
    pub text: String,
}

/// [`method::SUMMARIZE`]'s answer.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Summary {
    pub summary: String,
    /// How long it took, loading the model included.
    pub seconds: f64,
}

/// The most characters of a question for [`method::WRITE_SQL`].
pub const MAX_QUESTION_CHARS: usize = 2000;

/// [`method::WRITE_SQL`]'s params.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WriteSqlParams {
    /// A question in plain words: "jazz songs from before 1960".
    pub question: String,
}

/// [`method::WRITE_SQL`]'s answer.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WrittenSql {
    pub sql: String,
    /// How long it took, loading the model included.
    pub seconds: f64,
}

/// The most messages in one [`ChatParams`].
pub const MAX_CHAT_MESSAGES: usize = 200;
/// The most characters in one message.
pub const MAX_CHAT_CHARS: usize = 16_000;
/// The most tokens an answer may have, and the default.
pub const MAX_ANSWER_TOKENS: u32 = 1024;
pub const DEFAULT_ANSWER_TOKENS: u32 = 512;

/// Who wrote a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

/// One message of a conversation.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ChatMessage {
    pub role: Role,
    pub content: String,
}

/// [`method::CHAT`]'s params: the conversation so far, oldest first, ending with
/// the person's message.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatParams {
    pub messages: Vec<ChatMessage>,
    /// At most this many tokens of answer ([`DEFAULT_ANSWER_TOKENS`], at most
    /// [`MAX_ANSWER_TOKENS`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
}

/// A streamed part of [`method::CHAT`]'s answer.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatPart {
    /// The model isn't in memory: it's being loaded first (seconds).
    Loading,
    /// The model has read the conversation and is writing.
    Writing,
    /// More of the answer.
    Text(String),
}

/// Why an answer ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Finish {
    /// The model finished it.
    Stop,
    /// It reached `max_tokens`, or the context is full.
    Length,
}

/// How [`method::CHAT`] ended.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ChatDone {
    pub finish: Finish,
    /// Tokens written.
    pub tokens: u32,
    /// Tokens of the conversation the model had to read (fewer than all of it
    /// when it still held the start from the last answer).
    pub read: u32,
    /// Seconds from the request until the first token, loading included.
    pub first_token_seconds: f64,
    /// Seconds in all.
    pub seconds: f64,
}

/// [`method::CHAT_STATUS`]'s answer.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ChatStatus {
    /// The model's file name, if one is installed.
    pub model: Option<String>,
    /// Whether it's in memory now (it's let go after a few idle minutes).
    pub loaded: bool,
    /// What [`method::INSTALL_MODEL`] would fetch, if it can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download: Option<ModelDownload>,
    /// Whether [`method::INSTALL_MODEL`] is under way.
    #[serde(default)]
    pub installing: bool,
}

/// The model [`method::INSTALL_MODEL`] fetches.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ModelDownload {
    /// Its file name, once installed.
    pub file: String,
    /// Its size in bytes.
    pub size: u64,
    /// Whether it's the one installed now.
    pub installed: bool,
}

/// [`method::INSTALL_MODEL`]'s answer.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct InstalledModel {
    /// Its file name.
    pub model: String,
}
