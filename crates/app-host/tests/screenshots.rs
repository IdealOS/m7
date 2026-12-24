//! Screenshots through the real broker and the compositor's bus bridge, with a
//! backend that reads back a screen of noise: they're written while the frame
//! loop goes on, and answered in turn, each once its file is whole.

use std::io::Read;
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use bus_client::{CallError, Client};
use busd::testing::TestBus;
use compositor::bus;
use compositor::desktop::Desktop;
use compositor::headless::Image;
use serde_json::{Value, json};

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A screen of noise: its PNG is far more than a pipe holds.
fn noise() -> Image {
    let mut n = 1u32;
    let pixels = std::iter::repeat_with(|| {
        n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (n >> 24) as u8
    });
    Image { width: 400, height: 200, pixels: pixels.take(400 * 200 * 4).collect() }
}

/// What the frame loop has done so far.
#[derive(Default)]
struct Done {
    turns: AtomicU64,
    /// Screenshots read back.
    shots: AtomicU64,
}

/// Wait until `count` is `n` or more, however slow the machine.
async fn reaches(count: &AtomicU64, n: u64, what: &str) {
    let all = async {
        while count.load(Ordering::Relaxed) < n {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(15), all).await.unwrap_or_else(|_| panic!("{what}"));
}

/// A desktop on a bus of its own. Its frame loop ends when the last is let go.
async fn desktop(name: &str) -> (Dir, TestBus, Arc<Done>, Arc<()>) {
    let dir = Dir(std::env::temp_dir().join(format!("ah-shots-{name}-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let socket = dir.0.join("bus.sock");
    let test_bus = TestBus::start(&socket, Box::new(busd::policy::Grants::new())).await;
    let connect = move || bus::connect_with(Some(socket), || {});
    let bridge = tokio::task::spawn_blocking(connect).await.unwrap().expect("the compositor reached the bus");
    let (done, running) = (Arc::new(Done::default()), Arc::new(()));
    let (counted, run) = (done.clone(), Arc::downgrade(&running));
    std::thread::spawn(move || {
        let mut desktop = Desktop::new(400.0, 200.0);
        desktop.set_captures(true);
        while run.strong_count() > 0 {
            for call in bridge.calls().collect::<Vec<_>>() {
                bridge.send(desktop.call(call));
            }
            for shot in desktop.take_shots() {
                desktop.finish_shot(shot, Some(noise()));
                counted.shots.fetch_add(1, Ordering::Relaxed);
            }
            bridge.send(desktop.take_outs());
            counted.turns.fetch_add(1, Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(2));
        }
    });
    (dir, test_bus, done, running)
}

async fn shot(tool: &Client, fd: OwnedFd) -> Result<Value, CallError> {
    let limit = Some(Duration::from_secs(20));
    tool.request_with("compositor", "screenshot", json!({}), vec![fd], limit).await.map(|r| r.result)
}

#[tokio::test]
async fn the_desktop_goes_on_while_screenshots_are_written_in_turn() {
    let (dir, test_bus, done, _running) = desktop("turn").await;
    let tool = test_bus.system().await;
    // The first goes to a pipe nobody reads yet, so it can't be finished.
    let (mut read, write) = std::io::pipe().unwrap();
    let first = tokio::spawn({
        let tool = tool.clone();
        async move { shot(&tool, write.into()).await }
    });
    reaches(&done.shots, 1, "the first is read back").await;
    let path = dir.0.join("second.png");
    let file = std::fs::File::create(&path).unwrap();
    let second = tokio::spawn(async move { shot(&tool, file.into()).await });
    reaches(&done.shots, 2, "the second is read back while the first is written").await;
    let before = done.turns.load(Ordering::Relaxed);
    reaches(&done.turns, before + 5, "the frame loop goes on").await;
    // Long enough for the second to be written, if it didn't wait.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!first.is_finished() && !second.is_finished(), "neither is whole yet");
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 0, "the second waits its turn");

    let piped = tokio::task::spawn_blocking(move || {
        let mut all = Vec::new();
        read.read_to_end(&mut all).unwrap();
        all
    });
    assert_eq!(first.await.unwrap().unwrap(), json!({"width": 400, "height": 200, "captured": true}));
    second.await.unwrap().unwrap();
    let file = std::fs::read(&path).unwrap();
    assert!(file.ends_with(b"IEND\xaeB`\x82"), "whole once it's answered");
    assert_eq!(piped.await.unwrap(), file);
}

#[tokio::test]
async fn a_compositor_that_stops_mid_write_doesnt_say_the_file_is_whole() {
    let (_dir, test_bus, done, running) = desktop("stop").await;
    let tool = test_bus.system().await;
    let (_read, write) = std::io::pipe().unwrap();
    let asked = tokio::spawn(async move { shot(&tool, write.into()).await });
    reaches(&done.shots, 1, "it's read back").await;
    drop(running);
    // Sooner than the pipe is given up on.
    let answer = tokio::time::timeout(Duration::from_secs(5), asked).await.expect("told at once").unwrap();
    assert_eq!(answer.unwrap_err().code(), "service_gone");
}
