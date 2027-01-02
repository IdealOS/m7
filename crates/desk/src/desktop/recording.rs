//! Recording the screen: the desktop's part. It says whether to, marks the top bar while
//! it's going on, and has importd keep what was made. The backend reads
//! [`Desktop::recording`] each pass, starts or stops to match, and says what came of it:
//! [`Desktop::recording_failed`], [`Desktop::recorded`]. They can where the
//! machine codes video: `backend::kms::share::record` on the Pi, `crate::recorder` in a
//! window.
//!
//! audiod is asked for what's playing meanwhile, through a pipe whose reading end the
//! backend takes ([`Desktop::recorded_sound`]). Without it there's a picture alone.
//!
//! A recording is of the whole screen, of an area of it, or of a window, wherever that
//! goes: [`Desktop::recorded_part`] says where that is as each frame is drawn. It's chosen
//! as a screenshot is (see `choosing`). What's in front of a window is in its recording, as
//! its menus should be; while it's minimized the last picture stays, and when it closes the
//! recording ends.
//!
//! The pointer is drawn in the frames meanwhile, as the display's or the window's own
//! cursor isn't in what's recorded.

use std::io::{PipeReader, PipeWriter};

use super::*;
use crate::cursor::Shape;
use crate::film::{Area, Finishing, Shown};
use crate::scene::{Layer, QuadItem, Rgba};

/// The layer that has the pointer.
const POINTER_KEY: (NodeId, u32) = (NodeId::MAX - 2, 0);
/// The layer that has the line around the area recorded.
const EDGE_KEY: (NodeId, u32) = (NodeId::MAX - 3, 0);
const EDGE: Rgba = Rgba([239, 68, 68, 255]);
/// How wide that line is, and how far from the area, so that it isn't recorded.
const EDGE_WIDTH: f32 = 2.0;
const EDGE_GAP: f32 = 2.0;

/// What of the screen is recorded.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Of {
    #[default]
    Screen,
    /// In logical pixels.
    Area(Rect),
    /// This window.
    Window(NodeId),
}

#[derive(Debug, Default)]
pub(super) struct Recording {
    /// The backend can.
    available: bool,
    /// The file's name, while the user wants it on.
    name: Option<String>,
    of: Of,
    /// That of the one the backend is still to hand over.
    made: Option<String>,
    /// What audiod writes the sound to, until the backend starts.
    sound: Option<PipeReader>,
    /// Where the pointer was last drawn, and what it was.
    pointer: Option<((f32, f32), Shape)>,
}

/// Where audiod is to write what's playing.
#[derive(Debug)]
pub struct SoundPipe(pub PipeWriter);

/// No two are the same.
impl PartialEq for SoundPipe {
    fn eq(&self, _: &SoundPipe) -> bool {
        false
    }
}

/// A recording made, for importd to keep.
pub struct FilmJob {
    /// Its file's name.
    pub name: String,
    pub film: Finishing,
}

impl std::fmt::Debug for FilmJob {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "FilmJob({})", self.name)
    }
}

/// No two are the same.
impl PartialEq for FilmJob {
    fn eq(&self, _: &FilmJob) -> bool {
        false
    }
}

impl Desktop {
    /// The backend can record the screen.
    pub fn record_available(&mut self) {
        self.recording.available = true;
    }

    /// The user wants the screen recorded; the backend starts or stops to match.
    pub fn recording(&self) -> bool {
        self.recording.name.is_some()
    }

    /// The sound of the recording that's to start, for the backend to take.
    pub fn recorded_sound(&mut self) -> Option<PipeReader> {
        self.recording.sound.take()
    }

    /// The part of the screen to start recording, or `None` in it for all, when the user
    /// wants one: not while its window isn't there.
    pub fn recording_to_start(&mut self) -> Option<Option<Area>> {
        match self.recorded_part() {
            _ if !self.recording() => None,
            Shown::Screen => Some(None),
            Shown::Part(part) => Some(Some(part)),
            Shown::Nothing => None,
        }
    }

    /// What of the frame just drawn the recording is to have. It ends here when its window
    /// has closed.
    pub fn recorded_part(&mut self) -> Shown {
        let rect = match self.recording.of {
            Of::Screen => return Shown::Screen,
            Of::Area(rect) => Some(rect),
            Of::Window(id) if self.scene.node(id).is_none() => {
                self.stop_recording();
                None
            }
            Of::Window(id) => {
                let (w, h) = self.seat.bounds();
                wm::is_window(&self.scene, id).then(|| self.scene.local_rect(id)).flatten().and_then(|r| {
                    let (x0, y0) = (r.x.max(0.0), r.y.max(0.0));
                    let (x1, y1) = ((r.x + r.w).min(w), (r.y + r.h).min(h));
                    (x1 > x0 && y1 > y0).then_some(Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
                })
            }
        };
        let px = |v: f32| (v * self.pixel_scale).round().max(0.0) as u32;
        rect.map_or(Shown::Nothing, |r| {
            let (x, y) = (px(r.x), px(r.y));
            Shown::Part(Area { x, y, w: (px(r.x + r.w) - x).max(1), h: (px(r.y + r.h) - y).max(1) })
        })
    }

    /// What the Apps menu has for it, where it's possible.
    pub(super) fn record_item(&self) -> Option<&'static str> {
        let label = if self.recording() { "Stop Recording" } else { "Record Screen" };
        self.recording.available.then_some(label)
    }

    /// Choose what to record, or stop recording.
    pub(super) fn choose_recording(&mut self) {
        if self.can_start_recording() {
            self.choose_part(choosing::For::Recording);
        }
    }

    /// Record the whole screen, or stop recording.
    pub(super) fn toggle_recording(&mut self) {
        if self.can_start_recording() {
            self.record(Of::Screen);
        }
    }

    /// Whether the user's asking is to start. If not, it's been seen to.
    fn can_start_recording(&mut self) -> bool {
        if !self.recording.available {
            self.show_note("This computer can\u{2019}t record its screen");
        } else if self.recording() {
            self.stop_recording();
        } else {
            return true;
        }
        false
    }

    pub(super) fn record(&mut self, of: Of) {
        self.stop_choosing();
        log::info!("recording: starting");
        self.recording.of = of;
        match std::io::pipe() {
            Ok((sound, pipe)) => {
                self.recording.sound = Some(sound);
                self.outbox.push(Out::TapSound { pipe: SoundPipe(pipe) });
            }
            Err(e) => log::warn!("recording: without sound: {e}"),
        }
        self.recording.name = Some(format!("Screen Recording {}.mp4", self.file_time()));
        self.show_sharing();
        self.scene.mark_dirty();
    }

    pub(super) fn stop_recording(&mut self) {
        if self.recording() {
            log::info!("recording: stopping");
            self.end_recording();
        }
    }

    fn end_recording(&mut self) {
        if let Some(name) = self.recording.name.take() {
            self.recording.made = Some(name);
        }
        self.recording.sound = None;
        self.recording.pointer = None;
        self.show_sharing();
        self.scene.mark_dirty();
    }

    /// The backend couldn't start.
    pub fn recording_failed(&mut self, error: &str) {
        log::warn!("recording: {error}");
        self.end_recording();
        self.recording.made = None;
        self.show_note("The screen couldn\u{2019}t be recorded");
    }

    /// The backend has stopped, and `film` is what it made: `cut_short` if that wasn't
    /// the user's doing.
    pub fn recorded(&mut self, film: Finishing, cut_short: bool) {
        self.end_recording();
        let Some(name) = self.recording.made.take() else { return };
        let token = self.next_token;
        self.next_token += 1;
        self.pending.insert(token, Pending::Filmed { cut_short });
        self.outbox.push(Out::KeepFilm { token, job: Box::new(FilmJob { name, film }) });
        self.show_note("Saving the recording\u{2026}");
    }

    /// importd kept a recording, or not.
    pub(super) fn kept_film(&mut self, cut_short: bool, result: Result<Value, BusError>) {
        match result {
            Ok(_) if cut_short => self.show_note("Recording stopped early, and saved in Videos"),
            Ok(_) => self.show_note("Recording saved in Videos"),
            Err(e) => {
                log::warn!("recording: not saved: {}", e.message);
                self.show_note("The recording couldn\u{2019}t be saved");
            }
        }
    }

    /// The pointer moved or changed: while it's drawn in the frames, that takes a new one.
    pub fn follow_pointer(&mut self) {
        let now = Some((self.seat.cursor(), self.cursor_shape()));
        if self.recording() && self.recording.pointer != now {
            self.scene.mark_dirty();
        }
    }

    /// A line around the area recorded, just outside it.
    pub(super) fn recorded_edge_layer(&self) -> Option<Layer> {
        let Of::Area(r) = self.recording.of else { return None };
        if !self.recording() {
            return None;
        }
        let out = EDGE_GAP + EDGE_WIDTH;
        let around = Rect { x: r.x - out, y: r.y - out, w: r.w + 2.0 * out, h: r.h + 2.0 * out };
        let line = QuadItem {
            border_color: EDGE,
            border_width: EDGE_WIDTH,
            ..choosing::quad(around, Rgba::TRANSPARENT)
        };
        Some(Layer { key: EDGE_KEY, quads: vec![line], ..Layer::default() })
    }

    /// The pointer, over everything, while the screen is recorded.
    pub(super) fn pointer_layer(&mut self) -> Option<Layer> {
        if !self.recording() {
            return None;
        }
        let (at, shape) = (self.seat.cursor(), self.cursor_shape());
        self.recording.pointer = Some((at, shape));
        let picture = crate::cursor::bitmap(shape);
        // As the display does: one of its pixels for each, and none in between.
        let scale = self.pixel_scale;
        let place = |v: f32, spot: u32| (v * scale).floor() - spot as f32;
        let (left, top) = (place(at.0, picture.hotspot.0), place(at.1, picture.hotspot.1));
        let mut layer = Layer { key: POINTER_KEY, ..Layer::default() };
        for (y, row) in picture.pixels.chunks(picture.width as usize).enumerate() {
            let mut x = 0;
            for run in row.chunk_by(|a, b| a == b) {
                let [b, g, r, a] = run[0].to_le_bytes();
                if a != 0 {
                    let rect = Rect {
                        x: (left + x as f32) / scale,
                        y: (top + y as f32) / scale,
                        w: run.len() as f32 / scale,
                        h: 1.0 / scale,
                    };
                    layer.quads.push(choosing::quad(rect, Rgba([r, g, b, a])));
                }
                x += run.len();
            }
        }
        Some(layer)
    }
}
