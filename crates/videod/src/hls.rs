//! A film a server converts as it's played, as HTTP Live Streaming ([`Hls`]):
//! a Jellyfin server making H.264 of one the decoder here can't play.
//!
//! The server's playlist lists the whole film as segments a few seconds long
//! before any is made. Asking for one has the server convert from there, so
//! playing is asking for each in turn, and a seek is asking for another. Every
//! segment starts with a keyframe.
//!
//! A thread of its own fetches the next few segments ahead of the player. The
//! ones around the player are kept, so a seek close by asks for nothing.
//!
//! A segment's pictures say when they're shown on a clock that starts anywhere.
//! The playlist says when in the film a segment starts, so the first one read
//! gives how far apart the two are. That holds from then on, unless the server
//! started over with another clock, which shows as a jump.
//!
//! The addresses carry the server's token: they're never logged.

use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::container::frame_rate;
use crate::stream::{Demux, Times};
use crate::ts;

/// Segments fetched ahead of the one playing.
const AHEAD: usize = 3;
/// Segments kept behind the one playing.
const BEHIND: usize = 1;
/// The most a playlist or a segment may be, in bytes.
const MAX_PLAYLIST: u64 = 8 * 1024 * 1024;
const MAX_SEGMENT: u64 = 64 * 1024 * 1024;
/// How long the server may take to answer: it answers a segment's request once
/// it has converted it, and one far into a 4K film takes it a while to reach.
const PATIENCE: Duration = Duration::from_secs(60);
/// Tries at a segment before giving up.
const TRIES: u32 = 4;
/// A segment this far, in seconds, from where the clock puts it is on another clock.
const JUMP: f64 = 0.5;

/// Reads an address: its bytes, no more than the most given.
pub type Get = Arc<dyn Fn(&str, u64) -> Result<Vec<u8>, String> + Send + Sync>;

/// A segment as the playlist lists it.
#[derive(Debug, Clone, PartialEq)]
struct Entry {
    url: String,
    /// When it starts, in seconds into the film, and how long it is.
    start: f64,
    length: f64,
}

/// What the player and the fetching thread share.
#[derive(Default)]
struct State {
    /// The segment the player is at: it and the next few are wanted.
    at: usize,
    held: BTreeMap<usize, Result<Arc<ts::Segment>, String>>,
    /// The one being asked for, and which thread is to ask: a seek away from it
    /// starts another, as the server answers only once it has converted it.
    asking: Option<usize>,
    thread: u64,
    closed: bool,
}

type Shared = Arc<(Mutex<State>, Condvar)>;

/// A film a server converts, read as it's played.
pub struct Hls {
    entries: Arc<Vec<Entry>>,
    get: Get,
    shared: Shared,
    waiting: httpfile::Waiting,
    frame_rate: f64,
    frames: u32,
    times: Arc<Times>,
    /// The segment being given out, and the next of its pictures.
    segment: Arc<ts::Segment>,
    index: usize,
    next: usize,
    /// The film's start, on the pictures' clock.
    origin: i64,
    sound_start: Option<f64>,
}

impl Hls {
    /// Read the playlist at `url`, and the film from about `start` seconds in.
    pub fn open(url: &str, start: f64, waiting: httpfile::Waiting) -> Result<Hls, String> {
        Hls::open_with(url, start, waiting, Arc::new(|url, most| httpfile::get(url, most, PATIENCE)))
    }

    /// As [`Hls::open`], reading addresses with `get`.
    pub fn open_with(url: &str, start: f64, waiting: httpfile::Waiting, get: Get) -> Result<Hls, String> {
        let entries = Arc::new(playlist(url, &get)?);
        let end = entries.last().map_or(0.0, |e| e.start + e.length);
        let index = entry_at(&entries, start);
        let shared: Shared = Arc::new((Mutex::new(State { at: index, ..State::default() }), Condvar::new()));
        // Made before the first segment is read, so that failing to stops the thread.
        let mut hls = Hls {
            entries,
            get,
            shared,
            waiting,
            frame_rate: 0.0,
            frames: 0,
            times: Arc::default(),
            segment: Arc::default(),
            index,
            next: 0,
            origin: 0,
            sound_start: None,
        };
        hls.start_fetching(0)?;
        hls.segment = hls.wait_for(index)?;
        let first = first_shown(&hls.segment).ok_or("the server's stream has no pictures")?;
        let secs: Vec<f64> =
            hls.segment.pictures.iter().map(|p| ts::since(p.pts, first) as f64 / ts::CLOCK).collect();
        hls.frame_rate = frame_rate(&secs)
            .filter(|r| (1.0..=120.0).contains(r))
            .ok_or("the converted film's frame rate can't be told")?;
        hls.frames = (end * hls.frame_rate).round().max(1.0) as u32;
        hls.origin = hls.origin_by(index, first);
        // Known only from the film's start; a stream started later has its sound from there.
        if index == 0 {
            let from_start = |t| ts::since(t, hls.origin) as f64 / ts::CLOCK;
            hls.sound_start = hls.segment.sound.map(|t| from_start(t).max(0.0));
        }
        log::debug!("videod: a converted film of {} segments, from segment {index}", hls.entries.len());
        Ok(hls)
    }

    /// Where its sound starts, in seconds, if it was opened at the start.
    pub fn sound_start(&self) -> Option<f64> {
        self.sound_start
    }

    /// The film's start on the pictures' clock, as segment `index`, whose first
    /// picture shown is at `first`, says. The server cuts at the first picture at
    /// or after a segment's nominal start, so that's where the picture is.
    fn origin_by(&self, index: usize, first: i64) -> i64 {
        let start = (self.entries[index].start * self.frame_rate - 0.05).ceil() / self.frame_rate;
        first - (start * ts::CLOCK).round() as i64
    }

    fn secs(&self, pts: i64) -> f64 {
        (ts::since(pts, self.origin) as f64 / ts::CLOCK).max(0.0)
    }

    fn frame_at(&self, secs: f64) -> u32 {
        (secs * self.frame_rate).round().max(0.0) as u32
    }

    /// Start the thread numbered `thread` fetching.
    fn start_fetching(&self, thread: u64) -> Result<(), String> {
        let (shared, entries, get) = (self.shared.clone(), self.entries.clone(), self.get.clone());
        let started = std::thread::Builder::new()
            .name("hls".into())
            .spawn(move || fetch(&shared, thread, &entries, &get));
        started.map(|_| ()).map_err(|e| e.to_string())
    }

    /// Segment `index`, once it's here; the ones after it are fetched next.
    fn wait_for(&self, index: usize) -> Result<Arc<ts::Segment>, String> {
        let (lock, cv) = &*self.shared;
        let mut s = lock.lock().expect("hls state");
        s.at = index;
        // One that failed before is worth another try now it's asked for again.
        if matches!(s.held.get(&index), Some(Err(_))) {
            s.held.remove(&index);
        }
        if !s.held.contains_key(&index) && s.asking.is_some_and(|a| a != index) {
            s.thread += 1;
            s.asking = None;
            self.start_fetching(s.thread)?;
        }
        cv.notify_all();
        let began = Instant::now();
        let mut told = false;
        let found = loop {
            if let Some(found) = s.held.get(&index) {
                break found.clone();
            }
            if !told && began.elapsed() >= httpfile::WAIT_TOLD {
                told = true;
                self.waiting.tell(true);
            }
            s = cv.wait_timeout(s, httpfile::WAIT_TOLD).expect("hls state").0;
        };
        drop(s);
        if told {
            self.waiting.tell(false);
        }
        found
    }

    /// Give out segment `index` from here on, from its first picture.
    fn enter(&mut self, index: usize) -> Result<(), String> {
        self.segment = self.wait_for(index)?;
        self.index = index;
        self.next = 0;
        if let Some(first) = first_shown(&self.segment) {
            let off = ts::since(first, self.origin) as f64 / ts::CLOCK - self.entries[index].start;
            if off.abs() > JUMP {
                log::info!("videod: the server's stream jumped {off:.2} s at segment {index}: followed");
                self.origin = self.origin_by(index, first);
            }
        }
        Ok(())
    }
}

impl Drop for Hls {
    fn drop(&mut self) {
        self.shared.0.lock().expect("hls state").closed = true;
        self.shared.1.notify_all();
    }
}

impl Demux for Hls {
    fn frames(&self) -> u32 {
        self.frames
    }

    fn frame_rate(&self) -> f64 {
        self.frame_rate
    }

    fn times(&self) -> Option<Arc<Times>> {
        Some(self.times.clone())
    }

    fn next_unit(&mut self) -> Result<Option<Vec<u8>>, String> {
        while self.next >= self.segment.pictures.len() {
            if self.index + 1 >= self.entries.len() {
                return Ok(None);
            }
            self.enter(self.index + 1)?;
        }
        let p = &self.segment.pictures[self.next];
        self.times.push(self.secs(p.pts));
        self.next += 1;
        Ok(Some(p.data.clone()))
    }

    fn seek(&mut self, frame: u32) -> Result<u32, String> {
        let frame = frame.min(self.frames.saturating_sub(1));
        self.times.clear();
        // The segment after may start a picture later than the list says.
        let index = entry_at(&self.entries, f64::from(frame) / self.frame_rate);
        self.enter(index)?;
        let at = |p: &ts::Picture| self.frame_at(self.secs(p.pts));
        if index > 0 && self.segment.pictures.first().is_some_and(|p| at(p) > frame) {
            self.enter(index - 1)?;
        }
        let at = |p: &ts::Picture| self.frame_at(self.secs(p.pts));
        let pictures = &self.segment.pictures;
        let key = pictures.iter().rposition(|p| p.key && at(p) <= frame);
        let key = key.or_else(|| pictures.iter().position(|p| p.key));
        let key = key.ok_or("a part of the server's stream has no keyframe")?;
        let landed = at(&pictures[key]);
        self.next = key;
        Ok(landed)
    }
}

/// The time of a segment's first picture shown.
fn first_shown(s: &ts::Segment) -> Option<i64> {
    s.pictures.iter().map(|p| p.pts).min_by(|&a, &b| ts::since(a, b).cmp(&0))
}

/// The segment playing at `secs`.
fn entry_at(entries: &[Entry], secs: f64) -> usize {
    entries.partition_point(|e| e.start <= secs).saturating_sub(1)
}

/// Keep the segments from the player's on fetched, until the player's gone or
/// another thread than this one, `thread`, is to.
fn fetch(shared: &Shared, thread: u64, entries: &[Entry], get: &Get) {
    let (lock, cv) = &**shared;
    loop {
        let index = {
            let mut s = lock.lock().expect("hls state");
            loop {
                if s.closed || s.thread != thread {
                    return;
                }
                let at = s.at;
                s.held.retain(|&i, _| i + BEHIND >= at && i <= at + AHEAD);
                let wanted = (at..entries.len().min(at + AHEAD + 1)).find(|i| !s.held.contains_key(i));
                // Past one that failed there's no point: the player stops there.
                let failed = s.held.range(at..).any(|(_, r)| r.is_err());
                if let Some(i) = wanted.filter(|_| !failed) {
                    s.asking = Some(i);
                    break i;
                }
                s = cv.wait(s).expect("hls state");
            }
        };
        let got = segment(&entries[index], get, || {
            let s = lock.lock().expect("hls state");
            s.closed || s.thread != thread || index < s.at || index > s.at + AHEAD
        });
        let mut s = lock.lock().expect("hls state");
        if s.thread != thread {
            return;
        }
        s.asking = None;
        if let Some(got) = got {
            s.held.insert(index, got.map(Arc::new));
            cv.notify_all();
        }
    }
}

/// Fetch and read a segment, a few times if need be; `None` if it's no longer `wanted`.
fn segment(e: &Entry, get: &Get, unwanted: impl Fn() -> bool) -> Option<Result<ts::Segment, String>> {
    let began = Instant::now();
    for n in 1.. {
        match get(&e.url, MAX_SEGMENT).and_then(|data| ts::read(&data)) {
            Ok(s) => {
                let ms = began.elapsed().as_millis();
                log::debug!("videod: the segment at {:.1} s came in {ms} ms", e.start);
                return Some(Ok(s));
            }
            Err(why) if n >= TRIES => return Some(Err(why)),
            Err(why) => log::info!("videod: trying a segment again ({n}): {why}"),
        }
        if unwanted() {
            return None;
        }
        std::thread::sleep(Duration::from_millis(300 * u64::from(n)));
    }
    None
}

/// The film's segments, from the playlist at `url`, or the first one it lists.
fn playlist(url: &str, get: &Get) -> Result<Vec<Entry>, String> {
    let read = |url: &str| {
        let text = String::from_utf8(get(url, MAX_PLAYLIST)?).map_err(|_| "an odd playlist".to_owned())?;
        if text.trim_start_matches('\u{feff}').starts_with("#EXTM3U") {
            Ok(text)
        } else {
            Err("the server's answer isn't a playlist".to_owned())
        }
    };
    let text = read(url)?;
    let Some(variant) = variant(&text) else { return entries(&text, url) };
    let url = joined(url, variant)?;
    entries(&read(&url)?, &url)
}

/// The address of the first stream a playlist of playlists lists; `None` if it
/// isn't one.
fn variant(text: &str) -> Option<&str> {
    let mut lines = text.lines().map(str::trim).skip_while(|l| !l.starts_with("#EXT-X-STREAM-INF"));
    lines.find(|l| !l.is_empty() && !l.starts_with('#'))
}

/// A playlist's segments, their addresses relative to `base`.
fn entries(text: &str, base: &str) -> Result<Vec<Entry>, String> {
    let (mut out, mut start, mut length) = (Vec::new(), 0.0, None);
    let mut whole = false;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(l) = line.strip_prefix("#EXTINF:") {
            let secs = l.split(',').next().and_then(|n| n.trim().parse::<f64>().ok());
            length = Some(secs.filter(|s| s.is_finite() && *s >= 0.0).ok_or("a segment of odd length")?);
        } else if line.starts_with("#EXT-X-MAP") || line.starts_with("#EXT-X-KEY") {
            return Err("the server's stream is of a kind that can't be read here".into());
        } else if line.starts_with("#EXT-X-ENDLIST") {
            whole = true;
        } else if !line.starts_with('#') {
            let length = length.take().ok_or("a segment without a length")?;
            out.push(Entry { url: joined(base, line)?, start, length });
            start += length;
        }
    }
    if !whole {
        return Err("the server listed only part of the film".into());
    }
    if out.is_empty() {
        return Err("the server listed no segments".into());
    }
    Ok(out)
}

/// `address` as `base` links to it. Only the same server's: the addresses carry its token.
fn joined(base: &str, address: &str) -> Result<String, String> {
    let host = base.find("://").map(|i| i + 3).ok_or("an odd address")?;
    let origin = &base[..base[host..].find(['/', '?']).map_or(base.len(), |i| host + i)];
    if address.contains("://") || address.starts_with("//") {
        let same = address.strip_prefix(origin).is_some_and(|r| r.starts_with('/'));
        return if same { Ok(address.into()) } else { Err("the stream is on another server".into()) };
    }
    if address.starts_with('/') {
        return Ok(format!("{origin}{address}"));
    }
    let path = base.split('?').next().unwrap_or(base);
    let dir = path.rfind('/').filter(|&i| i >= host).map_or(path, |i| &path[..i]);
    Ok(format!("{dir}/{address}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "http://tv:8096/videos/1/master.m3u8?api_key=k";

    /// Serves `testdata/hls` behind a playlist of playlists, noting what's asked for.
    fn server(
        asked: Arc<Mutex<Vec<String>>>,
        fail: impl Fn(&str, usize) -> bool + Send + Sync + 'static,
    ) -> Get {
        Arc::new(move |url, _| {
            let path = url.split('?').next().unwrap();
            let name = path.rsplit('/').next().unwrap().to_owned();
            let times = {
                let mut asked = asked.lock().unwrap();
                asked.push(name.clone());
                asked.iter().filter(|n| **n == name).count()
            };
            if fail(&name, times) {
                return Err("no".into());
            }
            if name == "master.m3u8" {
                return Ok(b"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\nmain.m3u8?api_key=k\n".into());
            }
            let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/hls");
            std::fs::read(dir.join(name)).map_err(|e| e.to_string())
        })
    }

    fn open(start: f64) -> (Hls, Arc<Mutex<Vec<String>>>) {
        let asked = Arc::default();
        let get = server(Arc::clone(&asked), |_, _| false);
        (Hls::open_with(BASE, start, httpfile::Waiting::default(), get).unwrap(), asked)
    }

    /// The times of the pictures left, in the order they're shown.
    fn rest(h: &mut Hls) -> Vec<f64> {
        let mut n = 0;
        while h.next_unit().unwrap().is_some() {
            n += 1;
        }
        let t: Vec<f64> = std::iter::from_fn(|| h.times.pop()).collect();
        assert_eq!(t.len(), n);
        t
    }

    #[test]
    fn a_converted_film_plays_through_its_segments_in_time() {
        let (mut h, _) = open(0.0);
        assert_eq!((h.frames(), h.frame_rate()), (120, 30.0));
        assert!(h.sound_start().is_some_and(|s| s < 0.1), "{:?}", h.sound_start());
        let t = rest(&mut h);
        assert_eq!(t.len(), 120);
        for (i, t) in t.iter().enumerate() {
            assert!((t - i as f64 / 30.0).abs() < 0.001, "picture {i} at {t}");
        }
        assert!(h.next_unit().unwrap().is_none(), "still the end");
    }

    #[test]
    fn a_seek_lands_on_its_segments_keyframe() {
        let (mut h, _) = open(0.0);
        for (to, at, left) in [(75, 60, 60), (10, 0, 120), (90, 90, 30), (89, 60, 60), (999, 90, 30)] {
            assert_eq!(h.seek(to).unwrap(), at, "seek to {to}");
            let t = rest(&mut h);
            assert_eq!(t.len(), left, "seek to {to}");
            assert!((t[0] - f64::from(at) / 30.0).abs() < 0.001, "seek to {to}: from {}", t[0]);
        }
    }

    #[test]
    fn opened_partway_it_asks_for_nothing_before() {
        let (mut h, asked) = open(2.5);
        assert_eq!(h.sound_start(), None);
        // The seek a player makes to where it was left off is to what's here already.
        assert_eq!(h.seek(75).unwrap(), 60);
        let t = rest(&mut h);
        assert_eq!((t.len(), (t[0] * 30.0).round()), (60, 60.0));
        assert_eq!(*asked.lock().unwrap(), ["master.m3u8", "main.m3u8", "2.ts", "3.ts"]);
    }

    #[test]
    fn a_seek_doesnt_wait_for_the_segment_being_asked_for() {
        let slow = Duration::from_millis(1500);
        let plain = server(Arc::default(), |_, _| false);
        let get: Get = Arc::new(move |url, most| {
            if url.contains("/1.ts") {
                std::thread::sleep(slow);
            }
            plain(url, most)
        });
        let mut h = Hls::open_with(BASE, 0.0, httpfile::Waiting::default(), get).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        let t = Instant::now();
        assert_eq!(h.seek(95).unwrap(), 90);
        assert!(t.elapsed() < slow / 2, "{:?}", t.elapsed());
        assert_eq!(rest(&mut h).len(), 30);
    }

    #[test]
    fn a_segment_that_fails_is_tried_again_then_says_why() {
        let once = server(Arc::default(), |name, times| name == "1.ts" && times == 1);
        let mut h = Hls::open_with(BASE, 0.0, httpfile::Waiting::default(), once).unwrap();
        assert_eq!(rest(&mut h).len(), 120);
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let never = server(asked.clone(), |name, _| name == "1.ts");
        let mut h = Hls::open_with(BASE, 0.0, httpfile::Waiting::default(), never).unwrap();
        let e = loop {
            match h.next_unit() {
                Ok(u) => assert!(u.is_some()),
                Err(e) => break e,
            }
        };
        assert_eq!(e, "no");
        assert_eq!(asked.lock().unwrap().iter().filter(|n| *n == "1.ts").count(), TRIES as usize);
    }

    #[test]
    fn playlists_that_cant_be_played_are_refused() {
        let ok = "#EXTM3U\n#EXTINF:6.0,\na.ts\n#EXTINF:2.5,\n/b.ts?x=1\n#EXT-X-ENDLIST\n";
        let e = entries(ok, "http://tv/v/1/main.m3u8?k=a/b").unwrap();
        assert_eq!((e[0].url.as_str(), e[1].url.as_str()), ("http://tv/v/1/a.ts", "http://tv/b.ts?x=1"));
        assert_eq!((e[1].start, e[1].length), (6.0, 2.5));
        assert_eq!([0.0, 5.9, 6.0, 99.0].map(|t| entry_at(&e, t)), [0, 0, 1, 1]);
        for bad in [
            "#EXTM3U\n#EXTINF:6,\na.ts\n",
            "#EXTM3U\n#EXT-X-ENDLIST\n",
            "#EXTM3U\na.ts\n#EXT-X-ENDLIST\n",
            "#EXTM3U\n#EXTINF:NaN,\na.ts\n#EXT-X-ENDLIST\n",
            "#EXTM3U\n#EXT-X-MAP:URI=\"i.mp4\"\n#EXTINF:6,\na.m4s\n#EXT-X-ENDLIST\n",
            "#EXTM3U\n#EXTINF:6,\nhttp://elsewhere/a.ts\n#EXT-X-ENDLIST\n",
            "#EXTM3U\n#EXTINF:6,\nhttp://tv.elsewhere/a.ts\n#EXT-X-ENDLIST\n",
        ] {
            assert!(entries(bad, "http://tv/v/main.m3u8").is_err(), "{bad}");
        }
    }
}
