//! The `spell` service: checks text for misspellings, and suggests what a word
//! was meant to be (see [`protocol::spell`] for the methods).
//!
//! [`dictionary`] has the languages and does the checking, [`words`] decides
//! what in a text is a word, and [`personal`] has the person's own, which are
//! documents in the database. [`serve`] answers the bus. A dictionary is read
//! when it's first asked for, and let go when it hasn't been for a while.
//!
//! What's checked is the person's writing: nothing here logs it.

pub mod dictionary;
pub mod personal;
pub mod words;

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bus_client::service::{bad_request, error, parse, to_value};
use bus_client::{Client, Incoming};
use protocol::bus::BusError;
use protocol::db::{self, Doc, DocsResult};
use protocol::spell::{
    CheckParams, CheckResult, LanguagesResult, LicenceParams, LicenceResult, MAX_TEXT, MAX_WORD,
    SuggestParams, SuggestResult, WORD_TYPE, WordParams, WordsResult, code, method,
};
use serde_json::{Value, json};
use tokio::sync::{Mutex, Semaphore};

use dictionary::{Dictionary, Language};
use personal::Personal;

/// How many checks and suggestions are worked on at once. The rest wait, so an
/// app asking for a lot of them leaves cores for drawing.
const AT_ONCE: usize = 2;

pub struct Config {
    /// The folder of dictionaries besides the one built in.
    pub folder: PathBuf,
    /// How long a dictionary nobody asks for is kept in memory.
    pub keep: Duration,
}

impl Config {
    pub fn new(folder: PathBuf) -> Config {
        Config { folder, keep: Duration::from_secs(5 * 60) }
    }
}

/// A dictionary in memory, and when it was last asked for.
struct Loaded {
    dictionary: Arc<Dictionary>,
    used: Instant,
}

struct Spell {
    bus: Client,
    config: Config,
    /// By tag. Locked while one is read, so two requests don't read it twice.
    loaded: Mutex<HashMap<String, Loaded>>,
    personal: RefCell<Arc<Personal>>,
    work: Semaphore,
}

/// Serve `spell` on `bus` (which has claimed it) until the bus closes.
pub async fn serve(bus: Client, config: Config) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    let spell = Rc::new(Spell {
        bus,
        config,
        loaded: Mutex::default(),
        personal: RefCell::default(),
        work: Semaphore::new(AT_ONCE),
    });
    let follower = tokio::task::spawn_local(follow_words(spell.clone()));
    loop {
        tokio::select! {
            incoming = requests.next() => match incoming {
                None => break,
                Some(Incoming::Request { id, method, params, .. }) => {
                    let spell = spell.clone();
                    tokio::task::spawn_local(async move {
                        let result = spell.answer(&method, params).await;
                        let _ = spell.bus.respond(id, result).await;
                    });
                }
                Some(Incoming::Cancel { .. }) => {}
            },
            () = tokio::time::sleep(spell.config.keep) => spell.let_go().await,
        }
    }
    follower.abort();
    Ok(())
}

/// Keep up with the person's words, however they change: here, by an undo, or
/// from another device.
async fn follow_words(spell: Rc<Spell>) {
    bus_client::live::follow(&spell.bus, json!({"type": WORD_TYPE}), |docs| {
        *spell.personal.borrow_mut() = Arc::new(docs.values().filter_map(word_of).collect());
        ControlFlow::Continue(())
    })
    .await;
}

fn word_of(doc: &Doc) -> Option<&str> {
    doc.data.get("word")?.as_str()
}

impl Spell {
    async fn answer(&self, method: &str, params: Value) -> Result<Value, BusError> {
        match method {
            method::LANGUAGES => {
                let languages = dictionary::languages(&self.config.folder);
                Ok(to_value(LanguagesResult { languages: languages.into_iter().map(|l| l.tag).collect() }))
            }
            method::CHECK => {
                let p: CheckParams = parse(params)?;
                if p.texts.iter().map(String::len).sum::<usize>() > MAX_TEXT {
                    return Err(bad_request(format!("at most {MAX_TEXT} bytes of text at a time")));
                }
                let personal = self.personal.borrow().clone();
                let misspellings = self
                    .with(&p.language, move |d| p.texts.iter().map(|t| d.check(t, &personal)).collect())
                    .await?;
                Ok(to_value(CheckResult { misspellings }))
            }
            method::SUGGEST => {
                let p: SuggestParams = parse(params)?;
                let suggestions = self.with(&p.language, move |d| d.suggest(&p.word)).await?;
                Ok(to_value(SuggestResult { suggestions }))
            }
            method::LEARN => {
                let word = one_word(parse(params)?)?;
                if self.documents(&word).await?.is_empty() {
                    let new = json!({"type": WORD_TYPE, "data": {"word": word}});
                    self.db(db::method::CREATE, new).await?;
                }
                Arc::make_mut(&mut self.personal.borrow_mut()).learn(word);
                Ok(Value::Null)
            }
            method::FORGET => {
                let word = one_word(parse(params)?)?;
                for doc in self.documents(&word).await? {
                    self.db(db::method::DELETE, json!({"id": doc.id})).await?;
                }
                Arc::make_mut(&mut self.personal.borrow_mut()).forget(&word);
                Ok(Value::Null)
            }
            method::WORDS => Ok(to_value(WordsResult { words: self.personal.borrow().list() })),
            method::LICENCE => {
                let p: LicenceParams = parse(params)?;
                Ok(to_value(LicenceResult { text: self.language(&p.language)?.licence() }))
            }
            other => Err(bad_request(format!("spell has no method {other}"))),
        }
    }

    fn language(&self, asked: &str) -> Result<Language, BusError> {
        dictionary::choose(&dictionary::languages(&self.config.folder), asked)
            .cloned()
            .ok_or_else(|| error(code::NO_LANGUAGE, "there's no dictionary for that language"))
    }

    /// Do `work` with the dictionary for `language`, off this thread, so that
    /// quick requests don't wait for slow ones.
    async fn with<T: Send + 'static>(
        &self,
        language: &str,
        work: impl FnOnce(&Dictionary) -> T + Send + 'static,
    ) -> Result<T, BusError> {
        let language = self.language(language)?;
        let failed = |e: String| {
            log::error!("spelld: {}: {e}", language.tag);
            error(db::code::INTERNAL, "the dictionary can't be used")
        };
        let _turn = self.work.acquire().await;
        let dictionary = self.dictionary(&language).await.map_err(failed)?;
        tokio::task::spawn_blocking(move || work(&dictionary))
            .await
            .map_err(|_| failed("stopped working".into()))
    }

    async fn dictionary(&self, language: &Language) -> Result<Arc<Dictionary>, String> {
        let mut loaded = self.loaded.lock().await;
        if let Some(l) = loaded.get_mut(&language.tag) {
            l.used = Instant::now();
            return Ok(l.dictionary.clone());
        }
        let started = Instant::now();
        let reading = language.clone();
        let read = tokio::task::spawn_blocking(move || reading.load()).await;
        let dictionary = Arc::new(read.map_err(|_| "reading it stopped".to_owned())??);
        log::info!("spelld: read {} in {} ms", language.tag, started.elapsed().as_millis());
        loaded.insert(language.tag.clone(), Loaded { dictionary: dictionary.clone(), used: Instant::now() });
        Ok(dictionary)
    }

    /// Let go of the dictionaries nobody has asked for lately.
    async fn let_go(&self) {
        let mut loaded = self.loaded.lock().await;
        let before = loaded.len();
        loaded.retain(|_, l| l.used.elapsed() < self.config.keep);
        if loaded.len() < before {
            bus_client::service::trim_memory();
        }
    }

    async fn documents(&self, word: &str) -> Result<Vec<Doc>, BusError> {
        let found = self.db(db::method::QUERY, json!({"type": WORD_TYPE, "where": {"word": word}})).await?;
        serde_json::from_value::<DocsResult>(found)
            .map(|r| r.docs)
            .map_err(|_| error(db::code::INTERNAL, "the database answered oddly"))
    }

    async fn db(&self, method: &str, params: Value) -> Result<Value, BusError> {
        self.bus.request(db::SERVICE, method, params).await.map_err(|e| {
            log::error!("spelld: db {method}: {e}");
            error(db::code::INTERNAL, "your words can't be read or saved just now")
        })
    }
}

/// The word in `p`, if it's one word: letters, with no spaces, and as the
/// dictionaries write an apostrophe.
fn one_word(p: WordParams) -> Result<String, BusError> {
    let word = p.word.trim().replace('\u{2019}', "'");
    let long = word.chars().count() > MAX_WORD;
    if long || word.contains(char::is_whitespace) || !word.contains(char::is_alphabetic) {
        return Err(bad_request(format!("one word, of at most {MAX_WORD} characters")));
    }
    Ok(word)
}
