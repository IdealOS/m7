//! Album covers found online, for music whose files carry none.
//!
//! Many music files have no picture in them: a player such as Apple Music shows
//! covers it downloaded and keeps in its own library, not in the files. So after
//! an import (and in a `refresh`), importd groups the `Track`s by album, and an
//! album none of whose tracks has `artwork` gets one looked up by its title and
//! artist in the iTunes Search API. The picture is stored as one blob that all
//! the album's tracks point at. An album where some track has a picture lends it
//! to the rest, with no lookup.
//!
//! Only a result whose album title matches (ignoring case, punctuation and a
//! bracketed "(Remastered)") and whose artist matches, or is "Various Artists",
//! is taken: no cover is better than someone else's. An album with no match is
//! marked on its tracks (`coverChecked`, when) and not asked about again for
//! [`RECHECK_MS`]. The album and artist names are all that is sent.
//!
//! A person can also ask for an album's cover in Music (`find_covers`). Then the
//! words they chose are searched for in iTunes and in MusicBrainz, whose covers
//! the Cover Art Archive keeps, and every album found is offered, however
//! unlike: the person picks.

use std::collections::BTreeMap;
use std::io::Read;
use std::time::Duration;

use serde_json::Value;

/// Where importd looks covers up unless told otherwise (`--covers`).
pub const ITUNES: &str = "https://itunes.apple.com/search";

/// Where else covers asked for by a person are looked for: MusicBrainz, which
/// knows albums, and the Cover Art Archive, which has their covers.
#[derive(Debug, Clone, PartialEq)]
pub struct Archive {
    /// MusicBrainz's release search.
    pub search: String,
    /// The Cover Art Archive: `{art}/release-group/ID/front-500` is a cover.
    pub art: String,
}

impl Default for Archive {
    fn default() -> Archive {
        Archive {
            search: "https://musicbrainz.org/ws/2/release".into(),
            art: "https://coverartarchive.org".into(),
        }
    }
}

/// An album found for someone looking for a cover: its title, its artist and
/// where its cover is (or would be: the archive doesn't have every album's).
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub title: String,
    pub artist: String,
    pub url: String,
}

/// The most albums offered from each place.
const CANDIDATES: usize = 8;

/// How long to wait before asking a busy archive again.
const ARCHIVE_RETRY: Duration = Duration::from_secs(2);

/// How long an album with no cover found waits before it's looked up again.
pub const RECHECK_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// The field marking when a track's album was looked up and nothing matched.
pub const CHECKED_FIELD: &str = "coverChecked";

/// How big a cover may be (the 600-pixel JPEGs are about 100 KB).
pub const MAX_COVER: u64 = 4 * 1024 * 1024;

/// How big an answer to a search may be.
const MAX_ANSWER: u64 = 1024 * 1024;

/// The side, in pixels, of the cover asked for.
const SIDE: u32 = 600;

/// One album's tracks, as far as covers go.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Album {
    /// Its title and artist, as the first track tagged with them says.
    pub title: String,
    pub artist: Option<String>,
    /// The tracks without a picture, which a cover would go on.
    pub bare: Vec<String>,
    /// A picture one of its tracks has, as a blob hash.
    pub artwork: Option<String>,
    /// Whether some bare track says a lookup found nothing recently.
    pub checked: bool,
}

/// What to do for an album.
#[derive(Debug, PartialEq)]
pub enum Plan<'a> {
    /// Nothing: every track has a picture, or it was looked up lately.
    Nothing,
    /// Give its bare tracks the picture another of its tracks has.
    Share(&'a str),
    /// Look its cover up.
    Look,
}

impl Album {
    pub fn plan(&self) -> Plan<'_> {
        match (&self.artwork, self.bare.is_empty(), self.checked) {
            (_, true, _) => Plan::Nothing,
            (Some(hash), false, _) => Plan::Share(hash),
            (None, false, true) => Plan::Nothing,
            (None, false, false) => Plan::Look,
        }
    }
}

/// The albums of `tracks` (`Track` documents' `id` and `data`), by folded title
/// and artist (the album artist, else the track's). Tracks with no album
/// title are left out: there's nothing to look up. A `coverChecked` after
/// `since` counts as looked up lately.
pub fn albums(tracks: &[(String, Value)], since: i64) -> Vec<Album> {
    let mut by: BTreeMap<(String, String), Album> = BTreeMap::new();
    for (id, d) in tracks {
        let text = |k: &str| d[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        let Some(title) = text("album") else { continue };
        let artist = text("albumArtist").or_else(|| text("artist"));
        let key = (fold(&title), artist.as_deref().map(fold).unwrap_or_default());
        let album = by.entry(key).or_insert_with(|| Album { title, artist, ..Album::default() });
        match d["artwork"]["$blob"].as_str() {
            Some(hash) => {
                album.artwork.get_or_insert_with(|| hash.to_owned());
            }
            None => {
                album.bare.push(id.clone());
                if d[CHECKED_FIELD].as_i64().is_some_and(|t| t > since) {
                    album.checked = true;
                }
            }
        }
    }
    by.into_values().collect()
}

/// A name with only its letters and digits, lowercased, without anything in
/// brackets ("Merry Christmas (Remastered)" is "merrychristmas") and with "&"
/// as "and".
pub fn fold(s: &str) -> String {
    let mut out = String::new();
    let mut depth = 0u32;
    for c in s.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            '&' if depth == 0 => out.push_str("and"),
            c if depth == 0 && c.is_alphanumeric() => out.extend(c.to_lowercase()),
            _ => {}
        }
    }
    // A title that is all brackets keeps what's in them.
    if out.is_empty() && depth == 0 && !s.is_empty() {
        return s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    }
    out
}

/// The search for `album`'s cover at `base`.
pub fn search_url(base: &str, album: &Album) -> String {
    let term = match &album.artist {
        Some(a) => format!("{a} {}", album.title),
        None => album.title.clone(),
    };
    format!("{base}?media=music&entity=album&limit=25&term={}", encode(&term))
}

/// `s` as a query value: letters, digits and `-_.~` as they are, spaces as `+`,
/// every other byte as `%XX`.
fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The first few of `found`, once each by title and artist. What's in brackets
/// counts here: a live or deluxe album has a cover of its own.
fn distinct(found: impl Iterator<Item = Candidate>) -> Vec<Candidate> {
    let mut seen = std::collections::HashSet::new();
    let letters =
        |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    found.filter(|c| seen.insert((letters(&c.title), letters(&c.artist)))).take(CANDIDATES).collect()
}

/// The albums in an iTunes search's answer.
fn itunes_albums(answer: &Value) -> Vec<Candidate> {
    let results = answer["results"].as_array().map(Vec::as_slice).unwrap_or_default();
    distinct(results.iter().filter_map(|r| {
        Some(Candidate {
            title: r["collectionName"].as_str()?.to_owned(),
            artist: r["artistName"].as_str().unwrap_or_default().to_owned(),
            url: sized(r["artworkUrl100"].as_str()?),
        })
    }))
}

/// The albums in a MusicBrainz release search's answer, with their covers at
/// `art`. An album's releases share its release group, whose cover is any of theirs.
fn archive_albums(answer: &Value, art: &str) -> Vec<Candidate> {
    let releases = answer["releases"].as_array().map(Vec::as_slice).unwrap_or_default();
    distinct(releases.iter().filter_map(|r| {
        let group = r["release-group"]["id"].as_str()?;
        // It goes in an address, so only an id's own characters.
        if !group.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return None;
        }
        let artist = r["artist-credit"].as_array().map(Vec::as_slice).unwrap_or_default();
        let name = |a: &Value| {
            format!(
                "{}{}",
                a["name"].as_str().unwrap_or_default(),
                a["joinphrase"].as_str().unwrap_or_default()
            )
        };
        Some(Candidate {
            title: r["title"].as_str()?.to_owned(),
            artist: artist.iter().map(name).collect(),
            url: format!("{art}/release-group/{group}/front-500"),
        })
    }))
}

/// The address of the cover, 600 pixels square, of the first result in a
/// search's answer that is `album`.
pub fn pick(answer: &Value, album: &Album) -> Option<String> {
    let title = fold(&album.title);
    let artist = album.artist.as_deref().map(fold);
    let results = answer["results"].as_array()?;
    results.iter().find_map(|r| {
        let name = fold(r["collectionName"].as_str()?);
        let by = fold(r["artistName"].as_str().unwrap_or_default());
        let artist_ok = match &artist {
            None => true,
            Some(a) => {
                by == *a || by == "variousartists" || (!by.is_empty() && (a.contains(&by) || by.contains(a)))
            }
        };
        let url = r["artworkUrl100"].as_str()?;
        (name == title && artist_ok).then(|| sized(url))
    })
}

/// An iTunes artwork address (`…/100x100bb.jpg`) for a picture `SIDE` pixels square.
fn sized(url: &str) -> String {
    match url.rsplit_once('/') {
        Some((dir, file)) if file.contains("x") && file.contains("bb.") => {
            let ext = file.rsplit_once('.').map_or("jpg", |(_, e)| e);
            format!("{dir}/{SIDE}x{SIDE}bb.{ext}")
        }
        _ => url.to_owned(),
    }
}

/// `url` up to the end of its host and port: `https://host:1/`.
fn origin(url: &str) -> String {
    let start = url.find("://").map_or(0, |i| i + 3);
    match url[start..].find('/') {
        Some(i) => url[..start + i + 1].to_owned(),
        None => format!("{url}/"),
    }
}

/// Whether `bytes` are a JPEG or a PNG (all a cover may be).
pub fn is_picture(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xff, 0xd8, 0xff]) || bytes.starts_with(b"\x89PNG\r\n\x1a\n")
}

/// Why a lookup gave no cover.
#[derive(Debug, PartialEq)]
pub enum Miss {
    /// The search found no such album: don't ask again for a while.
    NotFound,
    /// The service couldn't be reached, or refused: try again another time,
    /// and stop asking for now.
    Unreachable(String),
    /// Something about this album's answer was wrong.
    Bad(String),
}

/// Looks covers up over HTTP(S).
pub struct Lookup {
    base: String,
    agent: ureq::Agent,
}

impl Lookup {
    pub fn new(base: &str) -> Lookup {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .user_agent("idealos-importd")
            .build()
            .into();
        Lookup { base: base.to_owned(), agent }
    }

    /// `album`'s cover: a JPEG or PNG.
    pub fn cover(&self, album: &Album) -> Result<Vec<u8>, Miss> {
        let answer = self.ask(&search_url(&self.base, album))?;
        let url = pick(&answer, album).ok_or(Miss::NotFound)?;
        self.picture(&url)
    }

    /// The albums iTunes finds for `text`.
    pub fn itunes(&self, text: &str) -> Result<Vec<Candidate>, Miss> {
        let url = format!("{}?media=music&entity=album&limit=25&term={}", self.base, encode(text));
        Ok(itunes_albums(&self.ask(&url)?))
    }

    /// The albums MusicBrainz finds for `text`.
    pub fn archive(&self, archive: &Archive, text: &str) -> Result<Vec<Candidate>, Miss> {
        // `dismax` takes the words as they are, not as a query language.
        let url = format!("{}?fmt=json&dismax=true&limit=25&query={}", archive.search, encode(text));
        // It answers 503 when it's busy, or asked more than once a second.
        for _ in 0..3 {
            match self.ask(&url) {
                Err(Miss::Unreachable(_)) => std::thread::sleep(ARCHIVE_RETRY),
                answer => return Ok(archive_albums(&answer?, &archive.art)),
            }
        }
        Ok(archive_albums(&self.ask(&url)?, &archive.art))
    }

    fn ask(&self, url: &str) -> Result<Value, Miss> {
        let answer = self.get(url, MAX_ANSWER)?;
        serde_json::from_slice(&answer).map_err(|e| Miss::Bad(format!("the search's answer: {e}")))
    }

    /// The cover at `url`: a JPEG or PNG.
    pub fn picture(&self, url: &str) -> Result<Vec<u8>, Miss> {
        // Over HTTPS, or from the search's own server (a test's, over HTTP).
        if !url.starts_with("https://") && !url.starts_with(&origin(&self.base)) {
            return Err(Miss::Bad(format!("its cover isn't at an https: address ({url})")));
        }
        let bytes = self.get(url, MAX_COVER + 1)?;
        if bytes.len() as u64 > MAX_COVER {
            return Err(Miss::Bad(format!("its cover is over {} MB", MAX_COVER / 1024 / 1024)));
        }
        if !is_picture(&bytes) {
            return Err(Miss::Bad("its cover isn't a JPEG or PNG".into()));
        }
        Ok(bytes)
    }

    fn get(&self, url: &str, max: u64) -> Result<Vec<u8>, Miss> {
        let mut resp = self.agent.get(url).call().map_err(|e| Miss::Unreachable(e.to_string()))?;
        let status = resp.status().as_u16();
        match status {
            200 => {}
            404 => return Err(Miss::NotFound),
            403 | 429 | 500.. => return Err(Miss::Unreachable(format!("it answered {status}"))),
            _ => return Err(Miss::Bad(format!("it answered {status}"))),
        }
        let mut bytes = Vec::new();
        resp.body_mut()
            .as_reader()
            .take(max)
            .read_to_end(&mut bytes)
            .map_err(|e| Miss::Unreachable(format!("reading the answer: {e}")))?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn album(title: &str, artist: Option<&str>) -> Album {
        Album {
            title: title.into(),
            artist: artist.map(Into::into),
            bare: vec!["t".into()],
            ..Album::default()
        }
    }

    #[test]
    fn fold_ignores_case_punctuation_and_brackets() {
        assert_eq!(fold("Merry Christmas (Remastered)"), "merrychristmas");
        assert_eq!(fold("Christmas Jump & Jive"), "christmasjumpandjive");
        assert_eq!(fold("Tchaikovsky: The Nutcracker"), "tchaikovskythenutcracker");
        assert_eq!(fold("[Untitled]"), "untitled");
    }

    #[test]
    fn albums_group_tracks_and_find_a_shared_picture() {
        let tracks = vec![
            ("a1".into(), json!({"album": "Merry Christmas", "artist": "Andy Williams"})),
            (
                "a2".into(),
                json!({"album": "merry christmas", "artist": "Andy Williams", "artwork": {"$blob": "h"}}),
            ),
            ("b1".into(), json!({"album": "Cool Yule", "artist": "Bette Midler", "coverChecked": 50})),
            ("c1".into(), json!({"album": "Cool Yule", "albumArtist": "Someone Else", "coverChecked": 5})),
            ("n".into(), json!({"title": "No album"})),
        ];
        let found = albums(&tracks, 10);
        assert_eq!(found.len(), 3);
        let andy = found.iter().find(|a| a.title == "Merry Christmas").unwrap();
        assert_eq!(andy.bare, vec!["a1".to_owned()]);
        assert_eq!(andy.plan(), Plan::Share("h"));
        let bette = found.iter().find(|a| a.artist.as_deref() == Some("Bette Midler")).unwrap();
        assert_eq!(bette.plan(), Plan::Nothing, "looked up after `since`");
        let other = found.iter().find(|a| a.artist.as_deref() == Some("Someone Else")).unwrap();
        assert_eq!(other.plan(), Plan::Look, "looked up long ago");
    }

    #[test]
    fn search_url_encodes_the_term() {
        let url = search_url(ITUNES, &album("Jump & Jive", Some("Café Trio")));
        assert_eq!(
            url,
            "https://itunes.apple.com/search?media=music&entity=album&limit=25&term=Caf%C3%A9+Trio+Jump+%26+Jive"
        );
    }

    #[test]
    fn pick_takes_only_a_matching_album() {
        let answer = json!({"results": [
            {"collectionName": "The Andy Williams Christmas Album", "artistName": "Andy Williams",
             "artworkUrl100": "https://x/a/100x100bb.jpg"},
            {"collectionName": "Merry Christmas", "artistName": "Mariah Carey",
             "artworkUrl100": "https://x/m/100x100bb.jpg"},
            {"collectionName": "Merry Christmas (Remastered)", "artistName": "Andy Williams",
             "artworkUrl100": "https://x/w/100x100bb.jpg"},
        ]});
        let got = pick(&answer, &album("Merry Christmas", Some("Andy Williams")));
        assert_eq!(got.as_deref(), Some("https://x/w/600x600bb.jpg"));
        assert_eq!(pick(&answer, &album("Cool Yule", Some("Bette Midler"))), None);
        assert_eq!(pick(&json!({}), &album("Cool Yule", None)), None);
    }

    #[test]
    fn pick_accepts_compilations_and_names_that_contain_each_other() {
        let answer = json!({"results": [
            {"collectionName": "Tchaikovsky: The Nutcracker Suite Highlights", "artistName": "Berlin Radio Symphony Orchestra",
             "artworkUrl100": "https://x/n/100x100bb.png"},
        ]});
        let nut = album(
            "Tchaikovsky: The Nutcracker Suite Highlights",
            Some("Peter Wohlert; Berlin Radio Symphony Orchestra"),
        );
        assert_eq!(pick(&answer, &nut).as_deref(), Some("https://x/n/600x600bb.png"));
        let various = json!({"results": [
            {"collectionName": "Hits", "artistName": "Various Artists", "artworkUrl100": "https://x/v/100x100bb.jpg"},
        ]});
        assert!(pick(&various, &album("Hits", Some("Whoever"))).is_some());
        assert_eq!(pick(&various, &album("Other Hits", Some("Whoever"))), None);
    }

    #[test]
    fn origin_ends_at_the_host() {
        assert_eq!(origin("http://127.0.0.1:80/search"), "http://127.0.0.1:80/");
        assert_eq!(origin("https://itunes.apple.com"), "https://itunes.apple.com/");
    }

    #[test]
    fn pictures_are_jpegs_or_pngs() {
        assert!(is_picture(&[0xff, 0xd8, 0xff, 0xe0]));
        assert!(is_picture(b"\x89PNG\r\n\x1a\nrest"));
        assert!(!is_picture(b"<html>"));
    }

    #[test]
    fn a_persons_search_offers_every_album_once() {
        let itunes = json!({"results": [
            {"collectionName": "The Nutcracker Highlights", "artistName": "P. Wohlert", "artworkUrl100": "https://x/a/100x100bb.jpg"},
            {"collectionName": "The Nutcracker Highlights (Live)", "artistName": "P. Wohlert", "artworkUrl100": "https://x/b/100x100bb.jpg"},
            {"collectionName": "the nutcracker highlights", "artistName": "P Wohlert", "artworkUrl100": "https://x/c/100x100bb.jpg"},
            {"artistName": "No title"},
        ]});
        let found: Vec<_> = itunes_albums(&itunes).into_iter().map(|c| c.url).collect();
        assert_eq!(found, ["https://x/a/600x600bb.jpg", "https://x/b/600x600bb.jpg"]);

        let archive = json!({"releases": [
            {"title": "Duets", "artist-credit": [{"name": "Ann", "joinphrase": " & "}, {"name": "Bo"}], "release-group": {"id": "ab-12"}},
            {"title": "Duets", "artist-credit": [{"name": "Ann & Bo"}], "release-group": {"id": "ab-12"}},
            {"title": "Odd", "artist-credit": [], "release-group": {"id": "../../x"}},
        ]});
        let found = archive_albums(&archive, "https://art");
        assert_eq!(
            found,
            [Candidate {
                title: "Duets".into(),
                artist: "Ann & Bo".into(),
                url: "https://art/release-group/ab-12/front-500".into()
            }]
        );
        assert!(archive_albums(&json!({}), "https://art").is_empty());
    }
}
