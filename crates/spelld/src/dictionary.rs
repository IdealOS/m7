//! The dictionaries: American English, built in, and any others in a folder,
//! each a Hunspell pair such as `fr_FR.aff` and `fr_FR.dic`.

use std::path::{Path, PathBuf};

use protocol::spell::{MAX_SUGGESTIONS, Misspelling};

use crate::personal::Personal;
use crate::words::{Script, words};

const EN_US: (&str, &str, &str) = (
    include_str!("../dictionaries/en-US/en_US.aff"),
    include_str!("../dictionaries/en-US/en_US.dic"),
    include_str!("../dictionaries/en-US/LICENSE"),
);

/// The largest dictionary file that's read. The largest of the usual ones is under 10 MB.
const MAX_FILE: u64 = 32 * 1024 * 1024;

/// Longer than this isn't a word to look for others like.
const MAX_SUGGEST: usize = 50;

/// Where a language's dictionary is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Source {
    BuiltIn,
    /// The path without `.aff` or `.dic`.
    Files(PathBuf),
}

/// A language that can be checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Language {
    /// Such as `en-US`.
    pub tag: String,
    source: Source,
}

/// The languages there are, by tag: the one built in, and those in `folder`. A
/// folder's own `en_US` is used rather than the one built in.
pub fn languages(folder: &Path) -> Vec<Language> {
    let mut found = vec![Language { tag: "en-US".into(), source: Source::BuiltIn }];
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        let Some(name) = path.file_stem().and_then(|n| n.to_str()) else { continue };
        let tag = name.replace('_', "-");
        let plain = !tag.is_empty() && tag.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        if !plain || path.extension().is_none_or(|e| e != "dic") || !path.with_extension("aff").is_file() {
            continue;
        }
        found.retain(|l| l.tag != tag);
        found.push(Language { tag, source: Source::Files(path.with_extension("")) });
    }
    found.sort_by(|a, b| a.tag.cmp(&b.tag));
    found
}

/// The one of `languages` that `asked` means: that very one; or for a language
/// with no place (`en`) the first there is; or the one that goes for every place.
pub fn choose<'a>(languages: &'a [Language], asked: &str) -> Option<&'a Language> {
    let asked = asked.replace('_', "-");
    let same = |l: &&Language, tag: &str| l.tag.eq_ignore_ascii_case(tag);
    if let Some(exact) = languages.iter().find(|l| same(l, &asked)) {
        return Some(exact);
    }
    match asked.split_once('-') {
        None => {
            languages.iter().find(|l| l.tag.split('-').next().is_some_and(|p| p.eq_ignore_ascii_case(&asked)))
        }
        Some((primary, _)) => languages.iter().find(|l| same(l, primary)),
    }
}

impl Language {
    /// The licence that came with the dictionary, or nothing.
    pub fn licence(&self) -> String {
        match &self.source {
            Source::BuiltIn => EN_US.2.to_owned(),
            Source::Files(path) => read(&path.with_extension("license")).unwrap_or_default(),
        }
    }

    /// Read the dictionary: some milliseconds of work, and some megabytes.
    pub fn load(&self) -> Result<Dictionary, String> {
        match &self.source {
            Source::BuiltIn => Dictionary::new(EN_US.0, EN_US.1),
            Source::Files(path) => {
                Dictionary::new(&read(&path.with_extension("aff"))?, &read(&path.with_extension("dic"))?)
            }
        }
    }
}

fn read(path: &Path) -> Result<String, String> {
    let said = |e: std::io::Error| format!("can't read {}: {e}", path.display());
    if std::fs::metadata(path).map_err(said)?.len() > MAX_FILE {
        return Err(format!("{} is too large", path.display()));
    }
    std::fs::read_to_string(path).map_err(said)
}

/// A dictionary, ready to check with.
pub struct Dictionary {
    inner: spellbook::Dictionary,
    script: Script,
}

impl Dictionary {
    pub fn new(aff: &str, dic: &str) -> Result<Dictionary, String> {
        let inner = spellbook::Dictionary::new(aff, dic).map_err(|e| format!("a bad dictionary: {e}"))?;
        Ok(Dictionary { inner, script: script_of(dic) })
    }

    fn knows(&self, word: &str, personal: &Personal) -> bool {
        personal.has(word) || self.inner.check(word)
    }

    /// The misspelled words of `text`, in order, in UTF-16 code units.
    pub fn check(&self, text: &str, personal: &Personal) -> Vec<Misspelling> {
        // Bytes and code units read so far: the words come in order, so the text is counted once.
        let (mut bytes, mut units) = (0, 0);
        let mut at = |byte: usize| {
            units += text[bytes..byte].encode_utf16().count();
            bytes = byte;
            units
        };
        words(text, self.script)
            .into_iter()
            .filter(|w| !self.knows(&w.text, personal))
            .map(|w| Misspelling { start: at(w.bytes.start), end: at(w.bytes.end) })
            .collect()
    }

    /// What `word` may have been meant to be, likeliest first.
    pub fn suggest(&self, word: &str) -> Vec<String> {
        let word = word.trim().replace('\u{2019}', "'");
        let mut found = Vec::new();
        if (1..=MAX_SUGGEST).contains(&word.chars().count()) {
            self.inner.suggest(&word, &mut found);
            found.truncate(MAX_SUGGESTIONS);
        }
        found
    }
}

/// The alphabet most of a word list is in.
fn script_of(dic: &str) -> Script {
    let mut counts = [(Script::Latin, 0), (Script::Greek, 0), (Script::Cyrillic, 0), (Script::Other, 0)];
    for c in dic.lines().filter_map(|l| l.chars().next()).filter(|c| c.is_alphabetic()) {
        let script = Script::of(c);
        counts.iter_mut().filter(|(s, _)| *s == script).for_each(|(_, n)| *n += 1);
    }
    // Of equals, the first: `max_by_key` would take the last.
    counts.into_iter().rev().max_by_key(|(_, n)| *n).map_or(Script::Latin, |(s, _)| s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn english() -> Dictionary {
        languages(Path::new("/nowhere"))[0].load().unwrap()
    }

    fn wrong(dictionary: &Dictionary, text: &str, personal: &Personal) -> Vec<String> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let word = |m: Misspelling| String::from_utf16(&units[m.start..m.end]).unwrap();
        dictionary.check(text, personal).into_iter().map(word).collect()
    }

    #[test]
    fn english_is_checked() {
        let (d, none) = (english(), Personal::default());
        assert_eq!(
            wrong(&d, "I beleive the goverment made an anouncement.", &none),
            ["beleive", "goverment", "anouncement"]
        );
        let good = "Don\u{2019}t worry: she\u{2019}s bringing the dogs\u{2019} well-known toys, and they\u{2019}ll play.";
        assert_eq!(wrong(&d, good, &none), [""; 0]);
        // Positions are JavaScript's: an emoji is two units, and a curly quote one.
        assert_eq!(
            wrong(&d, "\u{1F600} \u{201C}Wensday\u{201D} \u{1F600} tommorow", &none),
            ["Wensday", "tommorow"]
        );
        assert_eq!(d.check("\u{1F600} Wensday", &none), [Misspelling { start: 3, end: 10 }]);
    }

    #[test]
    fn learned_words_are_right() {
        let personal = Personal::from_iter(["Marinacci", "rumbledethump"]);
        let text = "Marinacci's Rumbledethump, Marinacci\u{2019}s rumbledethump, marinacci";
        assert_eq!(wrong(&english(), text, &personal), ["marinacci"]);
    }

    #[test]
    fn suggestions_are_likely_ones() {
        let d = english();
        for (word, meant) in [("beleive", "believe"), ("Wensday", "Wednesday"), ("dosn\u{2019}t", "doesn't")]
        {
            let found = d.suggest(word);
            assert!(found.iter().take(3).any(|s| s == meant), "{word}: {found:?}");
            assert!(found.len() <= MAX_SUGGESTIONS);
        }
        assert!(d.suggest("").is_empty());
        assert!(d.suggest(&"x".repeat(500)).is_empty());
    }

    #[test]
    fn a_folder_adds_languages() {
        let dir = std::env::temp_dir().join(format!("spelld-languages-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let put = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
        put("ru_RU.aff", "SET UTF-8\n");
        put("ru_RU.dic", "2\n\u{43F}\u{440}\u{438}\u{432}\u{435}\u{442}\n\u{43C}\u{438}\u{440}\n");
        put("fr.aff", "SET UTF-8\n");
        put("fr.dic", "1\nbonjour\n");
        put("fr.license", "MPL-2.0");
        put("alone.dic", "1\nword\n");
        let all = languages(&dir);
        assert_eq!(all.iter().map(|l| l.tag.as_str()).collect::<Vec<_>>(), ["en-US", "fr", "ru-RU"]);

        let tag = |asked: &str| choose(&all, asked).map(|l| l.tag.as_str());
        assert_eq!(
            [tag("en"), tag("en_us"), tag("fr-CA"), tag("ru")],
            [Some("en-US"), Some("en-US"), Some("fr"), Some("ru-RU")]
        );
        assert_eq!([tag("en-GB"), tag("de"), tag("")], [None; 3], "colour isn't a mistake in Britain");

        assert_eq!(choose(&all, "fr").unwrap().licence(), "MPL-2.0");
        assert!(choose(&all, "en").unwrap().licence().contains("Kevin Atkinson"));
        let russian = choose(&all, "ru").unwrap().load().unwrap();
        let text = "\u{41F}\u{440}\u{438}\u{432}\u{435}\u{442} \u{43C}\u{44B}\u{440} hello";
        assert_eq!(wrong(&russian, text, &Personal::default()), ["\u{43C}\u{44B}\u{440}"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
