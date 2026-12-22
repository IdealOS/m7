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
    Origin::Http { url, waiting: httpfile::Waiting::default() }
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
    let e = Container::open_from(http(url)).err().unwrap();
    assert!(!e.contains("secret"), "{e}");
}

#[test]
fn it_says_how_much_of_a_servers_film_is_here() {
    let url = common::serve(std::fs::read(testdata("clip.mp4")).unwrap());
    let film = Container::open_from(Origin::Http { url, waiting: httpfile::Waiting::default() }).unwrap();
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
    let path = testdata("clip.mkv");
    let mut disk = Container::open(File::open(&path).unwrap()).unwrap();
    let quiet = Duration::from_millis(1200);
    let url = common::serve_with(std::fs::read(&path).unwrap(), Some(quiet));
    let waiting = httpfile::Waiting::default();
    let (tx, told) = std::sync::mpsc::channel();
    waiting.on_change(move |w| _ = tx.send((w, Instant::now())));
    let mut c = Container::open_from(Origin::Http { url, waiting }).unwrap();
    assert!(told.try_recv().is_err(), "the first connection was quick");
    // A seek after the end opens it again, and that connection goes quiet a while.
    let t = Instant::now();
    let (a, b) = (units(&mut disk), units(&mut c));
    assert!(a == b, "the same units after the wait");
    let told: Vec<_> = told.try_iter().collect();
    assert_eq!(told.iter().map(|&(w, _)| w).collect::<Vec<_>>(), [true, false], "{told:?}");
    assert!(told[0].1 - t >= httpfile::WAIT_TOLD && told[0].1 - t < quiet, "told once it had waited a while");
    assert!(told[1].1 - t >= quiet, "and that it went on when bytes came");
}
