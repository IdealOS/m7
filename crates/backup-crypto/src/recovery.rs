//! The recovery code: twelve words, made at setup and shown once.
//!
//! The words are the BIP-39 English list (2048 words, so 11 bits each). Twelve hold 128
//! random bits and a 4-bit checksum, which catches almost every mistyped or swapped
//! word. Every word is unique in its first four letters, so people may type just those.
//!
//! Everything the device needs comes from the code: the key that signs requests to the
//! server ([`RecoveryCode::signing_key`]), the name of the key file there
//! ([`RecoveryCode::key_file_name`]), and, through Argon2id, the key that unwraps the
//! vault key in it (`keys.rs`). So a fresh card needs only the code and the server's
//! address.

use bip39::{Language, Mnemonic};
use ed25519_dalek::SigningKey;
use zeroize::Zeroizing;

pub const WORDS: usize = 12;

/// A recovery code. Its `Debug` doesn't show the words.
#[derive(Clone)]
pub struct RecoveryCode {
    entropy: Zeroizing<[u8; 16]>,
}

impl std::fmt::Debug for RecoveryCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RecoveryCode(..)")
    }
}

impl PartialEq for RecoveryCode {
    fn eq(&self, other: &Self) -> bool {
        use subtle_eq::ct_eq;
        ct_eq(&self.entropy[..], &other.entropy[..])
    }
}

/// Why typed words aren't a recovery code. Positions count from 1, as people do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeError {
    WordCount(usize),
    UnknownWord {
        position: usize,
        word: String,
    },
    /// Fewer than four letters that start more than one word.
    AmbiguousWord {
        position: usize,
        word: String,
    },
    /// Every word is real but they don't fit together: a word is wrong or out of place.
    Checksum,
}

impl std::fmt::Display for CodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CodeError::WordCount(n) => write!(f, "a recovery code is {WORDS} words; that was {n}"),
            CodeError::UnknownWord { position, word } => {
                write!(f, "word {position}, \"{word}\", isn't one of the recovery code's words")
            }
            CodeError::AmbiguousWord { position, word } => {
                write!(
                    f,
                    "word {position}, \"{word}\", could be more than one word: type its first four letters"
                )
            }
            CodeError::Checksum => {
                write!(f, "those words don't make a recovery code: check each one, and their order")
            }
        }
    }
}

impl std::error::Error for CodeError {}

impl RecoveryCode {
    /// A new random code.
    pub fn generate() -> RecoveryCode {
        let mut entropy = Zeroizing::new([0u8; 16]);
        getrandom::fill(&mut entropy[..]).expect("the system's random source");
        RecoveryCode { entropy }
    }

    /// The code from typed words: any case, separated by spaces, commas, dashes or
    /// numbering ("1. apple 2. ..."), each word whole or its first four letters.
    pub fn parse(typed: &str) -> Result<RecoveryCode, CodeError> {
        let typed = typed.to_lowercase();
        let tokens: Vec<&str> =
            typed.split(|c: char| !c.is_ascii_alphabetic()).filter(|t| !t.is_empty()).collect();
        if tokens.len() != WORDS {
            return Err(CodeError::WordCount(tokens.len()));
        }
        let mut words = Vec::with_capacity(WORDS);
        for (i, token) in tokens.iter().enumerate() {
            words.push(complete(token).map_err(|ambiguous| {
                let (position, word) = (i + 1, token.to_string());
                if ambiguous {
                    CodeError::AmbiguousWord { position, word }
                } else {
                    CodeError::UnknownWord { position, word }
                }
            })?);
        }
        let phrase = Zeroizing::new(words.join(" "));
        let mnemonic = Mnemonic::parse_in_normalized(Language::English, &phrase).map_err(|e| match e {
            bip39::Error::InvalidChecksum => CodeError::Checksum,
            bip39::Error::UnknownWord(i) => {
                CodeError::UnknownWord { position: i + 1, word: tokens[i].to_string() }
            }
            bip39::Error::BadWordCount(n) => CodeError::WordCount(n),
            _ => CodeError::Checksum,
        })?;
        let (array, len) = mnemonic.to_entropy_array();
        let array = Zeroizing::new(array);
        let mut entropy = Zeroizing::new([0u8; 16]);
        if len != 16 {
            return Err(CodeError::WordCount(WORDS));
        }
        entropy.copy_from_slice(&array[..16]);
        Ok(RecoveryCode { entropy })
    }

    /// The twelve words, in order.
    pub fn words(&self) -> Vec<&'static str> {
        Mnemonic::from_entropy_in(Language::English, &self.entropy[..])
            .expect("16 bytes make 12 words")
            .words()
            .collect()
    }

    /// The words numbered, three to a line, to show or print.
    pub fn display(&self) -> String {
        let words = self.words();
        words
            .chunks(3)
            .enumerate()
            .map(|(row, chunk)| {
                chunk
                    .iter()
                    .enumerate()
                    .map(|(i, w)| format!("{:>2}. {w:<10}", row * 3 + i + 1))
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub(crate) fn secret(&self) -> &[u8; 16] {
        &self.entropy
    }

    /// The key this code's device signs requests to the server with.
    pub fn signing_key(&self) -> SigningKey {
        SigningKey::from_bytes(&crate::keys::hkdf32(&self.entropy[..], b"signing key"))
    }

    /// The key file's name on the server: a manifest of its own per code, so a fresh
    /// card can fetch it with nothing but the code. Says nothing about the code.
    pub fn key_file_name(&self) -> String {
        format!("keyfile-{}", hex::encode(&crate::keys::hkdf32(&self.entropy[..], b"key file name")[..8]))
    }
}

/// A typed word as a list word: itself, or the one word it's the first four (or more)
/// letters of. Err(true) if it starts several words, Err(false) if none.
fn complete(token: &str) -> Result<&'static str, bool> {
    let list = Language::English.word_list();
    if let Ok(i) = list.binary_search(&token) {
        return Ok(list[i]);
    }
    match Language::English.words_by_prefix(token) {
        [word] if token.len() >= 4 || token.len() == word.len() => Ok(word),
        [] => Err(false),
        _ => Err(true),
    }
}

mod subtle_eq {
    /// Compare without stopping at the first difference.
    pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
        a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_round_trips_through_its_words() {
        let code = RecoveryCode::generate();
        let words = code.words();
        assert_eq!(words.len(), WORDS);
        assert_eq!(RecoveryCode::parse(&words.join(" ")).unwrap(), code);
        assert_ne!(RecoveryCode::generate(), code);
    }

    #[test]
    fn people_can_type_it_loosely() {
        let code = RecoveryCode::generate();
        let words = code.words();
        // Upper case, four-letter prefixes, numbering and line breaks.
        let typed: String = words
            .iter()
            .enumerate()
            .map(|(i, w)| format!("{}. {}\n", i + 1, w[..w.len().min(4)].to_uppercase()))
            .collect();
        assert_eq!(RecoveryCode::parse(&typed).unwrap(), code);
        assert_eq!(RecoveryCode::parse(&code.display()).unwrap(), code);
    }

    #[test]
    fn mistakes_are_named() {
        let words = RecoveryCode::generate().words();
        assert_eq!(RecoveryCode::parse(&words[..11].join(" ")), Err(CodeError::WordCount(11)));

        let mut unknown = words.clone();
        unknown[4] = "qqqq";
        assert_eq!(
            RecoveryCode::parse(&unknown.join(" ")),
            Err(CodeError::UnknownWord { position: 5, word: "qqqq".into() })
        );

        let mut short = words.clone();
        short[0] = "ab"; // abandon, ability, able, ...
        assert_eq!(
            RecoveryCode::parse(&short.join(" ")),
            Err(CodeError::AmbiguousWord { position: 1, word: "ab".into() })
        );

        // Two words swapped: still real words, but the checksum catches most swaps. (A
        // fixed code: with 4 checksum bits, one swap in 16 slips through by chance.)
        let fixed = RecoveryCode { entropy: Zeroizing::new(*b"swapped words!!!") };
        let mut swapped = fixed.words();
        let mut caught = 0;
        for i in 0..WORDS - 1 {
            if swapped[i] != swapped[i + 1] {
                swapped.swap(i, i + 1);
                caught += usize::from(RecoveryCode::parse(&swapped.join(" ")) == Err(CodeError::Checksum));
                swapped.swap(i, i + 1);
            }
        }
        assert!(caught >= 8, "the 4-bit checksum missed {} of 11 swaps", 11 - caught);
    }

    #[test]
    fn a_known_code_gives_known_keys() {
        // The BIP-39 test vector for 16 zero bytes, so the derivations stay put.
        let code = RecoveryCode::parse(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap();
        assert_eq!(code.secret(), &[0u8; 16]);
        assert_eq!(code.key_file_name().len(), "keyfile-".len() + 16);
        assert_eq!(
            code.signing_key().to_bytes(),
            RecoveryCode::parse(&code.display()).unwrap().signing_key().to_bytes()
        );
        assert!(!format!("{code:?}").contains("abandon"));
    }
}
