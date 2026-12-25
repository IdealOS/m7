//! A container read over HTTP, from a small loopback server that takes Range
//! requests, gives the same frames as the file read from disk.

mod common;

use std::fs::File;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::serve;

use videod::container::{Container, Origin};
use videod::stream::Demux;

fn testdata(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata").join(name)
}

/// A container read over HTTP from `url`.
fn http(url: String) -> Origin {
    Origin::Http(httpfile::HttpFile::open(&url).unwrap())
}

/// Every access unit, from the start and again from a seek.
fn units(c: &mut Container) -> (Vec<Vec<u8>>, u32, Vec<Vec<u8>>) {
    let mut all = Vec::new();
    while let Some(u) = c.next_unit().unwrap() {
        all.push(u);
    }
    let at = c.seek(c.frames() / 2).unwrap();
    let mut after = Vec::new();
    while let Some(u) = c.next_unit().unwrap() {
        after.push(u);
    }
    (all, at, after)
}

#[test]
fn a_video_over_http_is_the_same_as_from_disk() {
    for name in ["clip.mp4", "clip.mkv"] {
        let path = testdata(name);
        let mut disk = Container::open(File::open(&path).unwrap()).unwrap();
        let mut http = Container::open_from(http(serve(std::fs::read(&path).unwrap()))).unwrap();
        assert_eq!(http.frames(), disk.frames(), "{name}");
        assert_eq!(http.frame_rate(), disk.frame_rate(), "{name}");
        assert_eq!(http.size(), disk.size(), "{name}");
        let (a, b) = (units(&mut disk), units(&mut http));
        assert!(!a.0.is_empty());
        assert!(a == b, "{name}: the same units, and the same after a seek");
    }
}

#[test]
fn a_server_that_isnt_there_says_so_without_its_key() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/Videos/1/stream?api_key=secret", listener.local_addr().unwrap());
    drop(listener);
    let e = httpfile::HttpFile::open(&url).err().unwrap();
    assert!(!e.contains("secret"), "{e}");
}

#[test]
fn it_says_how_much_of_a_servers_film_is_here() {
    let url = common::serve(std::fs::read(testdata("clip.mp4")).unwrap());
    let film = Container::open_from(http(url)).unwrap();
    let ahead = film.ahead().expect("it's from a server");
    // It's a small file: soon the rest of it.
    let t = Instant::now();
    while ahead().unwrap() < 1.0 {
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", ahead());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(Container::open(File::open(testdata("clip.mp4")).unwrap()).unwrap().ahead().is_none());
}

#[test]
fn a_films_late_sound_is_noticed() {
    let film = Container::open(File::open(testdata("late-sound.mkv")).unwrap()).unwrap();
    assert!(film.has_sound());
    let start = film.sound_start().expect("read past on opening");
    assert!((start - 0.479).abs() < 0.002, "{start}");
}

#[test]
fn reads_held_up_on_the_network_are_told_then_go_on() {
    let mut disk = Container::open(File::open(testdata("clip-long.mp4")).unwrap()).unwrap();
    // Its frames from the 101st come late.
    let (film, late) = common::film_with_a_gap(true);
    let (url, requests) = common::serve_with(film, Some(late.clone()));
    let waiting = httpfile::Waiting::default();
    let (tx, told) = std::sync::mpsc::channel();
    waiting.on_change(move |w| _ = tx.send((w, Instant::now())));
    let film = httpfile::HttpFile::open(&url).unwrap().watched_by(waiting.clone());
    let mut c = Container::open_from(Origin::Http(film)).unwrap();
    assert!(told.try_recv().is_err(), "what's needed to open it was quick");
    let quiet = Duration::from_millis(600);
    let t = Instant::now();
    std::thread::spawn(move || {
        std::thread::sleep(quiet);
        late.here.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    let (a, b) = (units(&mut disk), units(&mut c));
    assert!(a == b, "the same units after the wait");
    let told: Vec<_> = told.try_iter().collect();
    assert_eq!(told.iter().map(|&(w, _)| w).collect::<Vec<_>>(), [true, false], "{told:?}");
    assert!(told[0].1 - t >= httpfile::WAIT_TOLD && told[0].1 < told[1].1, "told once it had waited a while");
    assert!(told[1].1 - t >= quiet, "and that it went on when bytes came");
    // Played again after its end, it's not downloaded again. Its frames don't need the
    // rest of the gap, which is read ahead from the start: that has to be here first.
    c.seek(0).unwrap();
    assert!(c.next_unit().unwrap().is_some());
    let t = Instant::now();
    while waiting.ahead() != Some(1.0) {
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", waiting.ahead());
        std::thread::sleep(Duration::from_millis(5));
    }
    let asked = requests.load(std::sync::atomic::Ordering::SeqCst);
    c.seek(0).unwrap();
    assert!(units(&mut c) == b, "the same units again");
    assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst), asked);
}
