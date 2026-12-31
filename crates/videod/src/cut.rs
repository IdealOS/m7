//! Cutting a video: a new `Video` made of parts of one, copied as they're coded (the
//! `mp4` crate). It's written to the disk first, then dbd takes it as a blob.

use std::fs::File;
use std::io::{BufWriter, Seek};
use std::ops::Range;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bus_client::Client;
use bus_client::service::{error, parse};
use mp4::Movie;
use protocol::BusError;
use protocol::bus::code as bus_code;
use protocol::db;
use protocol::video::{
    self, CutParams, CutPart, CutPoints, CutResult, DescribeParams, MAX_PARTS, ProbeResult, code,
};
use serde_json::{Value, json};

use crate::container::Container;
use crate::stream::Demux;
use crate::{Fetched, as_who, fetch, from_db};

/// How long dbd may take to store a video, and videod to make its poster.
const STORE: Duration = Duration::from_secs(600);
const POSTER: Duration = Duration::from_secs(30);
/// Room left on the disk once a video is cut, for everything else that needs some.
const SPARE: u64 = 256 * 1024 * 1024;

/// A video that can be cut: its file and tables, and its frames as the player counts them.
struct Film {
    file: File,
    movie: Movie,
    frame_rate: f64,
    frames: u32,
}

impl Film {
    fn open(fetched: Fetched) -> Result<Film, BusError> {
        let not = |why: &str| error(code::NOT_CUTTABLE, format!("this video can't be cut: {why}"));
        let mut file = match fetched {
            Fetched::Blob { fd, mime, .. } if mime == "video/mp4" => File::from(fd),
            _ => return Err(not("it isn't an MP4 file")),
        };
        let again = file.try_clone().map_err(|e| error(code::UNREADABLE, e.to_string()))?;
        let c = Container::open(again).map_err(|e| error(code::UNREADABLE, e))?;
        let (frame_rate, frames) = (c.frame_rate(), c.frames());
        // The two share a place in the file: the container is done with it.
        drop(c);
        let movie = Movie::read(&mut file).map_err(|e| not(&e))?;
        let picture = movie.picture().ok_or_else(|| not("it has no picture"))?;
        if picture.format.codec() != *b"avc1" {
            return Err(not("its picture isn't H.264"));
        }
        Ok(Film { file, movie, frame_rate, frames })
    }

    /// Each keyframe: the frame it is to the player, and which sample.
    fn keyframes(&self) -> impl Iterator<Item = (u32, usize)> {
        // The player goes by when a keyframe is decoded (see `container`).
        let t = self.movie.picture().into_iter();
        t.flat_map(move |t| {
            let scale = f64::from(t.format.timescale);
            let frame = move |time: u64| (time as f64 / scale * self.frame_rate).round() as u32;
            t.samples.iter().enumerate().filter(|(_, s)| s.sync).map(move |(i, s)| (frame(s.time), i))
        })
    }

    /// `parts` as ranges of the picture's samples.
    fn ranges(&self, parts: &[CutPart]) -> Result<Vec<Range<usize>>, BusError> {
        let bad = |why: &str| error(bus_code::BAD_REQUEST, why);
        if parts.is_empty() || parts.len() > MAX_PARTS {
            return Err(bad("cut takes from one part to a thousand"));
        }
        let ordered = parts.iter().all(|p| p.from < p.to) && parts.windows(2).all(|w| w[0].to <= w[1].from);
        if !ordered {
            return Err(bad("parts go in order, and don't overlap"));
        }
        let points: Vec<(u32, usize)> = self.keyframes().collect();
        let sample = |frame: u32| points.iter().find(|p| p.0 == frame).map(|p| p.1);
        let end = self.movie.picture().map_or(0, |t| t.samples.len());
        parts
            .iter()
            .map(|p| {
                let to = if p.to == self.frames { Some(end) } else { sample(p.to) };
                Some(sample(p.from)?..to?)
            })
            .collect::<Option<_>>()
            .ok_or_else(|| bad("a part starts and ends at cut points"))
    }
}

/// `cut_points`: where `who`'s video can be cut.
pub async fn points(bus: &Client, who: &str, params: Value) -> Result<Value, BusError> {
    let p: DescribeParams = parse(params)?;
    let fetched = fetch(bus, who, &p.doc).await?;
    let found = blocking(move || {
        let film = Film::open(fetched)?;
        let mut points: Vec<u32> = film.keyframes().map(|k| k.0).collect();
        points.dedup();
        Ok(CutPoints { frame_rate: film.frame_rate, frames: film.frames, points })
    })
    .await?;
    Ok(serde_json::to_value(found).expect("serializes"))
}

/// `cut`: a new `Video` of parts of `who`'s, made as `who`, by way of a file in `scratch`.
pub async fn cut(bus: &Client, who: &str, params: Value, scratch: PathBuf) -> Result<Value, BusError> {
    let p: CutParams = parse(params)?;
    if !(who.starts_with("app:") || who.starts_with("conn:")) {
        return Err(error(bus_code::PERMISSION_DENIED, "videos are cut by apps"));
    }
    let fetched = fetch(bus, who, &p.doc).await?;
    let parts = p.parts;
    let mut new = blocking(move || write(fetched, &parts, &scratch)).await?;

    // videod's own `probe` says what it is and makes its poster, if a decoder's free.
    let copy = new.try_clone().map_err(|e| error(code::UNREADABLE, e.to_string()))?;
    let probed = bus
        .request_with(video::SERVICE, video::method::PROBE, Value::Null, vec![copy.into()], Some(POSTER))
        .await
        .map_err(from_db)?;
    let found: ProbeResult =
        serde_json::from_value(probed.result).map_err(|e| error(code::UNREADABLE, e.to_string()))?;

    // Reading it for that moved where dbd would read from.
    new.rewind().map_err(|e| error(code::UNREADABLE, e.to_string()))?;
    let imported = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    let mut data = json!({
        "title": p.title,
        "type": "video/mp4",
        "video": {"$blob": store(bus, new.into()).await?},
        "frameRate": found.frame_rate,
        "source": {"from": "cut", "video": p.doc, "imported": imported},
    });
    if let (Some(w), Some(h)) = (found.width, found.height) {
        data["width"] = json!(w);
        data["height"] = json!(h);
    }
    if let Some(secs) = found.duration {
        data["duration"] = json!(secs);
    }
    if let Some(poster) = probed.fds.into_iter().next().filter(|_| found.poster) {
        data["poster"] = json!({"$blob": store(bus, poster).await?});
    }
    let params = as_who(who, json!({"type": "Video", "data": data}));
    let made = bus.request(db::SERVICE, db::method::CREATE, params).await.map_err(from_db)?;
    let made: db::Doc = serde_json::from_value(made).map_err(|e| error(code::UNREADABLE, e.to_string()))?;
    Ok(serde_json::to_value(CutResult { doc: made.id }).expect("serializes"))
}

/// Write the new file, and leave it at its start.
fn write(fetched: Fetched, parts: &[CutPart], scratch: &Path) -> Result<File, BusError> {
    let mut film = Film::open(fetched)?;
    let ranges = film.ranges(parts)?;
    let failed = |e: std::io::Error| error(code::UNREADABLE, format!("writing the new video: {e}"));
    bus_client::paths::private_dir(scratch).map_err(|e| error(code::UNREADABLE, e))?;
    // It's written here, then copied by dbd.
    let size = film.file.metadata().map_err(failed)?.len();
    if free(scratch).is_some_and(|free| free < size.saturating_mul(2).saturating_add(SPARE)) {
        return Err(error(code::NO_SPACE, "there isn't enough free space on the disk to save the video"));
    }
    let out = nameless(scratch).map_err(failed)?;
    let out = mp4::cut(&mut film.file, &film.movie, &ranges, BufWriter::new(out))
        .map_err(|e| error(code::UNREADABLE, e))?;
    let mut out = out.into_inner().map_err(|e| failed(e.into_error()))?;
    out.rewind().map_err(failed)?;
    Ok(out)
}

/// A new file in `dir` with no name, so that it's gone once it's closed, however that comes.
fn nameless(dir: &Path) -> std::io::Result<File> {
    let path = dir.join(format!("cut-{}", std::process::id()));
    // One left by a videod stopped just here.
    let _ = std::fs::remove_file(&path);
    let file = File::options().read(true).write(true).create_new(true).open(&path)?;
    std::fs::remove_file(&path)?;
    Ok(file)
}

/// How many bytes of `dir`'s disk are free.
fn free(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: a zeroed statvfs for the call to fill, and a path that ends in a zero.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    if unsafe { libc::statvfs(path.as_ptr(), &mut st) } != 0 {
        return None;
    }
    #[allow(clippy::unnecessary_cast)] // their sizes differ from system to system
    Some(st.f_bavail as u64 * st.f_frsize as u64)
}

/// Give `fd` to dbd as a blob: its hash.
async fn store(bus: &Client, fd: OwnedFd) -> Result<String, BusError> {
    let reply = bus
        .request_with(db::SERVICE, db::method::PUT_BLOB, Value::Null, vec![fd], Some(STORE))
        .await
        .map_err(from_db)?;
    let info: db::BlobInfo =
        serde_json::from_value(reply.result).map_err(|e| error(code::UNREADABLE, e.to_string()))?;
    Ok(info.hash)
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, BusError> + Send + 'static,
) -> Result<T, BusError> {
    tokio::task::spawn_blocking(f).await.unwrap_or_else(|e| Err(error(code::UNREADABLE, e.to_string())))
}
