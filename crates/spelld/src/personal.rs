//! The person's own words.

use std::collections::BTreeSet;

/// Words the person has said are right, in any language.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Personal(BTreeSet<String>);

impl<S: Into<String>> FromIterator<S> for Personal {
    fn from_iter<I: IntoIterator<Item = S>>(words: I) -> Personal {
        Personal(words.into_iter().map(Into::into).collect())
    }
}

impl Personal {
    /// Whether `word` is one of them, or one's possessive. One learned in
    /// small letters is right with a capital, at the start of a sentence.
    pub fn has(&self, word: &str) -> bool {
        let same = |w: &str| self.0.contains(w) || self.0.contains(&w.to_lowercase());
        same(word) || word.strip_suffix("'s").is_some_and(same)
    }

    pub fn learn(&mut self, word: String) {
        self.0.insert(word);
    }

    pub fn forget(&mut self, word: &str) {
        self.0.remove(word);
    }

    pub fn list(&self) -> Vec<String> {
        self.0.iter().cloned().collect()
    }
}
