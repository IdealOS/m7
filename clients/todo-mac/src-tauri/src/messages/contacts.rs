//! What the user's contacts call the people they write with, and their pictures (#1335).
//!
//! Messages has only their numbers and addresses. Contacts has the names, behind a
//! permission of its own that the user can refuse: then people go by their numbers. What's
//! read is kept in memory only, and forgotten when messages are turned off.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::prelude::{BASE64_STANDARD, Engine};
use computer_link::messages::{MAX_PHOTO, Person};
use serde::Serialize;

use super::photo;

/// How long to go by the last answer on whether it's allowed, as macOS takes 15 ms to say.
const ASK_EVERY: Duration = Duration::from_secs(10);
/// The fewest digits of a number that others can be reached at from elsewhere. Shorter ones
/// are short codes, and those are the same only if they're written the same.
const SHORTEST: usize = 7;

/// Whether the names can be read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    /// The user hasn't been asked.
    #[default]
    Unasked,
    Allowed,
    Refused,
}

/// Someone in the user's contacts.
#[derive(Clone, Default)]
pub struct Contact {
    pub name: String,
    /// As the user wrote them.
    pub phones: Vec<String>,
    pub emails: Vec<String>,
    /// Their picture, in whatever format it's in.
    pub picture: Option<Vec<u8>>,
}

/// Where the names come from.
pub trait Contacts: Send + Sync {
    fn access(&self) -> Access;
    /// Have macOS ask the user. `done` is called once they've answered.
    fn ask(&self, done: Box<dyn Fn() + Send + Sync>);
    /// Goes up when the contacts may have changed, or the user has answered.
    fn version(&self) -> u64;
    /// The country whose numbers are written without its code, such as `us`.
    fn country(&self) -> String;
    /// The error is for the log, and says nothing of who's in there.
    fn all(&self) -> Result<Vec<Contact>, String>;
}

/// For a trial, which mustn't see the user's own.
pub struct Nobody;

impl Contacts for Nobody {
    fn access(&self) -> Access {
        Access::Refused
    }

    fn ask(&self, done: Box<dyn Fn() + Send + Sync>) {
        done();
    }

    fn version(&self) -> u64 {
        0
    }

    fn country(&self) -> String {
        String::new()
    }

    fn all(&self) -> Result<Vec<Contact>, String> {
        Ok(Vec::new())
    }
}

/// What's known of someone.
#[derive(PartialEq, Eq)]
struct Known {
    name: String,
    picture: Option<Picture>,
}

struct Picture {
    whole: Vec<u8>,
    /// As it's passed on. It's made only for those it's asked of.
    small: OnceLock<Option<String>>,
}

impl PartialEq for Picture {
    fn eq(&self, other: &Picture) -> bool {
        self.whole == other.whole
    }
}

impl Eq for Picture {}

/// The names of all contacts, and their pictures, to look up by number or address.
#[derive(Default, PartialEq, Eq)]
pub struct Names {
    /// The calling code of the user's country.
    home: Option<&'static str>,
    /// By [`key`].
    known: HashMap<String, Arc<Known>>,
}

impl Names {
    /// Of several contacts with the same number, the first by name has it.
    pub fn new(mut contacts: Vec<Contact>, country: &str) -> Names {
        let home = calling_code(country);
        contacts.sort_by_cached_key(|c| (c.name.to_lowercase(), c.name.clone()));
        let mut known = HashMap::new();
        for Contact { name, phones, emails, picture } in contacts {
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            let picture = picture.map(|whole| Picture { whole, small: OnceLock::new() });
            let who = Arc::new(Known { name: name.to_owned(), picture });
            for key in phones.iter().chain(&emails).filter_map(|a| key(a, home)) {
                known.entry(key).or_insert_with(|| who.clone());
            }
        }
        Names { home, known }
    }

    pub fn get(&self, address: &str) -> Option<&str> {
        Some(&self.known.get(&key(address, self.home)?)?.name)
    }

    /// A small JPEG of whoever has `address`, in Base64.
    pub fn photo(&self, address: &str) -> Option<&str> {
        let picture = self.known.get(&key(address, self.home)?)?.picture.as_ref()?;
        let small = || photo::small(&picture.whole).filter(|jpeg| jpeg.len() <= MAX_PHOTO);
        picture.small.get_or_init(|| small().map(|jpeg| BASE64_STANDARD.encode(jpeg))).as_deref()
    }

    pub fn fill(&self, people: &mut [Person]) {
        for person in people {
            person.name = self.get(&person.address).map(str::to_owned);
        }
    }
}

/// The contacts, and what was last read of them.
pub struct Book {
    contacts: Box<dyn Contacts>,
    read: Mutex<Option<Read>>,
}

struct Read {
    version: u64,
    /// The names are from before, as they couldn't be read.
    failed: bool,
    asked: Instant,
    access: Access,
    names: Arc<Names>,
}

impl Book {
    pub fn new(contacts: Box<dyn Contacts>) -> Book {
        Book { contacts, read: Mutex::default() }
    }

    pub fn ask(&self, done: Box<dyn Fn() + Send + Sync>) {
        self.contacts.ask(done);
    }

    /// The names as they are now: the same `Arc` for as long as they stay the same.
    pub fn names(&self) -> (Access, Arc<Names>) {
        let mut read = self.read.lock().unwrap_or_else(|e| e.into_inner());
        // Asked before reading, so that what changes meanwhile is read the next time.
        let version = self.contacts.version();
        if let Some(r) = &*read
            && r.version == version
            && r.asked.elapsed() < ASK_EVERY
        {
            return (r.access, r.names.clone());
        }
        let access = self.contacts.access();
        let had = read.take();
        let mut failed = false;
        let names = match had {
            Some(r) if r.version == version && r.access == access && !r.failed => r.names,
            had => {
                let had = had.map(|r| r.names).unwrap_or_default();
                let new = match access {
                    Access::Allowed => {
                        self.contacts.all().map(|all| Names::new(all, &self.contacts.country()))
                    }
                    _ => Ok(Names::default()),
                };
                match new {
                    Ok(new) if new != *had => Arc::new(new),
                    Ok(_) => had,
                    Err(e) => {
                        log::warn!("contacts: {e}");
                        failed = true;
                        had
                    }
                }
            }
        };
        *read = Some(Read { version, failed, asked: Instant::now(), access, names: names.clone() });
        (access, names)
    }

    pub fn forget(&self) {
        self.read.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

/// What `address` has in common with the other ways to write it: an email address in lower
/// case, or a phone number as it's dialled from abroad. `home` is the calling code of those
/// written without one.
fn key(address: &str, home: Option<&str>) -> Option<String> {
    let address = address.trim();
    if address.contains('@') {
        return Some(address.to_lowercase());
    }
    let digits = |s: &str| s.chars().filter(char::is_ascii_digit).collect::<String>();
    // An extension, or what to dial after a pause. If there's no number before it, it's a word.
    let end = address.find(|c: char| c.is_alphabetic() || ",;#*".contains(c));
    let number = &address[..end.unwrap_or(address.len())];
    let dialled = digits(number);
    if dialled.is_empty() || (end.is_some() && dialled.len() < SHORTEST) {
        return None;
    }
    if number.chars().find(|c| *c == '+' || c.is_ascii_digit()) == Some('+') {
        // As in +44 (0)20: the 0 is for those who dial without the code.
        return Some(format!("+{}", digits(&number.replacen("(0)", "", 1))));
    }
    if dialled.len() < SHORTEST {
        return Some(dialled);
    }
    let abroad = if home == Some("1") { "011" } else { "00" };
    if let Some(rest) = dialled.strip_prefix(abroad) {
        return Some(format!("+{rest}"));
    }
    let Some(home) = home else { return Some(dialled) };
    // Written with the code, but without the plus.
    let whole = if matches!(home, "1" | "7") { 11 } else { 12 };
    if dialled.len() >= whole && dialled.starts_with(home) {
        return Some(format!("+{dialled}"));
    }
    // What's dialled first within the country isn't part of the number, except in a few.
    let rest = match home {
        "1" | "39" | "225" | "229" | "242" | "378" => None,
        "7" => dialled.strip_prefix('8').filter(|r| r.len() == 10),
        "36" => dialled.strip_prefix("06"),
        _ => dialled.strip_prefix('0'),
    };
    Some(format!("+{home}{}", rest.unwrap_or(&dialled)))
}

/// The calling code of a country, given by its two letters.
fn calling_code(country: &str) -> Option<&'static str> {
    let country = country.to_ascii_lowercase();
    let row = CODES.lines().find(|row| row.split(' ').skip(1).any(|c| c == country))?;
    row.split(' ').next()
}

/// Each calling code (ITU E.164), and the countries that have it (ISO 3166).
const CODES: &str = "\
1 us ca ag ai as bb bm bs dm do gd gu jm kn ky lc mp ms pr sx tc tt vc vg vi
7 ru kz
20 eg
27 za
30 gr
31 nl
32 be
33 fr
34 es
36 hu
39 it va
40 ro
41 ch
43 at
44 gb gg im je
45 dk
46 se
47 no sj
48 pl
49 de
51 pe
52 mx
53 cu
54 ar
55 br
56 cl
57 co
58 ve
60 my
61 au cc cx
62 id
63 ph
64 nz
65 sg
66 th
81 jp
82 kr
84 vn
86 cn
90 tr
91 in
92 pk
93 af
94 lk
95 mm
98 ir
211 ss
212 ma eh
213 dz
216 tn
218 ly
220 gm
221 sn
222 mr
223 ml
224 gn
225 ci
226 bf
227 ne
228 tg
229 bj
230 mu
231 lr
232 sl
233 gh
234 ng
235 td
236 cf
237 cm
238 cv
239 st
240 gq
241 ga
242 cg
243 cd
244 ao
245 gw
246 io
248 sc
249 sd
250 rw
251 et
252 so
253 dj
254 ke
255 tz
256 ug
257 bi
258 mz
260 zm
261 mg
262 re yt
263 zw
264 na
265 mw
266 ls
267 bw
268 sz
269 km
290 sh
291 er
297 aw
298 fo
299 gl
350 gi
351 pt
352 lu
353 ie
354 is
355 al
356 mt
357 cy
358 fi ax
359 bg
370 lt
371 lv
372 ee
373 md
374 am
375 by
376 ad
377 mc
378 sm
380 ua
381 rs
382 me
383 xk
385 hr
386 si
387 ba
389 mk
420 cz
421 sk
423 li
500 fk
501 bz
502 gt
503 sv
504 hn
505 ni
506 cr
507 pa
508 pm
509 ht
590 gp bl mf
591 bo
592 gy
593 ec
594 gf
595 py
596 mq
597 sr
598 uy
599 cw bq
670 tl
672 nf
673 bn
674 nr
675 pg
676 to
677 sb
678 vu
679 fj
680 pw
681 wf
682 ck
683 nu
685 ws
686 ki
687 nc
688 tv
689 pf
690 tk
691 fm
692 mh
850 kp
852 hk
853 mo
855 kh
856 la
880 bd
886 tw
960 mv
961 lb
962 jo
963 sy
964 iq
965 kw
966 sa
967 ye
968 om
970 ps
971 ae
972 il
973 bh
974 qa
975 bt
976 mn
977 np
992 tj
993 tm
994 az
995 ge
996 kg
998 uz";

#[cfg(test)]
mod tests {
    use super::*;

    fn names(country: &str, all: &[(&str, &[&str])]) -> Names {
        let contact = |(name, addresses): &(&str, &[&str])| {
            let (emails, phones) = addresses.iter().map(|a| (*a).to_owned()).partition(|a| a.contains('@'));
            Contact { name: (*name).into(), phones, emails, picture: None }
        };
        Names::new(all.iter().map(contact).collect(), country)
    }

    #[test]
    fn a_number_is_the_same_however_its_written() {
        let ways = [
            ("us", "+15550100001", "(555) 010-0001"),
            ("us", "+15550100001", "1 (555) 010-0001"),
            ("US", "+15550100001", "\u{202a}+1\u{a0}555.010.0001\u{202c}"),
            ("us", "+15550100001", "555-010-0001 ext. 12"),
            ("us", "+15550100001", "+1 555 010 0001,,34#"),
            ("us", "+447700900001", "011 44 7700 900001"),
            ("gb", "+447700900001", "07700 900001"),
            ("gb", "+447700900001", "+44 (0)7700 900001"),
            ("gb", "+447700900001", "447700900001"),
            ("gb", "+15550100001", "00 1 555 010 0001"),
            ("it", "+390655500001", "06 5550 0001"),
            ("ru", "+79005550001", "8 (900) 555-00-01"),
            ("hu", "+36205550001", "06 20 555 0001"),
            ("", "+15550100001", "+1 555 010 0001"),
        ];
        for (country, from, written) in ways {
            assert_eq!(names(country, &[("Ada", &[written])]).get(from), Some("Ada"), "{country}: {written}");
        }
    }

    #[test]
    fn another_countrys_number_is_someone_else() {
        let ada = names("us", &[("Ada", &["(555) 010-0001"])]);
        assert_eq!(ada.get("+445550100001"), None);
        assert_eq!(ada.get("+15550100002"), None);
        assert_eq!(names("", &[("Ada", &["(555) 010-0001"])]).get("+15550100001"), None);
        // Without its area code, it could be anyone's.
        assert_eq!(names("us", &[("Ada", &["010-0001"])]).get("+15550100001"), None);
    }

    #[test]
    fn short_codes_and_words_only_match_themselves() {
        let bank = names("us", &[("Bank", &["22395"]), ("Shop", &["1-800-FLOWERS"]), ("Star", &["*67"])]);
        assert_eq!(bank.get("22395"), Some("Bank"));
        for other in ["2239", "+122395", "+15550122395", "022395", "1800", "SHOP", "67", ""] {
            assert_eq!(bank.get(other), None, "{other}");
        }
    }

    #[test]
    fn email_addresses_match_in_any_case() {
        let ben = names("us", &[("Ben", &["Ben@Example.com "])]);
        assert_eq!(ben.get("ben@example.COM"), Some("Ben"));
        assert_eq!(ben.get("en@example.com"), None);
    }

    #[test]
    fn a_shared_number_always_goes_to_the_same_one() {
        let home: &[&str] = &["555 010 0001"];
        let (ada, ben, blank) = (("ada", home), ("Ben", home), (" ", home));
        for all in [[ada, ben, blank], [blank, ben, ada]] {
            assert_eq!(names("us", &all).get("+15550100001"), Some("ada"));
        }
    }

    #[test]
    fn every_country_has_one_code() {
        let mut all: Vec<&str> = CODES.lines().flat_map(|row| row.split(' ').skip(1)).collect();
        let count = all.len();
        assert!(all.iter().all(|c| c.len() == 2));
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), count);
        assert_eq!((calling_code("GB"), calling_code("1"), calling_code("")), (Some("44"), None, None));
    }
}
