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

use protocol::jellyfin::Track;
use protocol::video::{DecodeLimits, Decodes, PictureInfo, TrackInfo, VideoInfo};
use serde::Deserialize;
use serde_json::{Value, json};

/// The client and version jellyfind says it is.
pub const CLIENT: &str = "Moxon";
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
    /// Why the server has nothing to play, such as `NotAllowed`.
    pub error_code: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct MediaSource {
    pub id: String,
    /// Such as `mkv`, or `mov,mp4,m4a,3gp,3g2,mj2` for an MP4.
    pub container: Option<String>,
    /// Bytes, and bits a second of all of it.
    pub size: Option<u64>,
    pub bitrate: Option<u64>,
    pub run_time_ticks: Option<i64>,
    pub media_streams: Vec<MediaStream>,
    pub default_audio_stream_index: Option<i64>,
    /// Where it can be had converted, on the server (its path, with the token),
    /// when that was asked for.
    pub transcoding_url: Option<String>,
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
    pub bit_depth: Option<i64>,
    /// `Main`, `Main 10`, `High`.
    pub profile: Option<String>,
    /// `SDR` or `HDR`, and which: `HDR10`, `HLG`, `DOVI`.
    pub video_range: Option<String>,
    pub video_range_type: Option<String>,
    /// Pictures a second.
    pub real_frame_rate: Option<f64>,
    pub channels: Option<u32>,
    pub index: i64,
    pub is_default: bool,
    /// What it is, in words: `English - AC3 - 5.1`.
    pub display_title: Option<String>,
    pub title: Option<String>,
    pub language: Option<String>,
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

/// What sound this device can't play is converted to.
pub const SOUND_CONVERTED: &str = "mp3";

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
    /// The same, asking for it converted: its source has a `transcoding_url`.
    fn convert(&self, s: &Session, id: &str, c: &Convert) -> Result<PlaybackInfo>;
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
            "{}/Audio/{}/stream.{SOUND_CONVERTED}?AudioCodec={SOUND_CONVERTED}&AudioBitRate=192000&MaxAudioChannels=2&AudioStreamIndex={index}\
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
                .user_agent(format!("moxon-jellyfind/{VERSION}"))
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

    fn convert(&self, s: &Session, id: &str, c: &Convert) -> Result<PlaybackInfo> {
        let url = format!("{}/Items/{}/PlaybackInfo?userId={}", s.address, enc(id), enc(&s.user_id));
        let auth = authorization(&s.device_id, Some(&s.token));
        let (status, body) = self.post(&url, &auth, &convert_body(&s.user_id, c))?;
        checked(status, &body)?;
        serde_json::from_slice(&body)
            .map_err(|e| Error::Unreachable(format!("the server answered oddly: {e}")))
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
/// The largest converted picture asked for, 1080p, whose lines are stored as 1088.
const MAX_WIDTH: i64 = 1920;
const MAX_HEIGHT: i64 = 1088;
/// The most a converted film may be, in bits a second: good 1080p, and well
/// within what Wi-Fi carries.
const MAX_BITRATE: i64 = 15_000_000;

impl MediaStream {
    fn is(&self, kind: &str) -> bool {
        self.kind.as_deref() == Some(kind)
    }

    fn codec(&self) -> String {
        self.codec.as_deref().unwrap_or("").to_ascii_lowercase()
    }

    /// What it is, for the user.
    fn label(&self) -> String {
        said(&self.display_title)
            .or_else(|| said(&self.title))
            .or_else(|| said(&self.language))
            .unwrap_or_else(|| format!("Track {}", self.index))
    }
}

/// `s`, unless it says nothing.
fn said(s: &Option<String>) -> Option<String> {
    s.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("unknown"))
        .map(str::to_owned)
}

impl MediaSource {
    /// What it is, for showing its details. Only what's named here: the server also
    /// says where the file is, which is nobody's business.
    pub fn describe(&self) -> VideoInfo {
        let positive = |n: Option<i64>| n.and_then(|n| u32::try_from(n).ok()).filter(|&n| n > 0);
        let codec = |m: &MediaStream| said(&m.codec).map(|c| c.to_ascii_lowercase());
        let tracks = |kind: &str| -> Vec<TrackInfo> {
            let of_kind = self.media_streams.iter().filter(|m| m.is(kind));
            of_kind
                .map(|m| TrackInfo {
                    language: said(&m.language).filter(|l| l != "und"),
                    codec: codec(m),
                    channels: m.channels.filter(|&n| n > 0),
                    title: said(&m.title),
                })
                .collect()
        };
        let picture = self.media_streams.iter().find(|m| m.is("Video")).map(|m| PictureInfo {
            codec: codec(m),
            profile: said(&m.profile),
            bit_depth: positive(m.bit_depth),
            width: positive(m.width),
            height: positive(m.height),
            frame_rate: m.real_frame_rate.filter(|r| *r > 0.0),
            range: said(&m.video_range_type).or_else(|| said(&m.video_range)),
        });
        VideoInfo {
            container: said(&self.container).map(|c| c.to_ascii_lowercase()),
            duration: self.run_time_ticks.filter(|&t| t > 0).map(|t| t as f64 / 1e7),
            size: self.size.filter(|&n| n > 0),
            bitrate: self.bitrate.filter(|&n| n > 0),
            picture,
            sound: tracks("Audio"),
            subtitles: tracks("Subtitle"),
        }
        .with_bitrate()
    }

    /// Its tracks of `kind`, for the user to choose from.
    pub fn tracks(&self, kind: &str) -> Vec<Track> {
        let of_kind = self.media_streams.iter().filter(|m| m.is(kind));
        of_kind.map(|m| Track { index: m.index, label: m.label() }).collect()
    }
}

/// How to play an item.
#[derive(Debug, PartialEq)]
pub struct Playable<'a> {
    /// Which of its files.
    pub source: &'a MediaSource,
    /// The server is to convert the picture: this device can't decode it, or
    /// subtitles are to be drawn into it.
    pub convert: bool,
    /// The sound track to play, if it has any.
    pub audio: Option<i64>,
    /// The sound can't be played from the file: the server is to convert it.
    pub convert_sound: bool,
    pub subtitle: Option<i64>,
}

/// How to play an item on a device that `decodes` so, with sound track `audio` (the server's choice if `None`)
/// and `subtitle` drawn into it; or why it can't be, in words for the user. A file
/// that plays as it is comes before one to convert, unless `convert` says it's been
/// tried and couldn't be.
pub fn playable(
    info: &PlaybackInfo,
    decodes: Decodes,
    convert: bool,
    audio: Option<i64>,
    subtitle: Option<i64>,
) -> std::result::Result<Playable<'_>, String> {
    let films = || info.media_sources.iter().filter(|s| s.media_streams.iter().any(|m| m.is("Video")));
    let direct = films().find(|s| !convert && subtitle.is_none() && decodable(s, decodes));
    let Some(source) = direct.or_else(|| films().next()) else {
        let none = info.media_sources.is_empty();
        return Err(if none { "The server has no file for it." } else { "It has no picture." }.into());
    };
    let has = |kind: &str, index: i64| source.media_streams.iter().any(|m| m.is(kind) && m.index == index);
    if let Some(i) = subtitle.filter(|&i| !has("Subtitle", i)) {
        return Err(format!("It has no subtitles numbered {i}."));
    }
    let sounds: Vec<&MediaStream> = source.media_streams.iter().filter(|m| m.is("Audio")).collect();
    // The one audiod finds in the file.
    let own = sounds.iter().find(|m| m.is_default).or(sounds.first());
    let sound = match audio {
        Some(i) => {
            Some(sounds.iter().find(|m| m.index == i).ok_or_else(|| format!("It has no sound track {i}."))?)
        }
        None => {
            let servers = source.default_audio_stream_index;
            servers.and_then(|i| sounds.iter().find(|m| m.index == i)).or(own)
        }
    };
    let convert = direct.is_none();
    let playable =
        |m: &MediaStream| SOUND_CODECS.contains(&m.codec().as_str()) || m.codec().starts_with("pcm");
    Ok(Playable {
        source,
        convert,
        audio: sound.map(|m| m.index),
        convert_sound: sound
            .is_some_and(|m| convert || !playable(m) || own.is_some_and(|own| own.index != m.index)),
        subtitle,
    })
}

/// Whether a device that `decodes` so can play `source`'s picture from the file as it is.
fn decodable(source: &MediaSource, decodes: Decodes) -> bool {
    let container = source.container.as_deref().unwrap_or("").to_ascii_lowercase();
    let Some(video) = source.media_streams.iter().find(|m| m.is("Video")) else { return false };
    container.split(',').any(|c| matches!(c, "mp4" | "mov" | "m4v" | "mkv" | "matroska"))
        && match video.codec().as_str() {
            "h264" => decodes.h264.is_some_and(|l| within(video, &l)),
            "hevc" | "h265" => decodes.hevc.is_some_and(|l| within(video, &l) && plain_hevc(video)),
            _ => false,
        }
}

/// Whether a decoder with limits `l` takes `video`, by its size, depth and rate.
fn within(video: &MediaStream, l: &DecodeLimits) -> bool {
    let (w, h) = (video.width.unwrap_or(0), video.height.unwrap_or(0));
    video.bit_depth.is_none_or(|b| b <= 8 || b == 10 && l.ten_bit)
        && w <= l.width.into()
        && h <= l.height.into()
        && (w <= MAX_WIDTH && h <= MAX_HEIGHT || video.real_frame_rate.is_none_or(|r| r <= l.large_rate))
}

/// Main and Main 10, and not HDR: nothing here maps its brightness to an ordinary
/// display's, and the server does when it converts.
fn plain_hevc(video: &MediaStream) -> bool {
    video.profile.as_deref().is_none_or(|p| matches!(p, "" | "Main" | "Main 10"))
        && !video.video_range.as_deref().is_some_and(|r| r.eq_ignore_ascii_case("hdr"))
}

/// What to ask the server for an item converted.
#[derive(Debug, Clone, PartialEq)]
pub struct Convert {
    pub media_source: String,
    pub audio: Option<i64>,
    pub subtitle: Option<i64>,
    /// Seconds in.
    pub start: f64,
}

/// The body asking for `c`: what this device plays, as Jellyfin's device profiles
/// say it. H.264 in MPEG-TS segments; a picture that already is what's wanted
/// (H.264 in an AVI, say) is only moved over. With no kinds of subtitle listed as
/// shown here, chosen ones are drawn into the picture.
pub fn convert_body(user_id: &str, c: &Convert) -> Value {
    let most = |property: &str, value: String| json!({"Condition": "LessThanEqual", "Property": property, "Value": value, "IsRequired": false});
    json!({
        "UserId": user_id,
        "MediaSourceId": c.media_source,
        "AudioStreamIndex": c.audio,
        // -1 is none; leaving it out has the server choose for the user.
        "SubtitleStreamIndex": c.subtitle.unwrap_or(-1),
        "StartTimeTicks": (c.start.max(0.0) * 1e7) as i64,
        "MaxStreamingBitrate": MAX_BITRATE,
        "EnableDirectPlay": false,
        "EnableDirectStream": false,
        "EnableTranscoding": true,
        "AllowVideoStreamCopy": c.subtitle.is_none(),
        "AllowAudioStreamCopy": true,
        "DeviceProfile": {
            "Name": CLIENT,
            "MaxStreamingBitrate": MAX_BITRATE,
            "DirectPlayProfiles": [],
            "TranscodingProfiles": [{
                "Type": "Video",
                "Context": "Streaming",
                "Protocol": "hls",
                "Container": "ts",
                "VideoCodec": "h264",
                "AudioCodec": "aac",
                "MaxAudioChannels": "2",
                "MinSegments": 1,
                "BreakOnNonKeyFrames": false,
            }],
            "CodecProfiles": [{
                "Type": "Video",
                "Codec": "h264",
                "Conditions": [
                    most("Width", MAX_WIDTH.to_string()),
                    most("Height", MAX_HEIGHT.to_string()),
                    most("VideoLevel", "42".into()),
                    most("VideoBitDepth", "8".into()),
                ],
            }],
            "SubtitleProfiles": [],
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hevc_plays_as_it_is_within_what_the_hardware_does() {
        let video = |more: Value| {
            let mut v = json!({"Type": "Video", "Codec": "hevc", "Width": 3840, "Height": 2160, "BitDepth": 10,
                "Profile": "Main 10", "VideoRange": "SDR", "RealFrameRate": 23.976});
            v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            v
        };
        let converts = |more: Value, asked: bool| {
            let info =
                json!({"MediaSources": [{"Id": "a", "Container": "mkv", "MediaStreams": [video(more)]}]});
            playable(&serde_json::from_value(info).unwrap(), Decodes::PI_4, asked, None, None)
                .unwrap()
                .convert
        };
        assert!(!converts(json!({}), false), "4K, ten bits");
        assert!(!converts(json!({"BitDepth": 8, "Profile": "Main"}), false));
        assert!(!converts(json!({"Width": 1920, "Height": 1080, "RealFrameRate": 60}), false));
        assert!(converts(json!({}), true), "asked to");
        assert!(converts(json!({"VideoRange": "HDR"}), false));
        assert!(converts(json!({"RealFrameRate": 59.94}), false), "4K at 60");
        assert!(converts(json!({"Width": 7680, "Height": 4320}), false));
        assert!(converts(json!({"BitDepth": 12, "Profile": "Rext"}), false));
        assert!(converts(json!({"Codec": "av1"}), false));
        assert!(converts(json!({"Codec": "h264"}), false), "H.264 keeps its own limits");
    }

    #[test]
    fn what_plays_as_it_is_goes_by_what_the_device_decodes() {
        let film = |codec: &str, width: u32, bits: u8, rate: f64| {
            let video = json!({"Type": "Video", "Codec": codec, "Width": width, "Height": width * 9 / 16,
                "BitDepth": bits, "RealFrameRate": rate});
            serde_json::from_value(
                json!({"MediaSources": [{"Id": "a", "Container": "mkv", "MediaStreams": [video]}]}),
            )
            .unwrap()
        };
        let plays = |d: Decodes, info: PlaybackInfo| !playable(&info, d, false, None, None).unwrap().convert;
        let most = DecodeLimits { width: 4096, height: 4096, ten_bit: true, large_rate: 61.0 };
        let pc = Decodes { h264: Some(DecodeLimits { ten_bit: false, ..most }), hevc: Some(most) };
        for (codec, rate) in [("h264", 24.0), ("h264", 60.0), ("hevc", 60.0)] {
            assert!(plays(pc, film(codec, 3840, 8, rate)), "4K {codec} at {rate} on a PC");
            assert!(!plays(Decodes::PI_4, film(codec, 3840, 8, rate)), "but not on a Pi");
        }
        assert!(!plays(pc, film("h264", 1920, 10, 24.0)), "10-bit H.264");
        assert!(!plays(pc, film("hevc", 3840, 8, 120.0)), "4K at 120");
        let old = Decodes { h264: pc.h264, hevc: None };
        assert!(plays(old, film("h264", 1920, 8, 24.0)));
        assert!(!plays(old, film("hevc", 1920, 8, 24.0)), "no H.265 at all");
        let eight = Decodes { hevc: Some(DecodeLimits { ten_bit: false, ..most }), ..pc };
        assert!(!plays(eight, film("hevc", 1920, 10, 24.0)), "H.265 in 8 bits only");
    }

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
                "MediaBrowser Client=\"Moxon\", Device=\"Moxon\", DeviceId=\"d1\", Version=\"{VERSION}\", Token=\"t1\""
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
    fn a_file_is_described_without_where_it_is() {
        let info: PlaybackInfo = serde_json::from_value(json!({"MediaSources": [{
            "Id": "a", "Container": "mkv", "Path": "/films/secret/film.mkv", "Size": 6_000_000_000u64,
            "Bitrate": 16_000_000, "RunTimeTicks": 7_340_000_000i64, "MediaStreams": [
                {"Type": "Video", "Codec": "hevc", "Profile": "Main 10", "BitDepth": 10, "Width": 3840, "Height": 1608,
                 "RealFrameRate": 23.976, "VideoRange": "HDR", "VideoRangeType": "HDR10", "Index": 0},
                {"Type": "Audio", "Codec": "EAC3", "Channels": 6, "Language": "eng", "Index": 1},
                {"Type": "Subtitle", "Codec": "subrip", "Language": "ger", "Title": "Forced", "Index": 2},
                {"Type": "Subtitle", "Codec": "PGSSUB", "Language": "und", "Index": 3}
            ]}]}))
        .unwrap();
        let d = info.media_sources[0].describe();
        assert_eq!(
            serde_json::to_value(&d).unwrap(),
            json!({"container": "mkv", "size": 6_000_000_000u64, "bitrate": 16_000_000, "duration": 734.0,
                "picture": {"codec": "hevc", "profile": "Main 10", "bitDepth": 10, "width": 3840, "height": 1608,
                    "frameRate": 23.976, "range": "HDR10"},
                "sound": [{"language": "eng", "codec": "eac3", "channels": 6}],
                "subtitles": [{"language": "ger", "codec": "subrip", "title": "Forced"}, {"codec": "pgssub"}]})
        );
        // An old server that says little: nothing is made up, but what can be worked out.
        let little = json!({"MediaStreams": [{"Type": "Video", "Width": 0, "VideoRangeType": "Unknown"}],
            "Size": 1000, "RunTimeTicks": 80_000_000});
        let d = serde_json::from_value::<MediaSource>(little).unwrap().describe();
        assert_eq!(d.picture, Some(PictureInfo::default()));
        assert_eq!((d.bitrate, d.container), (Some(1000), None));
    }

    #[test]
    fn query_values_are_encoded() {
        assert_eq!(enc("a b&c/é"), "a%20b%26c%2F%C3%A9");
    }
}
