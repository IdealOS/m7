//! Pixels an app draws itself: its side of a surface it offers the compositor
//! ([`protocol::surface`]).
//!
//! The app hands over whole frames. Each is copied into one buffer shared with the
//! compositor, and another can go in once the compositor has copied that one out,
//! which the app is told (`drawn`). A frame that comes sooner waits its turn; a newer
//! one takes its place, as only the newest matters.

use std::cell::RefCell;
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::rc::Rc;

use bus_client::{CallError, Client};
use protocol::BusError;
use protocol::scene::{SERVICE, method};
use protocol::surface::{DrawSurfaceParams, MAX_SIDE, OfferSurfaceParams};
use serde_json::json;
use tokio::sync::Notify;

/// A picture: `width` × `height` pixels of 8-bit RGBA, top row first.
pub(crate) struct Frame {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Frame {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Frame, String> {
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
            return Err(format!("a {width}x{height} frame: its sides are 1 to {MAX_SIDE} pixels"));
        }
        let need = width as usize * height as usize * 4;
        if rgba.len() != need {
            return Err(format!("{} bytes for a {width}x{height} frame, which has {need}", rgba.len()));
        }
        Ok(Frame { width, height, rgba })
    }
}

/// The newest frame the compositor hasn't been given.
#[derive(Clone, Default)]
pub(crate) struct Next(Rc<(RefCell<Option<Frame>>, Notify)>);

impl Next {
    pub fn put(&self, frame: Frame) {
        self.0.0.replace(Some(frame));
        self.0.1.notify_one();
    }

    async fn take(&self) -> Frame {
        loop {
            if let Some(frame) = self.0.0.take() {
                return frame;
            }
            self.0.1.notified().await;
        }
    }
}

/// Offer the compositor surface `name`, showing the frames put in `next`, and pass
/// the app what happens to it with `tell`, as JSON. Ends only with an error (which
/// is `None` if the compositor just ended it).
pub(crate) async fn offer(bus: Client, name: String, next: Next, tell: impl Fn(String)) -> Option<CallError> {
    let params = json!(OfferSurfaceParams { id: name.clone() });
    let mut events = match bus.request_stream(SERVICE, method::OFFER_SURFACE, params).await {
        Ok(events) => events,
        Err(e) => return Some(e),
    };
    let listen = async {
        loop {
            match events.next().await {
                Some(Ok(event)) => tell(event.to_string()),
                Some(Err(e)) => return Some(e),
                None => return None,
            }
        }
    };
    let draw = async {
        let mut buffer = None;
        loop {
            let frame = next.take().await;
            if let Err(e) = send(&bus, &name, frame, &mut buffer).await {
                return Some(e);
            }
            tell(json!({"kind": "drawn"}).to_string());
        }
    };
    tokio::select! {
        ended = listen => ended,
        failed = draw => failed,
    }
}

/// Show `frame` on surface `name`, through `buffer`, which is made the first time.
/// Returns once the compositor has copied it out.
async fn send(bus: &Client, name: &str, frame: Frame, buffer: &mut Option<File>) -> Result<(), CallError> {
    let failed = |e: std::io::Error| {
        CallError::Bus(BusError { code: "internal".into(), message: format!("a frame's memory: {e}") })
    };
    let Frame { width, height, rgba } = frame;
    let file = match buffer {
        Some(file) => file,
        None => buffer.insert(bus_client::service::memory_file(&[]).map_err(failed)?.into()),
    };
    // Smaller than the last, it leaves the buffer longer than it needs to be: the
    // compositor reads only as much as the frame's size says.
    file.write_all_at(&rgba, 0).map_err(failed)?;
    drop(rgba);
    let params = json!(DrawSurfaceParams { id: name.into(), width, height });
    let fd = file.try_clone().map_err(failed)?.into();
    bus.request_with(SERVICE, method::DRAW_SURFACE, params, vec![fd], None).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_has_the_pixels_it_says() {
        assert!(Frame::new(2, 1, vec![0; 8]).is_ok());
        assert!(Frame::new(2, 1, vec![0; 7]).is_err());
        assert!(Frame::new(0, 1, vec![]).is_err());
        assert!(Frame::new(MAX_SIDE + 1, 1, vec![0; (MAX_SIDE as usize + 1) * 4]).is_err());
    }
}
