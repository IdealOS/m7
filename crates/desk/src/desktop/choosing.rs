//! Screenshots the user takes (the `screenshot` and `screenshot-area` actions):
//! choosing what of the screen to take, with the pointer, and keeping the picture. What to
//! record is chosen the same way (`record-area`).
//!
//! Choosing draws one more layer over the frame, as the inspector's overlay is, so it
//! takes no clicks and changes no app. A drag takes that area, a click the window under
//! the pointer, and Enter (or a click on the desktop) the whole screen; Escape takes
//! nothing. The picture is taken once a frame without that layer has been drawn. Then
//! importd makes an `Image` of it, which Photos shows, it goes on the clipboard, and
//! Markup opens with it.

use protocol::import::SavedCapture;
use protocol::keymap::Standard;
use protocol::scene::ClipImage;

use super::recording::Of;
use super::shots::To;
use super::*;
use crate::scene::{Layer, Node, QuadItem, Rgba};

/// The layer's key, and the ids of its text; no scene node has them.
const OVERLAY: NodeId = (1 << 41) + 1000;
/// The app a screenshot opens in.
const MARKUP: &str = "org.moxon-os.markup";
/// How far the pointer moves before a click is a drag.
const SLOP: f32 = 4.0;
/// Over what isn't taken.
const DIM: Rgba = Rgba([0, 0, 0, 90]);
const EDGE: Rgba = Rgba([255, 255, 255, 255]);
const LABEL: Rgba = Rgba([24, 24, 27, 255]);
const LABEL_SIZE: f32 = 13.0;
const LABEL_H: f32 = 28.0;
const LABEL_PAD: f32 = 12.0;
const HOW: &str = "Drag over an area, or click a window. Enter takes the whole screen, Esc cancels.";
const HOW_TO_RECORD: &str =
    "Drag over an area to record, or click a window. Enter records the whole screen, Esc cancels.";

/// What's done with the part of the screen chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum For {
    #[default]
    Shot,
    Recording,
}

/// What of the screen to take is being chosen.
#[derive(Debug, Default)]
pub(super) struct Choosing {
    /// Where the button went down, while it's held.
    from: Option<(f32, f32)>,
    what: For,
}

/// The rectangle with corners `a` and `b`, in whole pixels, kept in a `w` by `h` screen.
fn between(a: (f32, f32), b: (f32, f32), (w, h): (f32, f32)) -> Rect {
    let (x0, x1) = (a.0.min(b.0).floor().max(0.0), a.0.max(b.0).ceil().min(w));
    let (y0, y1) = (a.1.min(b.1).floor().max(0.0), a.1.max(b.1).ceil().min(h));
    Rect { x: x0, y: y0, w: (x1 - x0).max(1.0), h: (y1 - y0).max(1.0) }
}

pub(super) fn quad(rect: Rect, color: Rgba) -> QuadItem {
    QuadItem {
        rect,
        color,
        border_color: Rgba::TRANSPARENT,
        border_width: 0.0,
        radius: 0.0,
        clip: Rect::INFINITE,
        gradient: None,
        blur: 0.0,
        border_gradient: None,
        square: 0,
        inset: None,
        corners: None,
        dash: crate::scene::Dash::Solid,
    }
}

impl Desktop {
    /// Start choosing what to take, or stop if that's what is going on.
    pub(super) fn choose_shot(&mut self) {
        self.choose_part(For::Shot);
    }

    /// Start choosing a part of the screen, or stop if that's what is going on.
    pub(super) fn choose_part(&mut self, what: For) {
        if self.stop_choosing() {
            return;
        }
        self.close_menu();
        self.hide_shortcuts();
        self.cancel_pending();
        self.choosing = Some(Choosing { from: None, what });
        self.scene.mark_dirty();
    }

    /// Whether anything was being chosen.
    pub(super) fn stop_choosing(&mut self) -> bool {
        let was = self.choosing.take().is_some();
        if was {
            self.scene.mark_dirty();
        }
        was
    }

    /// Input while choosing: all of it is the choice's.
    pub(super) fn choosing_input(&mut self, input: Input) -> Effect {
        let at = self.seat.cursor();
        let what = self.choosing.as_ref().map_or(For::Shot, |c| c.what);
        let (whole, part) = match what {
            For::Shot => (Standard::Screenshot, Standard::ScreenshotArea),
            For::Recording => (Standard::RecordScreen, Standard::RecordArea),
        };
        match input {
            Input::Key { key, mods } => {
                let chord = self.chord(key, mods);
                let action = self.global_action(&chord);
                if key == Key::Enter || action == Some(whole.into()) {
                    self.choose_whole(what);
                } else if key == Key::Escape
                    || action == Some(Standard::Cancel.into())
                    || action == Some(part.into())
                {
                    self.stop_choosing();
                }
            }
            Input::Button { pressed: true } => {
                self.choosing = Some(Choosing { from: Some(at), what });
                self.scene.mark_dirty();
            }
            Input::Button { pressed: false } => {
                // Without a press of its own: what started this was a press.
                if let Some(from) = self.choosing.as_ref().and_then(|c| c.from) {
                    self.choose(what, from, at);
                }
            }
            Input::Secondary { pressed: true } => {
                self.stop_choosing();
            }
            Input::Motion { .. } | Input::MotionTo { .. } => {
                let effect = self.seat.handle(input, &mut self.scene, &mut self.wm);
                self.scene.mark_dirty();
                return effect;
            }
            _ => {}
        }
        Effect::default()
    }

    /// Take what a press at `from` let go at `to` chose.
    fn choose(&mut self, what: For, from: (f32, f32), to: (f32, f32)) {
        if let Some(area) = self.drawn_out(from, to) {
            return match what {
                For::Shot => self.keep_shot(Some(area)),
                For::Recording => self.record(Of::Area(area)),
            };
        }
        let window = self.wm.window_at(&self.scene, to.0, to.1);
        let Some(window) = window else { return self.choose_whole(what) };
        // All of it, though others were over it.
        if !wm::is_desktop_widget(&self.scene, window) {
            self.scene.raise(window);
            self.restack();
        }
        match what {
            For::Shot => self.keep_shot(self.shown_rect(window)),
            For::Recording => self.record(Of::Window(window)),
        }
    }

    fn choose_whole(&mut self, what: For) {
        match what {
            For::Shot => self.take_whole_screen(),
            For::Recording => self.record(Of::Screen),
        }
    }

    /// The area dragged over, once it's more than a click.
    fn drawn_out(&self, from: (f32, f32), to: (f32, f32)) -> Option<Rect> {
        let moved = (to.0 - from.0).abs().max((to.1 - from.1).abs()) >= SLOP;
        moved.then(|| between(from, to, self.seat.bounds()))
    }

    /// The part of window `frame` that's on the screen.
    fn shown_rect(&self, frame: NodeId) -> Option<Rect> {
        let r = self.scene.screen_rects().get(&frame)?.0;
        let (w, h) = self.seat.bounds();
        Some(between((r.x, r.y), (r.x + r.w, r.y + r.h), (w, h)))
    }

    pub(super) fn take_whole_screen(&mut self) {
        self.keep_shot(None);
    }

    /// Take the screen, or `crop` of it, to keep.
    fn keep_shot(&mut self, crop: Option<Rect>) {
        self.stop_choosing();
        // What was said of the last one isn't part of this one.
        self.switcher_until = None;
        self.scene.apply(SceneOp::Destroy { id: SWITCHER });
        let Some(place) = self.shot_places.take() else {
            return self.show_note("Still saving the last screenshots");
        };
        let name = format!("Screenshot {}.png", self.file_time());
        let shot = Shot { crop, to: To::Keep { name }, _place: place };
        if self.captures {
            // The screen still shows the choosing: after the next frame.
            self.next_shots.push(shot);
            self.scene.mark_dirty();
        } else {
            self.finish_shot(shot, None);
        }
    }

    /// The time by the clock on the wall, for the name of a file made now.
    pub(super) fn file_time(&self) -> String {
        file_time(self.wall_ms() / 1000 + shell::utc_offset(self.wall_clock(), self.time_zone.as_ref()))
    }

    /// A picture was taken, and is on its way to importd: request `token`'s answer
    /// says what became of it.
    pub(super) fn keeping_shot(&mut self) -> u64 {
        let token = self.next_token;
        self.next_token += 1;
        self.pending.insert(token, Pending::Kept);
        self.show_note("Saving the screenshot\u{2026}");
        token
    }

    /// importd kept a screenshot, or not.
    pub(super) fn kept_shot(&mut self, result: Result<Value, BusError>) {
        let kept = result
            .map_err(|e| e.message)
            .and_then(|v| serde_json::from_value::<Kept>(v).map_err(|e| format!("importd's answer: {e}")));
        match kept {
            Ok(k) => {
                let image = ClipImage {
                    blob: k.saved.blob,
                    mime: "image/png".into(),
                    width: k.width,
                    height: k.height,
                };
                let clip = protocol::scene::Clipboard {
                    doc: Some(k.saved.doc.clone()),
                    image: Some(image),
                    ..Default::default()
                };
                self.copy(clip, None);
                self.show_note("Screenshot saved in Photos and copied");
                self.mark_up(k.saved.doc);
            }
            Err(e) => {
                log::warn!("screenshot: not saved: {e}");
                self.show_note("The screenshot couldn\u{2019}t be saved");
            }
        }
    }

    /// Open screenshot `doc` in Markup, in a window of its own. Without Markup it's in Photos all the same.
    fn mark_up(&mut self, doc: String) {
        use protocol::session::{OpenInAppParams, SERVICE, method};
        let params = OpenInAppParams { doc, at: None, app: Some(MARKUP.into()) };
        self.request(None, SERVICE, method::OPEN, json!(params));
    }

    /// The layer that shows what would be taken, while that's being chosen.
    pub(super) fn choosing_layer(&mut self) -> Option<Layer> {
        let Choosing { from, what } = *self.choosing.as_ref()?;
        let at = self.seat.cursor();
        let (w, h) = self.seat.bounds();
        let area = from.and_then(|from| self.drawn_out(from, at));
        let chosen =
            area.or_else(|| self.wm.window_at(&self.scene, at.0, at.1).and_then(|f| self.shown_rect(f)));
        let mut layer = Layer { key: (OVERLAY, 0), ..Layer::default() };
        let r = chosen.unwrap_or(Rect { x: 0.0, y: 0.0, w, h });
        for dim in [
            Rect { x: 0.0, y: 0.0, w, h: r.y },
            Rect { x: 0.0, y: r.y + r.h, w, h: h - r.y - r.h },
            Rect { x: 0.0, y: r.y, w: r.x, h: r.h },
            Rect { x: r.x + r.w, y: r.y, w: w - r.x - r.w, h: r.h },
        ] {
            if dim.w > 0.0 && dim.h > 0.0 {
                layer.quads.push(quad(dim, DIM));
            }
        }
        layer.quads.push(QuadItem { border_color: EDGE, border_width: 1.5, ..quad(r, Rgba::TRANSPARENT) });
        let text = match area {
            Some(r) => {
                let px = |v: f32| (v * self.pixel_scale).round();
                format!("{} \u{d7} {}", px(r.w), px(r.h))
            }
            None if what == For::Recording => HOW_TO_RECORD.to_owned(),
            None => HOW.to_owned(),
        };
        let style = self.scene.style(ROOT);
        let font = crate::draw::text_font(&style, &props(json!({"size": LABEL_SIZE})));
        let lw = (self.layout.text_width(&text, &font).ceil() + 2.0 * LABEL_PAD).min(w);
        // An area's size goes by it; what to do, at the foot of the screen.
        let (x, y) = match area {
            Some(r) if r.y + r.h + 8.0 + LABEL_H <= h => (r.x + (r.w - lw) / 2.0, r.y + r.h + 8.0),
            Some(r) => (r.x + (r.w - lw) / 2.0, r.y + r.h - 8.0 - LABEL_H),
            None => ((w - lw) / 2.0, h - LABEL_H - 32.0),
        };
        let label = Rect { x: x.min(w - lw).max(0.0).round(), y: y.round(), w: lw, h: LABEL_H };
        layer.quads.push(QuadItem { radius: 6.0, ..quad(label, LABEL) });
        let text = Node {
            kind: NodeKind::Text,
            props: props(json!({"text": text, "size": LABEL_SIZE, "color": "#f4f4f5"})),
            children: Vec::new(),
            parent: None,
        };
        let line = LABEL_SIZE * 1.3;
        let inside = Rect {
            x: label.x + LABEL_PAD,
            y: label.y + (LABEL_H - line) / 2.0,
            w: label.w - LABEL_PAD,
            h: line,
        };
        crate::draw::draw(OVERLAY + 1, &text, inside, Rect::INFINITE, &style, None, &mut layer);
        Some(layer)
    }
}

/// What the bus thread answers once importd has the picture.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Kept {
    #[serde(flatten)]
    pub saved: SavedCapture,
    pub width: u32,
    pub height: u32,
}

/// How a file made at `local` (seconds since 1970, by the clock on the wall) says so in
/// its name. importd reads when a picture was taken from that.
fn file_time(local: i64) -> String {
    let at = jiff::tz::TimeZone::UTC.to_datetime(jiff::Timestamp::from_second(local).unwrap_or_default());
    at.strftime("%Y-%m-%d at %H.%M.%S").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_named_for_when_it_was_taken() {
        assert_eq!(file_time(1_798_733_405), "2026-12-31 at 16.10.05");
    }

    #[test]
    fn an_area_is_whole_pixels_of_the_screen_whichever_way_its_dragged() {
        let r = between((50.4, 20.0), (-3.0, 10.2), (100.0, 80.0));
        assert_eq!((r.x, r.y, r.w, r.h), (0.0, 10.0, 51.0, 10.0));
    }
}
