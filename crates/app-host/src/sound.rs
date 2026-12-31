//! Sound an app makes itself: its side of audiod's `samples`
//! ([`protocol::audio::SamplesOpened`]).
//!
//! The app is asked for a little more whenever there's room for it (`more`), so what
//! it plays is heard soon after, and it can't get ahead. What it hands over goes down
//! a pipe to audiod, which reads it as fast as it's heard.

use std::cell::RefCell;
use std::os::fd::OwnedFd;
use std::rc::Rc;

use bus_client::{CallError, Client};
use protocol::BusError;
use protocol::audio::{SERVICE, SamplesOpened, code, method};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::net::unix::pipe::Sender;
use tokio::sync::Notify;

/// The most an app may hand over that hasn't been passed on: samples, about a second.
const MOST: usize = 2 * 48_000;

/// How many times a second the app is asked for more.
const A_SECOND: u32 = 50;

/// What the app has handed over and audiod hasn't been given.
#[derive(Clone, Default)]
pub(crate) struct Samples(Rc<(RefCell<Vec<f32>>, Notify)>);

impl Samples {
    pub fn put(&self, samples: &[f32]) -> Result<(), String> {
        if !samples.len().is_multiple_of(2) {
            return Err(format!("{} samples: stereo has two in each frame", samples.len()));
        }
        let mut waiting = self.0.0.borrow_mut();
        if waiting.len() + samples.len() > MOST {
            return Err("more than a second of sound at once".into());
        }
        waiting.extend(samples);
        self.0.1.notify_one();
        Ok(())
    }

    async fn take(&self) -> Vec<f32> {
        loop {
            let samples = self.0.0.take();
            if !samples.is_empty() {
                return samples;
            }
            self.0.1.notified().await;
        }
    }
}

/// Play what's put in `samples`, asking the app for it with `tell`, as JSON. Ends only
/// with an error (which is `None` if audiod just ended it).
pub(crate) async fn play(bus: Client, samples: Samples, tell: impl Fn(String)) -> Option<CallError> {
    loop {
        match play_once(&bus, &samples, &tell).await {
            // Another output, maybe at another rate.
            Some(CallError::Bus(e)) if e.code == code::OUTPUT_CHANGED => {}
            ended => return ended,
        }
    }
}

async fn play_once(bus: &Client, samples: &Samples, tell: &impl Fn(String)) -> Option<CallError> {
    let (read, mut write) = match pipe() {
        Ok(ends) => ends,
        Err(e) => {
            let message = format!("a pipe for sound: {e}");
            return Some(CallError::Bus(BusError { code: "internal".into(), message }));
        }
    };
    let mut stream = match bus.request_stream_with(SERVICE, method::SAMPLES, Value::Null, vec![read]).await {
        Ok(s) => s,
        Err(e) => return Some(e),
    };
    let rate = match stream.next().await {
        Some(Ok(v)) => serde_json::from_value::<SamplesOpened>(v).map_or(48_000, |o| o.rate),
        Some(Err(e)) => return Some(e),
        None => return None,
    };
    let feed = async {
        loop {
            tell(json!({"kind": "more", "rate": rate, "frames": rate / A_SECOND}).to_string());
            let bytes: Vec<u8> = samples.take().await.iter().flat_map(|s| s.to_le_bytes()).collect();
            // Waits while the pipe's full. It only fails once audiod has let go of the
            // other end, and then the stream says why.
            if write.write_all(&bytes).await.is_err() {
                return std::future::pending().await;
            }
        }
    };
    let ended = async {
        loop {
            match stream.next().await {
                Some(Ok(_)) => {}
                Some(Err(e)) => return Some(e),
                None => return None,
            }
        }
    };
    tokio::select! {
        ended = ended => ended,
        never = feed => never,
    }
}

/// A pipe: its reading end for audiod, and its writing end. On Linux it's made small,
/// so that little sound waits in it.
fn pipe() -> std::io::Result<(OwnedFd, Sender)> {
    let (read, write) = std::io::pipe()?;
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        // 4 KiB, the least there is: about 10 ms at 48 kHz. Best effort.
        // SAFETY: fcntl on a descriptor this function owns.
        unsafe { libc::fcntl(write.as_raw_fd(), libc::F_SETPIPE_SZ, 4096) };
    }
    Ok((read.into(), Sender::from_owned_fd(write.into())?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn samples_wait_in_order_and_not_too_many() {
        let s = Samples::default();
        s.put(&[0.1, 0.2]).unwrap();
        s.put(&[]).unwrap();
        s.put(&[0.3, 0.4]).unwrap();
        assert!(s.put(&[0.5]).is_err());
        assert_eq!(s.take().await, [0.1, 0.2, 0.3, 0.4]);
        s.put(&vec![0.0; MOST]).unwrap();
        assert!(s.put(&[0.0, 0.0]).is_err());
    }
}
