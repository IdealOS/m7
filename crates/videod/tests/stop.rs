//! Stopping videod closes its decoders first. Alone in its file: it's for the whole
//! process, so other tests' videos would stop too.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use videod::source::{MakeSource, Polled, Source};
use videod::stream::{Codec, Demux};
use videod::{player, stop};

/// A video with no end that never gives a frame.
struct Endless;

impl Demux for Endless {
    fn codec(&self) -> Codec {
        Codec::H265
    }
    fn frames(&self) -> u32 {
        100
    }
    fn frame_rate(&self) -> f64 {
        25.0
    }
    fn next_unit(&mut self) -> Result<Option<Vec<u8>>, String> {
        Ok(Some(Vec::new()))
    }
    fn seek(&mut self, _: u32) -> Result<u32, String> {
        Ok(0)
    }
}

/// A decoder that takes a while to close, as one with pictures in it does.
struct Slow(Arc<AtomicBool>);

impl Source for Slow {
    fn poll(&mut self, wait: Duration) -> Result<Polled, String> {
        std::thread::sleep(wait.min(Duration::from_millis(5)));
        Ok(Polled::Idle)
    }
    fn requeue(&mut self, _: u32) -> Result<(), String> {
        Ok(())
    }
    fn seek(&mut self, _: u32) -> Result<u32, String> {
        Ok(0)
    }
}

impl Drop for Slow {
    fn drop(&mut self) {
        std::thread::sleep(Duration::from_millis(100));
        self.0.store(true, Ordering::SeqCst);
    }
}

#[test]
fn stopping_waits_for_a_decoder_to_close() {
    let closed = Arc::new(AtomicBool::new(false));
    let (opened, open) = mpsc::channel();
    let made = closed.clone();
    let make: MakeSource = Arc::new(move |_| {
        let _ = opened.send(());
        Ok(Box::new(Slow(made.clone())) as Box<dyn Source>)
    });
    // Its sender stays, so nothing but stopping ends the video.
    let (_commands, received) = mpsc::channel();
    let thread =
        std::thread::spawn(move || player::run(&make, Box::new(Endless), Arc::default(), &received, |_| {}));
    open.recv().unwrap();
    assert!(!closed.load(Ordering::SeqCst));
    assert!(stop::stop(Duration::from_secs(10)), "it didn't stop");
    assert!(closed.load(Ordering::SeqCst), "it said so before the decoder had closed");
    thread.join().unwrap();
}
