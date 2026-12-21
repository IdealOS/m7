//! Talking to a Jellyfin server: the few calls jellyfind makes ([`Api`]), over
//! HTTP ([`Http`]), or a pretend server in development and tests
//! ([`crate::fake`]).
//!
//! Every request after signing in carries the access token in the
//! `Authorization: MediaBrowser ...` header Jellyfin expects, and goes only to
//! the server the token came from. Paths are the current ones (Jellyfin 10.9
//! on: the user as a query parameter); a server too old for them answers 404,
//! and the old path (`/Users/{id}/...`) is tried instead.

use std::io::Read;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

/// The client and version jellyfind says it is.
pub const CLIENT: &str = "IdealOS";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The most an answer may be: JSON pages and posters.
const MAX_BODY: u64 = 32 * 1024 * 1024;

/// What went wrong.
#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// The server couldn't be reached, or answered oddly, in words for the user.
    Unreachable(String),
    /// The server turned down the user and password, or the token.
    Denied,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Unreachable(why) => f.write_str(why),
            Error::Denied => f.write_str("the server turned down the sign-in"),
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// A signed-in session with a server.
#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    /// `https://host:port`, no trailing slash.
    pub address: String,
    pub token: String,
    pub user_id: String,
    pub device_id: String,
}

/// What signing in gave.
#[derive(Debug, Clone, PartialEq)]
pub struct Auth {
    pub token: String,
    pub user_id: String,
    pub user_name: String,
}

/// An item as the server sends it, with the fields jellyfind asks for.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Item {
    pub id: String,
    pub name: Option<String>,
    pub sort_name: Option<String>,
    #[serde(rename = "Type")]
    pub kind: Option<String>,
    pub collection_type: Option<String>,
    pub series_id: Option<String>,
    pub series_name: Option<String>,
    pub season_id: Option<String>,
    pub index_number: Option<i64>,
    pub parent_index_number: Option<i64>,
    pub production_year: Option<i64>,
    pub overview: Option<String>,
    pub run_time_ticks: Option<i64>,
    pub date_created: Option<String>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub user_data: Option<UserData>,
    pub image_tags: Option<ImageTags>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct UserData {
    pub played: bool,
    pub playback_position_ticks: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ImageTags {
    pub primary: Option<String>,
}

/// One page of items.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Page {
    pub items: Vec<Item>,
    pub total_record_count: u32,
}

/// What the server says of an item's files, for playing it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct PlaybackInfo {
    pub media_sources: Vec<MediaSource>,
    pub play_session_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct MediaSource {
    pub id: String,
    /// Such as `mkv`, or `mov,mp4,m4a,3gp,3g2,mj2` for an MP4.
    pub container: Option<String>,
    pub media_streams: Vec<MediaStream>,
    pub default_audio_stream_index: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct MediaStream {
    /// `Video`, `Audio`, `Subtitle`.
    #[serde(rename = "Type")]
    pub kind: Option<String>,
    pub codec: Option<String>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub index: i64,
    pub is_default: bool,
}

/// What playing is at, for the server's `/Sessions/Playing...`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Report {
    Started,
    Progress,
    Stopped,
}

/// The item types synced from a library.
pub const ITEM_TYPES: &str = "Movie,Series,Season,Episode,Video";
/// The fields asked for beyond the usual ones.
pub const FIELDS: &str = "Overview,SortName,DateCreated,Width,Height";

/// The most episodes asked for in Next up.
pub const NEXT_UP: u32 = 50;

/// The calls jellyfind makes. Blocking: run them off the bus's thread.
pub trait Api: Send + Sync {
    /// The server's own name (`/System/Info/Public`), which also says it's Jellyfin.
    fn server_name(&self, address: &str) -> Result<String>;
    /// Sign in as `user`.
    fn authenticate(&self, address: &str, user: &str, password: &str, device_id: &str) -> Result<Auth>;
    /// The user's libraries.
    fn views(&self, s: &Session) -> Result<Vec<Item>>;
    /// Items in `library`, from `start`, at most `limit`.
    fn items(&self, s: &Session, library: &str, start: u32, limit: u32) -> Result<Page>;
    /// The episodes to watch next, one for each show under way, the show watched
    /// last first. Ones already started are left out: they're to carry on with.
    fn next_up(&self, s: &Session) -> Result<Vec<Item>>;
    /// An item's poster, `tag` being the one the item named, as a JPEG at most
    /// `height` pixels tall.
    fn poster(&self, s: &Session, id: &str, tag: &str, height: u32) -> Result<Vec<u8>>;
    /// Sign out: the token stops working.
    fn logout(&self, s: &Session) -> Result<()>;
    /// An item's files, for playing it.
    fn playback_info(&self, s: &Session, id: &str) -> Result<PlaybackInfo>;
    /// The address of an item's file as it is, which takes Range requests.
    /// It carries the token: it goes only to videod and audiod.
    fn stream_url(&self, s: &Session, id: &str, media_source: &str, play_session: &str) -> String {
        format!(
            "{}/Videos/{}/stream?static=true&mediaSourceId={}&PlaySessionId={}&DeviceId={}&api_key={}",
            s.address,
            enc(id),
            enc(media_source),
            enc(play_session),
            enc(&s.device_id),
            enc(&s.token)
        )
    }
    /// The address of a live stream of an item's sound, which the server
    /// converts to MP3 in stereo as it's read, from audio stream `index`; and the
    /// query parameter that starts it at a time (in 100 ns ticks). It carries the
    /// token: it goes only to videod and audiod.
    fn sound_url(
        &self,
        s: &Session,
        id: &str,
        media_source: &str,
        play_session: &str,
        index: i64,
    ) -> (String, String) {
        let url = format!(
            "{}/Audio/{}/stream.mp3?AudioCodec=mp3&AudioBitRate=192000&MaxAudioChannels=2&AudioStreamIndex={index}\
             &mediaSourceId={}&PlaySessionId={}&DeviceId={}&api_key={}",
            s.address,
            enc(id),
            enc(media_source),
            enc(play_session),
            enc(&s.device_id),
            enc(&s.token)
        );
        (url, "StartTimeTicks".to_owned())
    }
    /// Tell the server where playing an item is.
    fn report(&self, s: &Session, what: Report, body: &Value) -> Result<()>;
}

/// A server's address as typed, made `scheme://host[:port]`: `http://` if no
/// scheme is given (Jellyfin on a home network usually has no certificate),
/// any path, query or trailing slash dropped. `None` if it can't be one.
pub fn address(typed: &str) -> Option<String> {
    let t = typed.trim();
    let (scheme, rest) = match t.split_once("://") {
        Some((s, r)) if s.eq_ignore_ascii_case("http") || s.eq_ignore_ascii_case("https") => {
            (s.to_ascii_lowercase(), r)
        }
        Some(_) => return None,
        None => ("http".to_owned(), t),
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() || host.contains('@') || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    // A port, if any, must be a number.
    if let Some((h, port)) = host.rsplit_once(':')
        && !h.ends_with(']')
        && !host.starts_with('[')
        && (h.is_empty() || port.parse::<u16>().is_err())
    {
        return None;
    }
    Some(format!("{scheme}://{}", host.to_ascii_lowercase()))
}

/// The `Authorization` header's value.
pub fn authorization(device_id: &str, token: Option<&str>) -> String {
    let mut h = format!(
        "MediaBrowser Client=\"{CLIENT}\", Device=\"{CLIENT}\", DeviceId=\"{device_id}\", Version=\"{VERSION}\""
    );
    if let Some(t) = token {
        h.push_str(&format!(", Token=\"{t}\""));
    }
    h
}

/// A query string's value, percent-encoded.
fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~,".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Jellyfin over HTTP(S).
pub struct Http {
    agent: ureq::Agent,
}

impl Default for Http {
    fn default() -> Http {
        Http::new()
    }
}

impl Http {
    pub fn new() -> Http {
        // A server on the home network is often at a `.local` name, which only
        // mDNS finds here.
        let agent = mdns::agent(
            ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(60)))
                .timeout_connect(Some(Duration::from_secs(10)))
                .http_status_as_error(false)
                .user_agent(format!("idealos-jellyfind/{VERSION}"))
                .build(),
        );
        Http { agent }
    }

    /// GET `url`: the status and body.
    fn get(&self, url: &str, auth: &str) -> Result<(u16, Vec<u8>)> {
        let resp = self.agent.get(url).header("Authorization", auth).call();
        Http::answer(resp)
    }

    /// POST `body` as JSON to `url`: the status and body.
    fn post(&self, url: &str, auth: &str, body: &Value) -> Result<(u16, Vec<u8>)> {
        let resp = self
            .agent
            .post(url)
            .header("Authorization", auth)
            .header("Content-Type", "application/json")
            .send(body.to_string());
        Http::answer(resp)
    }

    fn answer(
        resp: std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<(u16, Vec<u8>)> {
        let mut resp = resp.map_err(|e| Error::Unreachable(reach_error(&e)))?;
        let status = resp.status().as_u16();
        let mut body = Vec::new();
        resp.body_mut()
            .as_reader()
            .take(MAX_BODY)
            .read_to_end(&mut body)
            .map_err(|e| Error::Unreachable(format!("reading the server's answer: {e}")))?;
        Ok((status, body))
    }

    /// GET JSON from `path` on the session's server, trying `old` if the server
    /// doesn't know `path`.
    fn get_json<T: serde::de::DeserializeOwned>(&self, s: &Session, path: &str, old: &str) -> Result<T> {
        let auth = authorization(&s.device_id, Some(&s.token));
        let (mut status, mut body) = self.get(&format!("{}{path}", s.address), &auth)?;
        if status == 404 {
            (status, body) = self.get(&format!("{}{old}", s.address), &auth)?;
        }
        checked(status, &body)?;
        serde_json::from_slice(&body)
            .map_err(|e| Error::Unreachable(format!("the server answered oddly: {e}")))
    }
}

/// An HTTP status as an error, if it is one.
fn checked(status: u16, body: &[u8]) -> Result<()> {
    match status {
        200..=299 => Ok(()),
        401 | 403 => Err(Error::Denied),
        _ => {
            let text = String::from_utf8_lossy(&body[..body.len().min(200)]).trim().to_owned();
            Err(Error::Unreachable(if text.is_empty() {
                format!("the server answered {status}")
            } else {
                format!("the server answered {status}: {text}")
            }))
        }
    }
}

/// Why a request didn't get an answer, in words for the user.
fn reach_error(e: &ureq::Error) -> String {
    match e {
        ureq::Error::HostNotFound => "no server by that name was found".into(),
        ureq::Error::ConnectionFailed => "the server didn't answer".into(),
        ureq::Error::Timeout(_) => "the server took too long to answer".into(),
        ureq::Error::Io(io) => format!("couldn't reach the server: {io}"),
        other => format!("couldn't reach the server: {other}"),
    }
}

impl Api for Http {
    fn server_name(&self, address: &str) -> Result<String> {
        let (status, body) = self.get(&format!("{address}/System/Info/Public"), &authorization("", None))?;
        checked(status, &body)?;
        let v: Value = serde_json::from_slice(&body)
            .map_err(|_| Error::Unreachable("that isn't a Jellyfin server".into()))?;
        match v.get("ServerName").and_then(Value::as_str) {
            Some(name) => Ok(name.to_owned()),
            None if v.get("Id").is_some() => Ok(String::new()),
            None => Err(Error::Unreachable("that isn't a Jellyfin server".into())),
        }
    }

    fn authenticate(&self, address: &str, user: &str, password: &str, device_id: &str) -> Result<Auth> {
        let url = format!("{address}/Users/AuthenticateByName");
        let (status, body) =
            self.post(&url, &authorization(device_id, None), &json!({"Username": user, "Pw": password}))?;
        if status == 400 || status == 401 || status == 403 {
            return Err(Error::Denied);
        }
        checked(status, &body)?;
        let v: Value = serde_json::from_slice(&body)
            .map_err(|_| Error::Unreachable("the server answered oddly".into()))?;
        let token = v.get("AccessToken").and_then(Value::as_str);
        let id = v.pointer("/User/Id").and_then(Value::as_str);
        match (token, id) {
            (Some(token), Some(id)) => Ok(Auth {
                token: token.into(),
                user_id: id.into(),
                user_name: v.pointer("/User/Name").and_then(Value::as_str).unwrap_or(user).into(),
            }),
            _ => Err(Error::Unreachable("the server's sign-in answer had no token".into())),
        }
    }

    fn views(&self, s: &Session) -> Result<Vec<Item>> {
        let u = enc(&s.user_id);
        let page: Page = self.get_json(s, &format!("/UserViews?userId={u}"), &format!("/Users/{u}/Views"))?;
        Ok(page.items)
    }

    fn items(&self, s: &Session, library: &str, start: u32, limit: u32) -> Result<Page> {
        let q = format!(
            "ParentId={}&Recursive=true&IncludeItemTypes={ITEM_TYPES}&Fields={FIELDS}&StartIndex={start}&Limit={limit}&SortBy=SortName&EnableTotalRecordCount=true&EnableImageTypes=Primary&ImageTypeLimit=1",
            enc(library)
        );
        let u = enc(&s.user_id);
        self.get_json(s, &format!("/Items?userId={u}&{q}"), &format!("/Users/{u}/Items?{q}"))
    }

    fn next_up(&self, s: &Session) -> Result<Vec<Item>> {
        // The same path on every version; one that doesn't know EnableResumable ignores it.
        let p = format!(
            "/Shows/NextUp?userId={}&Limit={NEXT_UP}&EnableResumable=false&EnableImages=false",
            enc(&s.user_id)
        );
        let page: Page = self.get_json(s, &p, &p)?;
        Ok(page.items)
    }

    fn poster(&self, s: &Session, id: &str, tag: &str, height: u32) -> Result<Vec<u8>> {
        let url = format!(
            "{}/Items/{}/Images/Primary?tag={}&fillHeight={height}&quality=85&format=Jpg",
            s.address,
            enc(id),
            enc(tag)
        );
        let (status, body) = self.get(&url, &authorization(&s.device_id, Some(&s.token)))?;
        checked(status, &body)?;
        Ok(body)
    }

    fn logout(&self, s: &Session) -> Result<()> {
        let url = format!("{}/Sessions/Logout", s.address);
        let (status, body) = self.post(&url, &authorization(&s.device_id, Some(&s.token)), &json!({}))?;
        checked(status, &body)
    }

    fn playback_info(&self, s: &Session, id: &str) -> Result<PlaybackInfo> {
        let p = format!("/Items/{}/PlaybackInfo?userId={}", enc(id), enc(&s.user_id));
        self.get_json(s, &p, &p)
    }

    fn report(&self, s: &Session, what: Report, body: &Value) -> Result<()> {
        let path = match what {
            Report::Started => "/Sessions/Playing",
            Report::Progress => "/Sessions/Playing/Progress",
            Report::Stopped => "/Sessions/Playing/Stopped",
        };
        let url = format!("{}{path}", s.address);
        let (status, answer) = self.post(&url, &authorization(&s.device_id, Some(&s.token)), body)?;
        checked(status, &answer)
    }
}

/// Codecs audiod decodes (symphonia's), as Jellyfin names them.
const SOUND_CODECS: &[&str] = &["aac", "mp3", "flac", "vorbis", "alac"];

/// How to play an item: which of its files, and if its sound can't be played
/// as it is, the audio stream for the server to convert.
#[derive(Debug, PartialEq)]
pub struct Playable<'a> {
    pub source: &'a MediaSource,
    pub convert: Option<i64>,
}

/// How to play an item; or why it can't be, in words for the user.
pub fn playable(info: &PlaybackInfo) -> std::result::Result<Playable<'_>, String> {
    let mut why = String::from("The server has no file for it.");
    for source in &info.media_sources {
        let container = source.container.as_deref().unwrap_or("").to_ascii_lowercase();
        let video = source.media_streams.iter().find(|m| m.kind.as_deref() == Some("Video"));
        let Some(video) = video else {
            why = "It has no picture.".into();
            continue;
        };
        let codec = video.codec.as_deref().unwrap_or("").to_ascii_lowercase();
        if !container.split(',').any(|c| matches!(c, "mp4" | "mov" | "m4v" | "mkv" | "matroska")) {
            why = format!(
                "It's in a {} file, and this device plays only MP4 and Matroska from the server so far.",
                container.split(',').next().unwrap_or("?").to_uppercase()
            );
            continue;
        }
        if codec != "h264" {
            let name = match codec.as_str() {
                "hevc" | "h265" => "HEVC (H.265)".to_owned(),
                "mpeg2video" => "MPEG-2".to_owned(),
                "" => "a format the server doesn't name".to_owned(),
                other => other.to_uppercase(),
            };
            why = format!(
                "It's {name}, and this device decodes only H.264 itself. Having the server convert it isn't supported yet."
            );
            continue;
        }
        let (w, h) = (video.width.unwrap_or(0), video.height.unwrap_or(0));
        if w > 1920 || h > 1088 {
            why = format!("It's {w}×{h}, and this device decodes H.264 only up to 1920×1080.");
            continue;
        }
        let audio: Vec<&MediaStream> =
            source.media_streams.iter().filter(|m| m.kind.as_deref() == Some("Audio")).collect();
        let sound = source
            .default_audio_stream_index
            .and_then(|i| audio.iter().find(|m| m.index == i))
            .or_else(|| audio.iter().find(|m| m.is_default))
            .or_else(|| audio.first());
        let convert = sound
            .filter(|m| {
                let c = m.codec.as_deref().unwrap_or("").to_ascii_lowercase();
                !SOUND_CODECS.contains(&c.as_str()) && !c.starts_with("pcm")
            })
            .map(|m| m.index);
        return Ok(Playable { source, convert });
    }
    Err(why)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_made_scheme_host_and_port() {
        assert_eq!(address("media.example.com:8096").as_deref(), Some("http://media.example.com:8096"));
        assert_eq!(
            address(" HTTPS://Media.Example.com:8096/web/#/home ").as_deref(),
            Some("https://media.example.com:8096")
        );
        assert_eq!(address("http://192.168.1.20:8096/").as_deref(), Some("http://192.168.1.20:8096"));
        assert_eq!(address("http://[fe80::1]:8096").as_deref(), Some("http://[fe80::1]:8096"));
        assert_eq!(address("nas.local").as_deref(), Some("http://nas.local"));
        assert_eq!(address(""), None);
        assert_eq!(address("ftp://nas"), None);
        assert_eq!(address("http://user@nas"), None);
        assert_eq!(address("nas:port"), None);
        assert_eq!(address("my nas"), None);
    }

    #[test]
    fn the_header_says_who_is_asking() {
        assert_eq!(
            authorization("d1", Some("t1")),
            format!(
                "MediaBrowser Client=\"IdealOS\", Device=\"IdealOS\", DeviceId=\"d1\", Version=\"{VERSION}\", Token=\"t1\""
            )
        );
        assert!(!authorization("d1", None).contains("Token"));
    }

    #[test]
    fn a_page_of_items_is_read() {
        let page: Page = serde_json::from_value(json!({
            "Items": [{
                "Id": "e1", "Name": "Pilot", "Type": "Episode", "SeriesId": "s1", "SeriesName": "Show",
                "SeasonId": "se1", "IndexNumber": 1, "ParentIndexNumber": 1, "RunTimeTicks": 26_000_000_000i64,
                "DateCreated": "2024-03-01T10:00:00.0000000Z",
                "UserData": {"Played": false, "PlaybackPositionTicks": 6_000_000_000i64, "IsFavorite": true},
                "ImageTags": {"Primary": "abc"}, "Unknown": 1
            }],
            "TotalRecordCount": 7,
            "StartIndex": 0
        }))
        .unwrap();
        assert_eq!(page.total_record_count, 7);
        let e = &page.items[0];
        assert_eq!(
            (e.kind.as_deref(), e.index_number, e.parent_index_number),
            (Some("Episode"), Some(1), Some(1))
        );
        assert_eq!(e.user_data.as_ref().unwrap().playback_position_ticks, 6_000_000_000);
        assert_eq!(e.image_tags.as_ref().unwrap().primary.as_deref(), Some("abc"));
    }

    #[test]
    fn query_values_are_encoded() {
        assert_eq!(enc("a b&c/é"), "a%20b%26c%2F%C3%A9");
    }
}
