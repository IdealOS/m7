//! Spelling: `spelld` checks text for apps (issue #1569).
//!
//! spelld claims `spell`, and apps reach it with the `service:spell` grant. An
//! app sends pieces of text (paragraphs, say) and the language they're in, and
//! gets back where the misspellings are; then, for one word, what it may have
//! been meant to be. Which checker answers depends only on the language, so
//! more languages change nothing for apps.
//!
//! Positions count UTF-16 code units, as JavaScript's strings do.
//!
//! The person's own words are `SpellingWord` documents, and right in every
//! language. The text checked is neither kept nor logged, and never leaves the
//! device.

use serde::{Deserialize, Serialize};

/// The name spelld claims.
pub const SERVICE: &str = "spell";

/// The type of the documents holding the person's own words.
pub const WORD_TYPE: &str = "SpellingWord";

/// The most text one `check` takes, in bytes over all its texts.
pub const MAX_TEXT: usize = 1024 * 1024;

/// The longest word `learn` takes, in characters.
pub const MAX_WORD: usize = 100;

/// The most suggestions `suggest` gives.
pub const MAX_SUGGESTIONS: usize = 8;

/// spelld's methods.
///
/// | method      | params            | result |
/// |-------------|-------------------|--------|
/// | `languages` | none              | [`LanguagesResult`] |
/// | `check`     | [`CheckParams`]   | [`CheckResult`] |
/// | `suggest`   | [`SuggestParams`] | [`SuggestResult`] |
/// | `learn`     | [`WordParams`]    | null: the word is right from now on |
/// | `forget`    | [`WordParams`]    | null, whether or not it had been learned |
/// | `words`     | none              | [`WordsResult`]: those learned |
/// | `licence`   | [`LicenceParams`] | [`LicenceResult`]: its dictionary's |
pub mod method {
    pub const LANGUAGES: &str = "languages";
    pub const CHECK: &str = "check";
    pub const SUGGEST: &str = "suggest";
    pub const LEARN: &str = "learn";
    pub const FORGET: &str = "forget";
    pub const WORDS: &str = "words";
    pub const LICENCE: &str = "licence";
}

/// Error codes besides the bus's own.
pub mod code {
    /// There's no dictionary for the language.
    pub const NO_LANGUAGE: &str = "no_language";
}

/// `languages`' result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SpellLanguagesResult"))]
pub struct LanguagesResult {
    /// The languages that can be checked, as tags such as `en-US`, in order.
    pub languages: Vec<String>,
}

/// `check`'s params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SpellCheckParams"))]
pub struct CheckParams {
    /// A language tag. `en` takes whichever English there is; `en-GB` takes
    /// only that, as another's spellings would be wrong.
    pub language: String,
    /// The pieces of text, at most [`MAX_TEXT`] bytes together.
    pub texts: Vec<String>,
}

/// Where a misspelled word is in a text, in UTF-16 code units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Misspelling {
    pub start: usize,
    /// Just past its last character.
    pub end: usize,
}

/// `check`'s result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SpellCheckResult"))]
pub struct CheckResult {
    /// For each text, its misspelled words in order.
    pub misspellings: Vec<Vec<Misspelling>>,
}

/// `suggest`'s params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SpellSuggestParams"))]
pub struct SuggestParams {
    pub language: String,
    pub word: String,
}

/// `suggest`'s result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SpellSuggestResult"))]
pub struct SuggestResult {
    /// What it may have been meant to be, likeliest first: at most
    /// [`MAX_SUGGESTIONS`], and maybe none.
    pub suggestions: Vec<String>,
}

/// `learn`'s and `forget`'s params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SpellWordParams"))]
pub struct WordParams {
    /// One word, at most [`MAX_WORD`] characters. In small letters it's right
    /// with a capital too; learned with a capital, only with it.
    pub word: String,
}

/// `words`' result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SpellWordsResult"))]
pub struct WordsResult {
    /// The words learned, in alphabetical order.
    pub words: Vec<String>,
}

/// `licence`'s params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SpellLicenceParams"))]
pub struct LicenceParams {
    pub language: String,
}

/// `licence`'s result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SpellLicenceResult"))]
pub struct LicenceResult {
    /// The dictionary's licence and credits. Empty if none came with it.
    pub text: String,
}
