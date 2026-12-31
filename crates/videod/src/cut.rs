//! Cutting a video: a new `Video` made of parts of one, copied as they're coded (the
//! `mp4` crate). Where a part starts between keyframes, the pictures up to the next one are
//! coded again, if the machine can ([`crate::recode`]). It's written to the disk first, then dbd takes it as a blob.

use std::fs::File;
use std::io::{BufWriter, Read, Seek};
use std::ops::Range;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bus_client::Client;
use bus_client::service::{error, parse};
use mp4::{Movie, Part, Run};
use protocol::BusError;
use protocol::bus::code as bus_code;
use protocol::db;
use protocol::video::{
    self, Cover, CutParams, CutPart, CutPoints, CutResult, DescribeParams, MAX_COVERS, MAX_OVERLAY_BYTES,
    MAX_OVERLAYS, MAX_PARTS, MAX_SPEED, Overlay, ProbeResult, code,
};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::container::Container;
use crate::lay::Drawn;
use crate::recode::{self, Group, MakeEncoder};
use crate::source::MakeSource;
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
    fn fetched(fetched: Fetched) -> Result<Film, BusError> {
        match fetched {
            Fetched::Blob { fd, mime, .. } if mime == "video/mp4" => Film::open(File::from(fd)),
            _ => Err(error(code::NOT_CUTTABLE, "this video can't be cut: it isn't an MP4 file")),
        }
    }

    fn open(mut file: File) -> Result<Film, BusError> {
        let not = |why: &str| error(code::NOT_CUTTABLE, format!("this video can't be cut: {why}"));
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

    /// What each of `parts` is made of.
    fn plan(&self, parts: &[CutPart], drawn: &Drawn) -> Result<Vec<Vec<Piece>>, BusError> {
        let bad = |why: &str| error(bus_code::BAD_REQUEST, why);
        if parts.is_empty() || parts.len() > MAX_PARTS {
            return Err(bad("cut takes from one part to a thousand"));
        }
        let ordered = parts.iter().all(|p| p.from < p.to) && parts.windows(2).all(|w| w[0].to <= w[1].from);
        if !ordered {
            return Err(bad("parts go in order, and don't overlap"));
        }
        if !parts.iter().all(|p| (1..=MAX_SPEED).contains(&p.speed)) {
            return Err(bad("a part is from one to 64 times as fast"));
        }
        let last = self.frames;
        if parts.iter().any(|p| p.to > last) {
            return Err(bad("a part ends by the video's end"));
        }
        let fine = |c: &Cover| c.from < c.to && [c.x, c.y, c.w, c.h].iter().all(|n| n.is_finite());
        if drawn.covers.len() > MAX_COVERS || !drawn.covers.iter().all(fine) {
            return Err(bad("covers are at most two hundred boxes, each over some frames"));
        }
        let fine = |o: &Overlay| o.from < o.to && o.x.is_finite() && o.y.is_finite();
        if !drawn.overlays.iter().all(|(o, _)| fine(o)) {
            return Err(bad("overlays each go over some frames"));
        }
        let groups = self.groups();
        let plan: Vec<Vec<Piece>> = parts.iter().map(|p| self.pieces(&groups, p, drawn)).collect();
        if plan.iter().any(Vec::is_empty) { Err(bad("a part has no pictures")) } else { Ok(plan) }
    }

    /// Each keyframe's frame, and the samples from it up to the next.
    fn groups(&self) -> Vec<(u32, Range<usize>)> {
        let starts: Vec<(u32, usize)> = self.keyframes().collect();
        let end = self.movie.picture().map_or(0, |t| t.samples.len());
        let ends = starts.iter().skip(1).map(|k| k.1).chain([end]);
        starts.iter().zip(ends).map(|(&(frame, from), to)| (frame, from..to)).collect()
    }

    /// Where frame `frame` is: its group, and how many of that are shown before it. As the
    /// player has it, a group's frames follow on from its keyframe's.
    fn place(&self, groups: &[(u32, Range<usize>)], frame: u32) -> (usize, usize) {
        if frame >= self.frames {
            return (groups.len(), 0);
        }
        let g = groups.partition_point(|g| g.0 <= frame).saturating_sub(1);
        match groups.get(g) {
            Some((first, samples)) if ((frame - first) as usize) < samples.len() => {
                (g, (frame - first) as usize)
            }
            _ => (g + 1, 0),
        }
    }

    /// `part`: its pictures copied, but those that something's drawn on, or that can't be decoded
    /// without some that aren't as they were or aren't there. All of a faster one's are coded.
    fn pieces(&self, groups: &[(u32, Range<usize>)], part: &CutPart, drawn: &Drawn) -> Vec<Piece> {
        let ((g, rank), (last, most)) = (self.place(groups, part.from), self.place(groups, part.to));
        let mut out = Vec::new();
        for (i, (first, samples)) in groups.iter().enumerate().skip(g) {
            let from = if i == g { rank } else { 0 };
            let to = if i < last { samples.len() } else { most };
            if i > last || from >= to {
                break;
            }
            if part.speed > 1 {
                // One picture in so many, counted from the part's first.
                let step = part.speed as usize;
                let gone = (*first as usize + from).saturating_sub(part.from as usize);
                let from = from + gone.next_multiple_of(step) - gone;
                if from < to {
                    let goes_on = !out.is_empty();
                    let (samples, first) = (samples.clone(), *first);
                    out.push(Piece::Coded(Group { samples, keep: from..to, step, goes_on, first }));
                }
                continue;
            }
            // All from the first with something on it are coded again, to the next keyframe.
            let changed = |r: &usize| drawn.on(first + *r as u32);
            let coded = if from > 0 { from } else { (0..to).find(changed).unwrap_or(to) };
            // The start of a group can be copied, unless pictures after it are needed.
            let coded = if coded < samples.len() && !self.in_order(samples) { from } else { coded };
            if coded > from {
                let copied = samples.start..samples.start + coded;
                match out.last_mut() {
                    Some(Piece::Copied(r)) if r.end == copied.start => r.end = copied.end,
                    _ => out.push(Piece::Copied(copied)),
                }
            }
            if coded < to {
                let (samples, first) = (samples.clone(), *first);
                let group = Group { samples, keep: coded..to, step: 1, goes_on: false, first };
                out.push(Piece::Coded(group));
            }
        }
        out
    }

    /// Whether these samples are shown in the order they're decoded: no B-frames.
    fn in_order(&self, samples: &Range<usize>) -> bool {
        self.movie
            .picture()
            .is_some_and(|t| t.samples[samples.clone()].windows(2).all(|w| t.when(&w[0]) < t.when(&w[1])))
    }

    /// `plan` with what's to be coded again coded, into `made`.
    fn code(
        &self,
        plan: Vec<Vec<Piece>>,
        drawn: &Drawn,
        tools: &Tools,
        made: &mut File,
    ) -> Result<Vec<Part>, BusError> {
        let groups: Vec<Group> = plan
            .iter()
            .flatten()
            .filter_map(|p| if let Piece::Coded(g) = p { Some(g.clone()) } else { None })
            .collect();
        let coded = if groups.is_empty() {
            Vec::new()
        } else {
            if !recode::can(&tools.make_encoder, &self.movie, self.frame_rate) {
                return Err(error(
                    bus_code::BAD_REQUEST,
                    "this video is only cut at cut points, with nothing drawn on it",
                ));
            }
            let (ask, answer) = oneshot::channel();
            let _ = tools.places.send(ask);
            let _place = answer.blocking_recv().ok().flatten().ok_or_else(|| {
                error(bus_code::LIMIT_EXCEEDED, "the video decoder is in use: close a video and try again")
            })?;
            let (source, encoder) = (&tools.make_source, &tools.make_encoder);
            recode::recode(source, encoder, &self.file, &self.movie, self.frame_rate, &groups, drawn, made)
                .map_err(|e| error(code::UNREADABLE, format!("coding pictures again: {e}")))?
        };
        let mut coded = coded.into_iter();
        let part = |pieces: Vec<Piece>| Part {
            from: self.starts(&pieces[0]),
            silent: matches!(&pieces[0], Piece::Coded(g) if g.step > 1),
            runs: pieces
                .into_iter()
                .filter_map(|p| match p {
                    Piece::Copied(r) => Some(Run::Copied(r)),
                    Piece::Coded(g) if g.goes_on => None,
                    Piece::Coded(_) => Some(Run::Made(coded.next().unwrap_or_default())),
                })
                .collect(),
        };
        Ok(plan.into_iter().map(part).collect())
    }

    /// When `piece` starts, in the film.
    fn starts(&self, piece: &Piece) -> i64 {
        let Some(t) = self.movie.picture() else { return 0 };
        let (samples, rank) = match piece {
            Piece::Copied(r) => (r.start..r.start + 1, 0),
            Piece::Coded(g) => (g.samples.clone(), g.keep.start),
        };
        let mut when: Vec<i64> = samples.map(|i| t.when(&t.samples[i])).collect();
        when.sort_unstable();
        when[rank]
    }
}

/// Some of a part's pictures: a range of the film's samples, or some to code again.
#[derive(Debug, Clone, PartialEq)]
enum Piece {
    Copied(Range<usize>),
    Coded(Group),
}

/// What a cut is made with.
#[derive(Clone)]
pub struct Tools {
    pub make_source: MakeSource,
    pub make_encoder: MakeEncoder,
    pub scratch: PathBuf,
    /// Asks for a decoder's place among those at work.
    pub places: mpsc::UnboundedSender<oneshot::Sender<Option<Place>>>,
}

/// Holds a decoder's place until it's dropped.
pub type Place = Arc<()>;

/// `cut_points`: where `who`'s video can be cut.
pub async fn points(bus: &Client, who: &str, params: Value, encoder: MakeEncoder) -> Result<Value, BusError> {
    let p: DescribeParams = parse(params)?;
    let fetched = fetch(bus, who, &p.doc).await?;
    let found = blocking(move || {
        let film = Film::fetched(fetched)?;
        let mut points: Vec<u32> = film.keyframes().map(|k| k.0).collect();
        points.dedup();
        let exact = recode::can(&encoder, &film.movie, film.frame_rate);
        Ok(CutPoints { frame_rate: film.frame_rate, frames: film.frames, points, exact })
    })
    .await?;
    Ok(serde_json::to_value(found).expect("serializes"))
}

/// `cut`: a new `Video` of parts of `who`'s, made as `who`, by way of a file on the disk.
pub async fn cut(bus: &Client, who: &str, params: Value, tools: Tools) -> Result<Value, BusError> {
    let p: CutParams = parse(params)?;
    if !(who.starts_with("app:") || who.starts_with("conn:")) {
        return Err(error(bus_code::PERMISSION_DENIED, "videos are cut by apps"));
    }
    let fetched = fetch(bus, who, &p.doc).await?;
    let drawn = Drawn { covers: p.covers, overlays: pictures(bus, who, p.overlays).await? };
    let parts = p.parts;
    let mut new = blocking(move || write(Film::fetched(fetched)?, &parts, &drawn, &tools)).await?;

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

/// `overlays` with the bytes of their pictures, read as `who`.
async fn pictures(
    bus: &Client,
    who: &str,
    overlays: Vec<Overlay>,
) -> Result<Vec<(Overlay, Vec<u8>)>, BusError> {
    if overlays.len() > MAX_OVERLAYS {
        return Err(error(bus_code::BAD_REQUEST, "overlays are at most a thousand"));
    }
    let mut room = MAX_OVERLAY_BYTES;
    let mut out = Vec::with_capacity(overlays.len());
    for o in overlays {
        let params = as_who(who, json!({"hash": o.blob}));
        let mut reply = bus
            .request_with(db::SERVICE, db::method::GET_BLOB, params, Vec::new(), None)
            .await
            .map_err(from_db)?;
        let fd = reply.fds.pop().ok_or_else(|| error(code::UNREADABLE, "dbd sent no blob"))?;
        let read = blocking(move || {
            let mut bytes = Vec::new();
            let some = File::from(fd).take(room + 1).read_to_end(&mut bytes);
            some.map(|_| bytes).map_err(|e| error(code::UNREADABLE, format!("reading an overlay: {e}")))
        })
        .await?;
        room = room
            .checked_sub(read.len() as u64)
            .ok_or_else(|| error(bus_code::BAD_REQUEST, "the overlays' pictures are over 64 MB"))?;
        out.push((o, read));
    }
    Ok(out)
}

/// `parts` of the MP4 file `file` as a new one, which has no name.
pub fn cut_file(file: File, parts: &[CutPart], drawn: &Drawn, tools: &Tools) -> Result<File, BusError> {
    write(Film::open(file)?, parts, drawn, tools)
}

/// Write the new file, and leave it at its start.
fn write(mut film: Film, parts: &[CutPart], drawn: &Drawn, tools: &Tools) -> Result<File, BusError> {
    let plan = film.plan(parts, drawn)?;
    let scratch = &tools.scratch;
    let failed = |e: std::io::Error| error(code::UNREADABLE, format!("writing the new video: {e}"));
    bus_client::paths::private_dir(scratch).map_err(|e| error(code::UNREADABLE, e))?;
    // It's written here, then copied by dbd.
    let size = film.file.metadata().map_err(failed)?.len();
    if free(scratch).is_some_and(|free| free < size.saturating_mul(2).saturating_add(SPARE)) {
        return Err(error(code::NO_SPACE, "there isn't enough free space on the disk to save the video"));
    }
    let mut made = nameless(scratch).map_err(failed)?;
    let parts = film.code(plan, drawn, tools, &mut made)?;
    let out = nameless(scratch).map_err(failed)?;
    let out = mp4::join(&mut film.file, &film.movie, &mut made, &parts, BufWriter::new(out))
        .map_err(|e| error(code::UNREADABLE, e))?;
    let mut out = out.into_inner().map_err(|e| failed(e.into_error()))?;
    out.rewind().map_err(failed)?;
    Ok(out)
}

/// A new file in `dir` with no name, so that it's gone once it's closed, however that comes.
fn nameless(dir: &Path) -> std::io::Result<File> {
    // Two can be made at once, for two cuts.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = dir.join(format!("cut-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    // One left by a videod stopped just here, that had the same number.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_for_cuts_at_the_same_time_dont_get_in_each_others_way() {
        let dir = std::env::temp_dir().join(format!("videod-nameless-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| (0..200).for_each(|_| drop(nameless(&dir).unwrap())));
            }
        });
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir(&dir).unwrap();
    }
}
