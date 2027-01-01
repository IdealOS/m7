//! videod with dbd on a real broker, the decoder a stand-in that writes each
//! frame's number into it (`videod::source::fake`): open a Video, attach to it as
//! the compositor would, play it, and check which frames come in which buffers;
//! then what's refused.

mod common;

use std::fs::File;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use bus_client::{CallError, Client, Incoming, Stream};
use busd::testing::TestBus;
use protocol::bus::code::{BAD_REQUEST, LIMIT_EXCEEDED, PERMISSION_DENIED};
use protocol::surface::{DRM_FORMAT_NV12, SurfacePart};
use protocol::video::{Decodes, ProbeResult, SERVICE, VideoEvent, code};
use serde_json::{Value, json};
use videod::source::fake;

struct Setup {
    dir: PathBuf,
    bus: TestBus,
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Setup {
    /// A broker, a stand-in permd granting nothing, dbd, and videod decoding with `config`.
    async fn start(name: &str, config: videod::Config) -> Setup {
        let dir = std::env::temp_dir().join(format!("videod-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::AllowAll)).await;
        let perm = bus.system().await;
        perm.claim(protocol::perm::SERVICE).await.unwrap();
        let mut requests = perm.take_requests().unwrap();
        tokio::spawn(async move {
            while let Some(Incoming::Request { id, .. }) = requests.next().await {
                let table = serde_json::to_value(protocol::perm::GrantsResult::default()).unwrap();
                let _ = perm.respond(id, Ok(table)).await;
            }
        });
        let db_bus = bus.system().await;
        db_bus.claim(protocol::db::SERVICE).await.unwrap();
        let db = dir.join("test.db");
        tokio::spawn(dbd::serve(db_bus, db::Store::open(&db).unwrap(), dbd::Config::beside(&db)));
        bus.system().await.request(protocol::db::SERVICE, "schemas", Value::Null).await.unwrap();
        let video_bus = bus.system().await;
        video_bus.claim(SERVICE).await.unwrap();
        tokio::spawn(videod::serve(video_bus, config));
        Setup { dir, bus }
    }

    /// A Video of `frames` frames, a keyframe every 10, made by a system tool: its id.
    async fn video(&self, frames: usize, frame_rate: f64) -> String {
        let nal = |header: u8| vec![0, 0, 0, 1, header, 0x88];
        let data: Vec<u8> = (0..frames).flat_map(|i| nal(if i % 10 == 0 { 0x65 } else { 0x41 })).collect();
        let path = self.dir.join(format!("stream-{frames}"));
        std::fs::write(&path, data).unwrap();
        self.video_of(&path, json!({"type": "video/h264", "frameRate": frame_rate})).await
    }

    /// A stand-in jellyfind, whose every ticket is for the film at `url`.
    async fn film_at(&self, url: String) {
        let jf = self.bus.system().await;
        jf.claim(protocol::jellyfin::SERVICE).await.unwrap();
        let mut requests = jf.take_requests().unwrap();
        tokio::spawn(async move {
            while let Some(Incoming::Request { id, .. }) = requests.next().await {
                let r = protocol::jellyfin::RedeemResult { url: url.clone(), sound: None, live: None };
                let _ = jf.respond(id, Ok(serde_json::to_value(r).unwrap())).await;
            }
        });
    }

    /// A Video of the file at `path`, with `data` besides: its id.
    async fn video_of(&self, path: &std::path::Path, mut data: Value) -> String {
        let tool = self.bus.system().await;
        let fd = OwnedFd::from(File::open(path).unwrap());
        let blob =
            tool.request_with(protocol::db::SERVICE, "put_blob", Value::Null, vec![fd], None).await.unwrap();
        let hash = blob.result["hash"].as_str().unwrap();
        data["video"] = json!({"$blob": hash});
        data["title"] = json!("Clip");
        let doc = tool
            .request(protocol::db::SERVICE, "create", json!({"type": "Video", "data": data}))
            .await
            .unwrap();
        doc["id"].as_str().unwrap().to_owned()
    }
}

fn config(make_source: videod::source::MakeSource) -> videod::Config {
    // Nothing codes pictures but where a test says.
    let make_encoder: videod::recode::MakeEncoder = Arc::new(|_| Err("no encoder".into()));
    videod::Config {
        make_source,
        make_encoder,
        scratch: std::env::temp_dir().join("videod-test-scratch"),
        ..videod::Config::device()
    }
}

fn faked() -> videod::Config {
    config(fake::make(4))
}

/// A machine that codes video as a Pi does: the encoder reads the decoder's buffers.
fn as_a_pi() -> videod::Config {
    videod::Config { make_encoder: videod::recode::fake::make(), ..faked() }
}

/// And as a PC: pictures come in tiles, and the encoder wants them in memory.
fn as_a_pc() -> videod::Config {
    videod::Config { make_encoder: videod::recode::fake::make_for_memory(), ..config(fake::make_tiled(4)) }
}

async fn wait<T>(what: &str, f: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), f).await.unwrap_or_else(|_| panic!("no {what} in 10 s"))
}

async fn event(open: &mut Stream) -> VideoEvent {
    let part = wait("event", open.next()).await.expect("the stream is open").expect("a part");
    serde_json::from_value(part).unwrap()
}

async fn refused(mut s: Stream) -> CallError {
    wait("refusal", s.next()).await.expect("an answer").unwrap_err()
}

/// A video's surface, attached as the compositor does: its buffers, once sent.
struct Surface {
    stream: Stream,
    buffers: Vec<OwnedFd>,
}

impl Surface {
    async fn attach(c: &Client, id: &str) -> Surface {
        let params = json!({"id": id, "width": 320, "height": 180, "dmabuf": true});
        Surface { stream: c.request_stream(SERVICE, "attach", params).await.unwrap(), buffers: Vec::new() }
    }

    /// The next frame: (buffer, seq, the frame number in it).
    async fn frame(&mut self) -> (u32, u64, u8) {
        loop {
            let (part, fds) =
                wait("frame", self.stream.next_with_fds()).await.expect("attached").expect("a part");
            match serde_json::from_value(part).unwrap() {
                SurfacePart::Buffers { width, height, stride, count, dmabuf } => {
                    let l = dmabuf.expect("dma-bufs");
                    assert_eq!((l.fourcc, l.chroma_offset), (DRM_FORMAT_NV12, fake::WIDTH * fake::HEIGHT));
                    assert_eq!((width, height, stride, count), (fake::WIDTH, fake::HEIGHT, fake::WIDTH, 4));
                    assert_eq!(fds.len(), 4);
                    self.buffers = fds;
                }
                SurfacePart::Frame { buffer, seq } => {
                    return (buffer, seq, fake::frame_in(&self.buffers[buffer as usize]));
                }
                SurfacePart::Clipboard { .. } => panic!("a video copies nothing"),
            }
        }
    }

    async fn ended(&mut self) -> bool {
        matches!(wait("the end", self.stream.next()).await, None | Some(Ok(Value::Null)))
    }
}

async fn release(c: &Client, id: &str, (buffer, seq, _): (u32, u64, u8)) {
    c.request(SERVICE, "release", json!({"id": id, "buffer": buffer, "seq": seq})).await.unwrap();
}

#[tokio::test]
async fn a_video_plays_into_its_surface_frame_by_frame() {
    let s = Setup::start("plays", faked()).await;
    let doc = s.video(25, 100.0).await;
    let tool = s.bus.system().await;
    let mut open = tool.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap();
    let VideoEvent::Opened { id, width, height, frame_rate, frames } = event(&mut open).await else {
        panic!("not opened")
    };
    assert_eq!((width, height, frame_rate, frames), (fake::WIDTH, fake::HEIGHT, 100.0, 25));

    // Paused on the first frame; attaching shows it.
    let mut surface = Surface::attach(&tool, &id).await;
    let first = surface.frame().await;
    assert_eq!(first.2, 0);

    // Play: frames in order to the last, each buffer given back as the compositor
    // would. (A frame the player was late for is skipped, as on a busy machine.)
    release(&tool, &id, first).await;
    tool.request(SERVICE, "play", json!({"id": id})).await.unwrap();
    let mut seen = vec![0];
    while seen.last() != Some(&24) {
        let f = surface.frame().await;
        assert!(f.2 > *seen.last().unwrap(), "in order: {seen:?} then {}", f.2);
        seen.push(f.2);
        release(&tool, &id, f).await;
    }
    // Positions on the way, then the end, and where it stopped.
    let mut told = Vec::new();
    loop {
        match event(&mut open).await {
            VideoEvent::Position { frame, playing } => told.push((frame, playing)),
            VideoEvent::Ended => break,
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(told.first(), Some(&(0, false)), "the first frame, paused: {told:?}");
    assert_eq!(told.get(1), Some(&(0, true)), "then playing: {told:?}");
    assert_eq!(event(&mut open).await, VideoEvent::Position { frame: 24, playing: false });

    // A seek shows the keyframe before; attaching again shows the frame showing,
    // and ends the first attachment.
    tool.request(SERVICE, "seek", json!({"id": id, "frame": 14})).await.unwrap();
    let at = surface.frame().await;
    assert_eq!(at.2, 10);
    assert_eq!(event(&mut open).await, VideoEvent::Position { frame: 10, playing: false }, "where it landed");
    let mut again = Surface::attach(&tool, &id).await;
    assert!(surface.ended().await);
    assert_eq!(again.frame().await.2, 10);

    // Closing the video ends its surface.
    drop(open);
    assert!(again.ended().await);
}

#[tokio::test]
async fn an_mp4_says_its_own_rate_and_length_and_seeks_to_keyframes() {
    let s = Setup::start("mp4", faked()).await;
    let clip = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/clip.mp4");
    // The file's own rate wins over what the Video says.
    let doc = s.video_of(&clip, json!({"type": "video/mp4", "frameRate": 60})).await;
    let tool = s.bus.system().await;
    let mut open = tool.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap();
    let VideoEvent::Opened { id, frame_rate, frames, .. } = event(&mut open).await else {
        panic!("not opened")
    };
    assert_eq!((frame_rate, frames), (30.0, 30));
    let mut surface = Surface::attach(&tool, &id).await;
    let first = surface.frame().await;
    assert_eq!(first.2, 0);
    release(&tool, &id, first).await;
    tool.request(SERVICE, "seek", json!({"id": id, "frame": 25})).await.unwrap();
    assert_eq!(surface.frame().await.2, 20, "the keyframe before");

    // The container is told from its bytes, so a mislabelled one still plays, but
    // a raw stream isn't a container.
    let doc = s.video_of(&clip, json!({"type": "video/x-matroska"})).await;
    let mut mkv = tool.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap();
    assert!(matches!(event(&mut mkv).await, VideoEvent::Opened { frames: 30, .. }));
    drop((open, mkv, surface));
    let raw = s.dir.join("raw.h264");
    std::fs::write(&raw, [0, 0, 0, 1, 0x65, 0x88]).unwrap();
    let doc = s.video_of(&raw, json!({"type": "video/mp4"})).await;
    let e = refused(tool.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap()).await;
    assert!(format!("{e:?}").contains("not a container"), "{e:?}");
}

#[tokio::test]
async fn a_server_held_up_on_the_network_is_told_as_buffering_while_seeking() {
    let s = Setup::start("buffering", faked()).await;
    // Its frames from the 101st come late: the seek below is to those.
    let (film, late) = common::film_with_a_gap(true);
    s.film_at(common::serve_with(film, Some(late.clone())).0).await;
    let tool = s.bus.system().await;
    let mut open = tool.request_stream(SERVICE, "open", json!({"ticket": "t1"})).await.unwrap();
    let VideoEvent::Opened { id, .. } = event(&mut open).await else { panic!("not opened") };
    let mut surface = Surface::attach(&tool, &id).await;
    let first = surface.frame().await;
    release(&tool, &id, first).await;
    assert_eq!(event(&mut open).await, VideoEvent::Position { frame: 0, playing: false });

    tool.request(SERVICE, "seek", json!({"id": id, "frame": 105})).await.unwrap();
    assert_eq!(event(&mut open).await, VideoEvent::Buffering { buffering: true }, "waiting on the server");
    late.here.store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(event(&mut open).await, VideoEvent::Buffering { buffering: false }, "then not");
    assert_eq!(
        event(&mut open).await,
        VideoEvent::Position { frame: 100, playing: false },
        "where it landed"
    );
    assert_eq!(surface.frame().await.2, 100);
}

#[tokio::test]
async fn a_servers_film_is_downloaded_once_for_its_picture_and_its_sound() {
    use std::io::Read;
    let s = Setup::start("once", faked()).await;
    let (film, _) = common::film_with_a_gap(false);
    let (url, asked) = common::serve_with(film.clone(), None);
    s.film_at(url).await;
    // A stand-in audiod, given a way to read the film but not where it is.
    let audio = s.bus.system().await;
    audio.claim(protocol::audio::SERVICE).await.unwrap();
    let mut requests = audio.take_requests().unwrap();
    let tool = s.bus.system().await;
    let mut open = tool.request_stream(SERVICE, "open", json!({"ticket": "t1"})).await.unwrap();
    let Some(Incoming::Request { method, params, mut fds, .. }) = wait("sound", requests.next()).await else {
        panic!("no request")
    };
    assert_eq!((method.as_str(), params), ("sound", json!({"served": true})));
    let sound = fds.pop().expect("a socket");
    let reading = tokio::task::spawn_blocking(move || {
        let mut read = Vec::new();
        let served = httpfile::Served::open(sound).unwrap();
        served.file().read_to_end(&mut read).unwrap();
        (served, read)
    });
    assert!(matches!(event(&mut open).await, VideoEvent::Opened { .. }));
    let (served, read) = wait("the film", reading).await.unwrap();
    assert!(read == film);
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1, "one request for both");
    // Closed, there's no more to read.
    drop(open);
    let closed = tokio::task::spawn_blocking(move || {
        while served.file().read(&mut [0; 10]).is_ok() {
            std::thread::sleep(Duration::from_millis(10));
        }
    });
    wait("the film's end", closed).await.unwrap();
}

/// A web server of the files in `testdata/hls`: its address.
fn hls_server() -> String {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            std::thread::spawn(move || {
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok);
                let first = lines.next().unwrap_or_default();
                for line in lines {
                    if line.is_empty() {
                        break;
                    }
                }
                let path = first.split_whitespace().nth(1).unwrap_or("/");
                let name = path.split('?').next().unwrap().trim_start_matches('/');
                let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/hls");
                let (status, body) = match std::fs::read(dir.join(name)) {
                    Ok(body) => ("200 OK", body),
                    Err(_) => ("404 Not Found", Vec::new()),
                };
                let length = body.len();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(&body);
            });
        }
    });
    address
}

#[tokio::test]
async fn a_film_the_server_converts_opens_where_its_to_play_from_and_seeks() {
    let s = Setup::start("converted", faked()).await;
    let url = format!("{}/main.m3u8?api_key=k", hls_server());
    let jf = s.bus.system().await;
    jf.claim(protocol::jellyfin::SERVICE).await.unwrap();
    let mut requests = jf.take_requests().unwrap();
    tokio::spawn(async move {
        while let Some(Incoming::Request { id, .. }) = requests.next().await {
            let live = Some(protocol::jellyfin::Live { start: 2.0, sound: false });
            let r = protocol::jellyfin::RedeemResult { url: url.clone(), sound: None, live };
            let _ = jf.respond(id, Ok(serde_json::to_value(r).unwrap())).await;
        }
    });
    let tool = s.bus.system().await;
    let mut open = tool.request_stream(SERVICE, "open", json!({"ticket": "t1"})).await.unwrap();
    let VideoEvent::Opened { id, frame_rate, frames, .. } = event(&mut open).await else {
        panic!("not opened")
    };
    assert_eq!((frame_rate, frames), (30.0, 120), "the whole film's");
    let mut surface = Surface::attach(&tool, &id).await;
    let first = surface.frame().await;
    release(&tool, &id, first).await;
    assert_eq!(event(&mut open).await, VideoEvent::Position { frame: 60, playing: false }, "two seconds in");
    tool.request(SERVICE, "seek", json!({"id": id, "frame": 40})).await.unwrap();
    assert_eq!(surface.frame().await.2, 30, "the keyframe before");
}

#[tokio::test]
async fn only_its_app_shows_or_steers_a_video_and_only_videos_play() {
    let s = Setup::start("apps", faked()).await;
    let doc = s.video(5, 30.0).await;
    // dbd decides: the app was granted nothing, and didn't make the video.
    let app = s.bus.app("org.example.videos").await;
    let e = refused(app.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap()).await;
    assert_eq!(e.code(), PERMISSION_DENIED, "{e:?}");

    let tool = s.bus.system().await;
    let mut open = tool.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap();
    let VideoEvent::Opened { id, .. } = event(&mut open).await else { panic!() };
    // Another app can't steer it or show it.
    let e = app.request(SERVICE, "play", json!({"id": id})).await.unwrap_err();
    assert_eq!(e.code(), PERMISSION_DENIED);
    let params = json!({"id": id, "width": 10, "height": 10, "dmabuf": true});
    let e = refused(app.request_stream(SERVICE, "attach", params).await.unwrap()).await;
    assert_eq!(e.code(), PERMISSION_DENIED);
    // A compositor that can't show dma-bufs is told so.
    let params = json!({"id": id, "width": 10, "height": 10});
    let e = refused(tool.request_stream(SERVICE, "attach", params).await.unwrap()).await;
    assert_eq!(e.code(), "unavailable");

    // A Document isn't a Video; a second video at once is fine, a third isn't.
    let not = tool
        .request(protocol::db::SERVICE, "create", json!({"type": "Note", "data": {"title": "x"}}))
        .await
        .unwrap();
    let e = refused(tool.request_stream(SERVICE, "open", json!({"doc": not["id"]})).await.unwrap()).await;
    assert_eq!(e.code(), BAD_REQUEST);
    let mut second = tool.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap();
    event(&mut second).await;
    let e = refused(tool.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap()).await;
    assert_eq!(e.code(), LIMIT_EXCEEDED);
}

#[tokio::test]
async fn without_a_decoder_open_says_so() {
    let none: videod::source::MakeSource = Arc::new(|_| Err("no decoder here".into()));
    let s = Setup::start("none", config(none)).await;
    let doc = s.video(5, 30.0).await;
    let tool = s.bus.system().await;
    let e = refused(tool.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap()).await;
    assert_eq!(e.code(), code::NO_DECODER);
    // Its place is free again.
    for _ in 0..2 {
        let e = refused(tool.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap()).await;
        assert_eq!(e.code(), code::NO_DECODER);
    }
}

#[tokio::test]
async fn a_videos_file_is_described_without_a_decoder_and_only_to_who_may_read_it() {
    let none = config(Arc::new(|_| Err("none".into())));
    let s = Setup::start("describe", none).await;
    let clip = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/clip.mkv");
    let doc = s.video_of(&clip, json!({"type": "video/x-matroska"})).await;
    let tool = s.bus.system().await;
    let i = tool.request(SERVICE, "describe", json!({"doc": doc})).await.unwrap();
    assert_eq!((&i["container"], &i["size"]), (&json!("mkv"), &json!(8944)));
    assert_eq!((&i["picture"]["codec"], &i["picture"]["height"]), (&json!("h264"), &json!(32)));
    assert_eq!((&i["sound"][0]["codec"], &i["sound"][0]["channels"]), (&json!("aac"), &json!(1)));
    let raw = s.video(20, 25.0).await;
    let i = tool.request(SERVICE, "describe", json!({"doc": raw})).await.unwrap();
    assert_eq!(i["picture"], json!({"codec": "h264", "frameRate": 25.0}));
    // As an app with no right to Videos, dbd refuses.
    let e = tool.request(SERVICE, "describe", json!({"doc": doc, "as": "org.example.nosy"})).await;
    assert!(matches!(e, Err(CallError::Bus(e)) if e.code == PERMISSION_DENIED));
}

#[tokio::test]
async fn importd_probes_a_file_for_its_facts_and_a_poster_and_apps_may_not() {
    let s = Setup::start("probe", faked()).await;
    let clip = || {
        OwnedFd::from(File::open(Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/clip.mkv")).unwrap())
    };
    let importd = s.bus.system().await;
    let reply =
        wait("probe", importd.request_with(SERVICE, "probe", Value::Null, vec![clip()], None)).await.unwrap();
    let found: ProbeResult = serde_json::from_value(reply.result).unwrap();
    assert_eq!((found.width, found.height, found.frame_rate), (Some(64), Some(32), 30.0));
    assert!(found.sound && found.poster, "{found:?}");
    assert!(found.duration.is_some_and(|d| (1.0..1.1).contains(&d)), "{found:?}");
    let mut jpeg = Vec::new();
    std::io::Read::read_to_end(&mut File::from(reply.fds.into_iter().next().unwrap()), &mut jpeg).unwrap();
    assert!(jpeg.starts_with(&[0xff, 0xd8]), "a JPEG poster");

    let no_file = importd.request(SERVICE, "probe", Value::Null).await.unwrap_err();
    assert!(matches!(no_file, CallError::Bus(e) if e.code == BAD_REQUEST));
    let junk = OwnedFd::from(File::open("/dev/null").unwrap());
    let junk = importd.request_with(SERVICE, "probe", Value::Null, vec![junk], None).await.unwrap_err();
    assert!(matches!(junk, CallError::Bus(e) if e.code == code::UNREADABLE));
    let app = s.bus.app("org.example.videos").await;
    let refused = app.request_with(SERVICE, "probe", Value::Null, vec![clip()], None).await.unwrap_err();
    assert!(matches!(refused, CallError::Bus(e) if e.code == PERMISSION_DENIED));

    // Without a decoder: the facts, no poster.
    let s = Setup::start("probe-none", config(Arc::new(|_| Err("none".into())))).await;
    let reply =
        s.bus.system().await.request_with(SERVICE, "probe", Value::Null, vec![clip()], None).await.unwrap();
    let found: ProbeResult = serde_json::from_value(reply.result).unwrap();
    assert!(!found.poster && reply.fds.is_empty() && found.frames >= 30, "{found:?}");
}

#[tokio::test]
async fn parts_of_a_video_make_a_new_one() {
    let s = Setup::start("cut", faked()).await;
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let doc = s.video_of(&testdata.join("clip-long.mp4"), json!({"type": "video/mp4"})).await;
    let tool = s.bus.system().await;
    let p = tool.request(SERVICE, "cut_points", json!({"doc": doc})).await.unwrap();
    let every: Vec<u32> = (0..12).map(|i| i * 10).collect();
    assert_eq!(p, json!({"frame_rate": 30.0, "frames": 120, "points": every, "exact": false}));

    let cut = |parts: Value| json!({"doc": doc, "title": "Shorter", "parts": parts});
    let parts = json!([{"from": 10, "to": 40}, {"from": 100, "to": 120}]);
    let made = wait("cut", tool.request(SERVICE, "cut", cut(parts.clone()))).await.unwrap();
    let made = made["doc"].as_str().unwrap();
    assert_ne!(made, doc);
    let new = tool.request(protocol::db::SERVICE, "get", json!({"id": made})).await.unwrap();
    let d = &new["data"];
    assert_eq!((&d["title"], &d["type"]), (&json!("Shorter"), &json!("video/mp4")));
    assert_eq!((&d["width"], &d["height"], &d["frameRate"]), (&json!(128), &json!(72), &json!(30.0)));
    assert!((d["duration"].as_f64().unwrap() - 50.0 / 30.0).abs() < 0.001, "{d}");
    assert!(d["poster"]["$blob"].is_string());
    // It opens as any other does, and can be cut again: its keyframes are where they were.
    let p = tool.request(SERVICE, "cut_points", json!({"doc": made})).await.unwrap();
    assert_eq!(p, json!({"frame_rate": 30.0, "frames": 50, "points": [0, 10, 20, 30, 40], "exact": false}));
    let mut open = tool.request_stream(SERVICE, "open", json!({"doc": made})).await.unwrap();
    assert!(matches!(event(&mut open).await, VideoEvent::Opened { frames: 50, .. }));

    // Only between cut points, in order, and apart.
    for parts in [
        json!([]),
        json!([{"from": 5, "to": 20}]),
        json!([{"from": 20, "to": 10}]),
        json!([{"from": 0, "to": 30}, {"from": 20, "to": 40}]),
    ] {
        let e = tool.request(SERVICE, "cut", cut(parts)).await.unwrap_err();
        assert!(matches!(e, CallError::Bus(e) if e.code == BAD_REQUEST));
    }
    // As an app with no right to read Videos, or to make one.
    let mut nosy = cut(parts);
    nosy["as"] = json!("org.example.nosy");
    let e = tool.request(SERVICE, "cut", nosy).await.unwrap_err();
    assert!(matches!(e, CallError::Bus(e) if e.code == PERMISSION_DENIED));
    // What isn't H.264 in an MP4 file can't be.
    for (film, mime) in [("clip.mkv", "video/x-matroska"), ("h265.mp4", "video/mp4")] {
        let doc = s.video_of(&testdata.join(film), json!({"type": mime})).await;
        let e = tool.request(SERVICE, "cut_points", json!({"doc": doc})).await.unwrap_err();
        assert!(matches!(e, CallError::Bus(e) if e.code == code::NOT_CUTTABLE), "{film}");
    }
}

#[tokio::test]
async fn it_says_what_the_decoder_takes() {
    let config = videod::Config { decodes: || Decodes::PI_4, ..faked() };
    let s = Setup::start("decodes", config).await;
    let said = s.bus.system().await.request(SERVICE, "decodes", json!(null)).await.unwrap();
    assert_eq!(said["h264"], json!({"width": 1920, "height": 1088, "ten_bit": false, "large_rate": 31.0}));
    assert_eq!(serde_json::from_value::<Decodes>(said).unwrap(), Decodes::PI_4);
}

#[tokio::test]
async fn with_an_encoder_a_video_is_cut_at_any_frame() {
    cut_at_any_frame("cut-exact", as_a_pi()).await;
}

#[tokio::test]
async fn and_where_pictures_come_in_tiles() {
    cut_at_any_frame("cut-tiles", as_a_pc()).await;
}

async fn cut_at_any_frame(name: &str, config: videod::Config) {
    let s = Setup::start(name, config).await;
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let tool = s.bus.system().await;
    // Keyframes every 10 and no B-frames; then with them, and one keyframe.
    for (film, parts, frames, keyframes) in [
        // 7, 8 and 9 coded again, then 10 to 34 as they are; and 52 to 54, within a group.
        ("clip-long.mp4", json!([{"from": 7, "to": 35}, {"from": 52, "to": 55}]), 31, vec![0, 3, 13, 23, 28]),
        ("clip.mp4", json!([{"from": 3, "to": 9}]), 6, vec![0]),
    ] {
        let doc = s.video_of(&testdata.join(film), json!({"type": "video/mp4"})).await;
        let p = tool.request(SERVICE, "cut_points", json!({"doc": doc})).await.unwrap();
        assert_eq!(p["exact"], true);
        let cut = json!({"doc": doc, "title": "Shorter", "parts": parts});
        let made = wait("cut", tool.request(SERVICE, "cut", cut)).await.unwrap();
        let p = tool.request(SERVICE, "cut_points", json!({"doc": made["doc"]})).await.unwrap();
        assert_eq!((&p["frames"], &p["points"]), (&json!(frames), &json!(keyframes)), "{film}");
    }

    // It needs a decoder: not while two videos are open.
    let doc = s.video_of(&testdata.join("clip-long.mp4"), json!({"type": "video/mp4"})).await;
    let mut open = Vec::new();
    for _ in 0..2 {
        let mut o = tool.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap();
        assert!(matches!(event(&mut o).await, VideoEvent::Opened { .. }));
        open.push(o);
    }
    let cut = |from: u32| json!({"doc": doc, "title": "Shorter", "parts": [{"from": from, "to": 20}]});
    let e = tool.request(SERVICE, "cut", cut(5)).await.unwrap_err();
    assert!(matches!(e, CallError::Bus(e) if e.code == LIMIT_EXCEEDED));
    wait("cut", tool.request(SERVICE, "cut", cut(10))).await.unwrap();
}

#[tokio::test]
async fn whats_covered_isnt_in_the_new_video() {
    covered("cover", as_a_pi()).await;
}

#[tokio::test]
async fn nor_where_pictures_come_in_tiles() {
    covered("cover-tiles", as_a_pc()).await;
}

async fn covered(name: &str, config: videod::Config) {
    let s = Setup::start(name, config).await;
    let film = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/clip-long.mp4");
    let doc = s.video_of(&film, json!({"type": "video/mp4"})).await;
    let tool = s.bus.system().await;
    let cut = |covers: Value| json!({"doc": doc, "title": "Hidden", "parts": [{"from": 0, "to": 60}], "covers": covers});
    let cover = json!({"from": 14, "to": 22, "x": 0, "y": 0, "w": 0.5, "h": 0.5, "kind": "fill"});
    let made = wait("cut", tool.request(SERVICE, "cut", cut(json!([cover])))).await.unwrap();
    let made = made["doc"].as_str().unwrap();
    // Copied up to 14, coded to the keyframe at 20 and from there to the one at 30.
    let p = tool.request(SERVICE, "cut_points", json!({"doc": made})).await.unwrap();
    assert_eq!(p["points"], json!([0, 10, 14, 20, 30, 40, 50]));

    let new = tool.request(protocol::db::SERVICE, "get", json!({"id": made})).await.unwrap();
    let blob = json!({"hash": new["data"]["video"]["$blob"]});
    let blob = tool.request_with(protocol::db::SERVICE, "get_blob", blob, vec![], None).await.unwrap();
    let mut file = File::from(blob.fds.into_iter().next().unwrap());
    let movie = mp4::Movie::read(&mut file).unwrap();
    let mut film = File::open(&film).unwrap();
    let was = mp4::Movie::read(&mut film).unwrap();
    let bytes = |file: &File, movie: &mp4::Movie, i: usize| {
        let s = movie.picture().unwrap().samples[i];
        let mut b = vec![0; s.size as usize];
        std::os::unix::fs::FileExt::read_exact_at(file, &mut b, s.at).unwrap();
        b
    };
    for i in (0..14).chain(31..40) {
        assert_eq!(bytes(&file, &movie, i), bytes(&film, &was, i), "picture {i} is copied");
    }
    // The stand-ins number the pictures they're given from 10, the group's first, and a
    // coded one ends with its first byte: a cover's grey, where there's one.
    for i in 14..30 {
        let b = bytes(&file, &movie, i);
        let is = if i < 22 { 0x20 } else { i as u8 - 10 };
        assert_eq!(b[b.len() - 2..], [is, 0x80], "picture {i}");
    }

    for broken in [json!({"from": 5, "to": 5}), json!({"w": null})] {
        let mut c = cover.clone();
        c.as_object_mut().unwrap().extend(broken.as_object().unwrap().clone());
        let e = tool.request(SERVICE, "cut", cut(json!([c]))).await.unwrap_err();
        assert!(matches!(e, CallError::Bus(e) if e.code == BAD_REQUEST));
    }
}

#[tokio::test]
async fn a_picture_is_laid_over_the_frames_its_for() {
    let config = as_a_pi();
    let s = Setup::start("lay", config).await;
    let film = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/clip-long.mp4");
    let doc = s.video_of(&film, json!({"type": "video/mp4"})).await;
    let tool = s.bus.system().await;
    let mut png = Vec::new();
    let mut e = png::Encoder::new(&mut png, 4, 4);
    e.set_color(png::ColorType::Rgba);
    e.write_header().unwrap().write_image_data(&[255; 4 * 16]).unwrap();
    let path = std::env::temp_dir().join(format!("videod-lay-{}.png", std::process::id()));
    std::fs::write(&path, png).unwrap();
    let fd = OwnedFd::from(File::open(&path).unwrap());
    std::fs::remove_file(&path).unwrap();
    let put =
        tool.request_with(protocol::db::SERVICE, "put_blob", Value::Null, vec![fd], None).await.unwrap();
    let overlay = json!({"from": 14, "to": 22, "x": 0, "y": 0, "blob": put.result["hash"]});
    let cut =
        |o: Value| json!({"doc": doc, "title": "Words", "parts": [{"from": 0, "to": 60}], "overlays": [o]});
    let made = wait("cut", tool.request(SERVICE, "cut", cut(overlay.clone()))).await.unwrap();

    let made = tool.request(protocol::db::SERVICE, "get", json!({"id": made["doc"]})).await.unwrap();
    let blob = json!({"hash": made["data"]["video"]["$blob"]});
    let blob = tool.request_with(protocol::db::SERVICE, "get_blob", blob, vec![], None).await.unwrap();
    let mut file = File::from(blob.fds.into_iter().next().unwrap());
    let movie = mp4::Movie::read(&mut file).unwrap();
    // As with covers: a coded picture ends with its first byte, white where it's laid.
    for (i, s) in movie.picture().unwrap().samples.iter().enumerate().take(30).skip(14) {
        let mut b = vec![0; s.size as usize];
        std::os::unix::fs::FileExt::read_exact_at(&file, &mut b, s.at).unwrap();
        let is = if i < 22 { 235 } else { i as u8 - 10 };
        assert_eq!(b[b.len() - 2..], [is, 0x80], "picture {i}");
    }

    let mut none = overlay.clone();
    none["blob"] = json!("0".repeat(64));
    let mut never = overlay;
    never["to"] = json!(14);
    for broken in [none, never] {
        assert!(tool.request(SERVICE, "cut", cut(broken)).await.is_err());
    }
}

#[tokio::test]
async fn cards_go_between_the_parts() {
    let config = as_a_pi();
    let s = Setup::start("cards", config).await;
    let film = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/clip-long.mp4");
    let doc = s.video_of(&film, json!({"type": "video/mp4"})).await;
    let tool = s.bus.system().await;
    let mut png = Vec::new();
    let mut e = png::Encoder::new(&mut png, 4, 4);
    e.set_color(png::ColorType::Rgba);
    e.write_header().unwrap().write_image_data(&[255; 4 * 16]).unwrap();
    let path = std::env::temp_dir().join(format!("videod-card-{}.png", std::process::id()));
    std::fs::write(&path, png).unwrap();
    let fd = OwnedFd::from(File::open(&path).unwrap());
    std::fs::remove_file(&path).unwrap();
    let put =
        tool.request_with(protocol::db::SERVICE, "put_blob", Value::Null, vec![fd], None).await.unwrap();
    let card =
        |before: u32, frames: u32| json!({"before": before, "frames": frames, "blob": put.result["hash"]});
    // Both parts are only copied: the cards are all there is to code.
    let parts = json!([{"from": 0, "to": 10}, {"from": 20, "to": 60}]);
    let cut = |cards: Value| json!({"doc": doc, "title": "Titled", "parts": parts, "cards": cards});
    let mut fades = card(0, 6);
    fades["fade_in"] = json!(2);
    fades["fade_out"] = json!(3);
    let cards = json!([card(2, 4), fades, card(1, 2), card(1, 3)]);
    let made = wait("cut", tool.request(SERVICE, "cut", cut(cards))).await.unwrap();

    let p = tool.request(SERVICE, "cut_points", json!({"doc": made["doc"]})).await.unwrap();
    assert_eq!(p["frames"], 6 + 10 + 2 + 3 + 40 + 4);
    let points: Vec<u64> = p["points"].as_array().unwrap().iter().filter_map(Value::as_u64).collect();
    for start in [0, 6, 16, 18, 21, 61] {
        assert!(points.contains(&start), "a keyframe at {start}: {points:?}");
    }
    let made = tool.request(protocol::db::SERVICE, "get", json!({"id": made["doc"]})).await.unwrap();
    let blob = json!({"hash": made["data"]["video"]["$blob"]});
    let blob = tool.request_with(protocol::db::SERVICE, "get_blob", blob, vec![], None).await.unwrap();
    let mut file = File::from(blob.fds.into_iter().next().unwrap());
    let movie = mp4::Movie::read(&mut file).unwrap();
    let t = movie.picture().unwrap();
    assert!(t.samples.iter().all(|s| s.ticks == t.samples[0].ticks), "the rate's as it was");
    // The PNG's in the middle: the corner the stand-in encoder keeps is black.
    let shown = |s: &mp4::Sample| {
        let mut b = vec![0; s.size as usize];
        std::os::unix::fs::FileExt::read_exact_at(&file, &mut b, s.at).unwrap();
        b[b.len() - 2]
    };
    assert!(t.samples[..6].iter().all(|s| shown(s) == 16));

    let mut long = card(0, 4);
    long["fade_in"] = json!(5);
    for broken in [card(3, 5), card(0, 0), long] {
        let e = tool.request(SERVICE, "cut", cut(json!([broken]))).await;
        assert!(matches!(e, Err(CallError::Bus(e)) if e.code == BAD_REQUEST));
    }
}

#[tokio::test]
async fn a_part_fades_from_black_and_to_it() {
    let config = as_a_pi();
    let s = Setup::start("fade", config).await;
    let film = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/clip-long.mp4");
    let doc = s.video_of(&film, json!({"type": "video/mp4"})).await;
    let tool = s.bus.system().await;
    let cut = |part: Value| json!({"doc": doc, "title": "Faded", "parts": [part]});
    let part = json!({"from": 0, "to": 60, "fade_in": 4, "fade_out": 5});
    let made = wait("cut", tool.request(SERVICE, "cut", cut(part))).await.unwrap();

    let made = tool.request(protocol::db::SERVICE, "get", json!({"id": made["doc"]})).await.unwrap();
    let blob = json!({"hash": made["data"]["video"]["$blob"]});
    let blob = tool.request_with(protocol::db::SERVICE, "get_blob", blob, vec![], None).await.unwrap();
    let mut file = File::from(blob.fds.into_iter().next().unwrap());
    let movie = mp4::Movie::read(&mut file).unwrap();
    let t = movie.picture().unwrap();
    assert_eq!(t.samples.len(), 60);
    let shown = |i: usize| {
        let s = &t.samples[i];
        let mut b = vec![0; s.size as usize];
        std::os::unix::fs::FileExt::read_exact_at(&file, &mut b, s.at).unwrap();
        b[b.len() - 2]
    };
    // As the stand-in decoder has them: each a shade lighter, from those of the last group
    // on after the first's ten. 16 is black.
    let dim = |v: f32, level: f32| (16.0 + (v - 16.0) * level).round() as u8;
    let first: Vec<u8> = (0..6).map(shown).collect();
    assert_eq!(first, [16, dim(1., 0.25), dim(2., 0.5), dim(3., 0.75), 4, 5]);
    let last: Vec<u8> = (55..60).map(shown).collect();
    assert_eq!(last, [dim(15., 0.8), 16, dim(17., 0.4), dim(18., 0.2), 16]);

    for broken in [
        json!({"from": 0, "to": 8, "fade_in": 9}),
        json!({"from": 0, "to": 8, "speed": 2, "fade_in": 3, "fade_out": 2}),
    ] {
        let e = tool.request(SERVICE, "cut", cut(broken)).await;
        assert!(matches!(e, Err(CallError::Bus(e)) if e.code == BAD_REQUEST));
    }
}

#[tokio::test]
async fn a_part_made_faster_has_one_picture_in_so_many() {
    let config = as_a_pi();
    let s = Setup::start("speed", config).await;
    let film = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/clip-long.mp4");
    let doc = s.video_of(&film, json!({"type": "video/mp4"})).await;
    let tool = s.bus.system().await;
    let cut = |parts: Value| json!({"doc": doc, "title": "Quick", "parts": parts});
    let parts = json!([{"from": 0, "to": 10}, {"from": 13, "to": 40, "speed": 4}, {"from": 40, "to": 60}]);
    let made = wait("cut", tool.request(SERVICE, "cut", cut(parts))).await.unwrap();
    // 13, 17, 21 and so on to 37: seven pictures, with one keyframe.
    let p = tool.request(SERVICE, "cut_points", json!({"doc": made["doc"]})).await.unwrap();
    assert_eq!((&p["points"], &p["frames"]), (&json!([0, 10, 17, 27]), &json!(37)));

    let made = tool.request(protocol::db::SERVICE, "get", json!({"id": made["doc"]})).await.unwrap();
    let blob = json!({"hash": made["data"]["video"]["$blob"]});
    let blob = tool.request_with(protocol::db::SERVICE, "get_blob", blob, vec![], None).await.unwrap();
    let mut file = File::from(blob.fds.into_iter().next().unwrap());
    let movie = mp4::Movie::read(&mut file).unwrap();
    let t = movie.picture().unwrap();
    // The stand-in decoder numbers the pictures it's given, the first of them frame 10.
    let shown = |s: &mp4::Sample| {
        let mut b = vec![0; s.size as usize];
        std::os::unix::fs::FileExt::read_exact_at(&file, &mut b, s.at).unwrap();
        b[b.len() - 2]
    };
    let quick: Vec<u8> = t.samples[10..17].iter().map(shown).collect();
    assert_eq!(quick, [3, 7, 11, 15, 19, 23, 27]);
    assert!(t.samples.iter().all(|s| s.ticks == t.samples[0].ticks), "the rate's as it was");

    for speed in [0, 65] {
        let e = tool.request(SERVICE, "cut", cut(json!([{"from": 0, "to": 9, "speed": speed}]))).await;
        assert!(matches!(e, Err(CallError::Bus(e)) if e.code == BAD_REQUEST));
    }
}
