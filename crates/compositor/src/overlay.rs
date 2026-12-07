//! Video on a display plane: while nothing covers a video surface, its frame goes
//! to an overlay plane above the desktop, scanned out and scaled by the display
//! hardware, and the GPU draws nothing for it (#229).
//!
//! [`take`] looks through a frame's draw list for an NV12 frame (a video surface,
//! [`crate::surface::SharedFormat::Nv12`]) that is drawn square, whole, unmoved and
//! with nothing over it, and takes it out of the list: the backend shows it on the
//! plane instead. Anything drawn over it (a later layer, a menu, a shadow, text in
//! its own layer) leaves it in the list, so the GPU draws it as before, in the same
//! frame. What lies under the plane doesn't matter: an NV12 frame is opaque.
//!
//! One video at a time, the first one found: the display has planes to spare, but
//! the Pi's memory bandwidth for scanning out more is another question.

use std::sync::Arc;

use crate::scene::{DrawList, ImageItem, Layer, Rect};
use crate::surface::{SharedBuffer, SharedFormat};

/// A video frame to show on the plane.
#[derive(Debug, Clone, PartialEq)]
pub struct Placement {
    pub buffer: Arc<SharedBuffer>,
    /// Where on screen, in frame pixels: x, y, width, height.
    pub dest: (i32, i32, u32, u32),
    /// The part of the frame shown, in its pixels: x, y, width, height.
    pub src: (u32, u32, u32, u32),
}

/// Take the first video frame nothing covers out of `list`, to show on a plane:
/// where it goes on a `screen` of frame pixels, `scale` of them to a logical one.
/// `fits` says whether the plane can show a frame placed so (the display's scaler
/// has limits). `None` (and `list` untouched) if every video is covered or doesn't
/// fit, or there is none.
pub fn take(
    list: &mut DrawList,
    scale: f32,
    screen: (u32, u32),
    mut fits: impl FnMut(&Placement) -> bool,
) -> Option<Placement> {
    let (l, i, placement) = list.layers.iter().enumerate().find_map(|(l, layer)| {
        layer.images.iter().enumerate().find_map(|(i, item)| {
            let placement = placement(layer, item, scale, screen)?;
            (!covered(list, l, i, item.rect) && fits(&placement)).then_some((l, i, placement))
        })
    })?;
    list.layers[l].images.remove(i);
    Some(placement)
}

/// Where `item` goes on the plane, if it's a video frame a plane can show as it's
/// drawn: square, whole (not clipped), on screen, its layer not fading or moving.
fn placement(layer: &Layer, item: &ImageItem, scale: f32, screen: (u32, u32)) -> Option<Placement> {
    let buffer = item.shared.as_ref()?;
    if !matches!(buffer.format, SharedFormat::Nv12 { .. }) || layer.effect.is_some() || item.radius > 0.0 {
        return None;
    }
    if item.rect.intersect(&item.clip) != item.rect || item.rect.is_empty() {
        return None;
    }
    let px = |v: f32| (v * scale).round();
    let (x, y) = (px(item.rect.x), px(item.rect.y));
    let (r, b) = (px(item.rect.x + item.rect.w), px(item.rect.y + item.rect.h));
    if x < 0.0 || y < 0.0 || r > screen.0 as f32 || b > screen.1 as f32 || r <= x || b <= y {
        return None;
    }
    let (bw, bh) = (buffer.width as f32, buffer.height as f32);
    let uv = item.uv;
    let src = ((uv.x * bw).round(), (uv.y * bh).round(), (uv.w * bw).round(), (uv.h * bh).round());
    if src.0 < 0.0 || src.1 < 0.0 || src.2 < 1.0 || src.3 < 1.0 || src.0 + src.2 > bw || src.1 + src.3 > bh {
        return None;
    }
    Some(Placement {
        buffer: buffer.clone(),
        dest: (x as i32, y as i32, (r - x) as u32, (b - y) as u32),
        src: (src.0 as u32, src.1 as u32, src.2 as u32, src.3 as u32),
    })
}

/// Whether anything drawn after image `image` of layer `layer` shows over `rect`:
/// its layer's text and paths (drawn over its images), the images after it, and everything
/// in the layers above.
fn covered(list: &DrawList, layer: usize, image: usize, rect: Rect) -> bool {
    let over = |r: Rect, clip: Rect| !r.intersect(&clip).intersect(&rect).is_empty();
    let own = &list.layers[layer];
    if own.texts.iter().any(|t| over(t.rect, t.clip))
        || own.images[image + 1..].iter().any(|m| over(m.rect, m.clip))
        || own.paths.iter().any(|p| over(p.rect, p.clip))
    {
        return true;
    }
    list.layers[layer + 1..].iter().any(|l| {
        let shows = |r: Rect, clip: Rect| match &l.effect {
            // Moving or scaling, it's drawn elsewhere; count where, and where it was.
            Some(e) => over(e.map(r), Rect::INFINITE) || over(r, clip),
            None => over(r, clip),
        };
        l.quads.iter().any(|q| shows(q.rect, q.clip))
            || l.texts.iter().any(|t| shows(t.rect, t.clip))
            || l.images.iter().any(|m| shows(m.rect, m.clip))
            || l.paths.iter().any(|p| shows(p.rect, p.clip))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Effect, QuadItem, Rgba, TextItem};
    use protocol::surface::Colour;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    fn buffer(format: SharedFormat) -> Arc<SharedBuffer> {
        static ID: AtomicU64 = AtomicU64::new(1);
        let id = ID.fetch_add(1, Ordering::Relaxed);
        let fd = std::fs::File::open("/dev/null").unwrap().into();
        Arc::new(SharedBuffer {
            id,
            set: id,
            fd,
            width: 1920,
            height: 1080,
            stride: 1920,
            offset: 0,
            modifier: 0,
            format,
        })
    }

    fn nv12() -> SharedFormat {
        SharedFormat::Nv12 { chroma_offset: 1920 * 1088, colour: Colour::default() }
    }

    fn video(r: Rect) -> ImageItem {
        ImageItem {
            node: 7,
            blob: "surface:7:1".into(),
            pixels: None,
            shared: Some(buffer(nv12())),
            rect: r,
            clip: Rect::INFINITE,
            radius: 0.0,
            uv: Rect::UNIT,
            shader: None,
        }
    }

    fn quad(r: Rect) -> QuadItem {
        QuadItem {
            rect: r,
            color: Rgba([255, 255, 255, 255]),
            border_color: Rgba([0, 0, 0, 0]),
            border_width: 0.0,
            radius: 0.0,
            clip: Rect::INFINITE,
            gradient: None,
            blur: 0.0,
            border_gradient: None,
        }
    }

    fn text(r: Rect) -> TextItem {
        TextItem {
            node: 9,
            slot: 0,
            text: "Play".into(),
            font: Default::default(),
            color: Rgba([0, 0, 0, 255]),
            align: Default::default(),
            icon: None,
            truncate: false,
            highlight: None,
            runs: None,
            stroke: None,
            effects: None,
            rect: r,
            clip: Rect::INFINITE,
        }
    }

    /// The desktop, then a window holding the video at (60, 80), 960x540.
    fn desktop() -> DrawList {
        let back =
            Layer { key: (1, 0), quads: vec![quad(rect(0.0, 0.0, 3440.0, 1440.0))], ..Default::default() };
        let window = Layer {
            key: (2, 0),
            quads: vec![quad(rect(40.0, 40.0, 1000.0, 640.0))],
            texts: vec![text(rect(60.0, 630.0, 80.0, 30.0))],
            images: vec![video(rect(60.0, 80.0, 960.0, 540.0))],
            paths: Vec::new(),
            effect: None,
            transform: None,
        };
        DrawList { layers: vec![back, window], ..Default::default() }
    }

    #[test]
    fn an_uncovered_video_goes_to_the_plane_and_out_of_the_list() {
        let mut list = desktop();
        let p = take(&mut list, 1.0, (3440, 1440), |_| true).expect("on the plane");
        assert_eq!((p.dest, p.src), ((60, 80, 960, 540), (0, 0, 1920, 1080)));
        assert!(list.layers[1].images.is_empty(), "the GPU doesn't draw it");
        assert_eq!(list.layers[1].quads.len(), 1, "the window still is");
    }

    #[test]
    fn anything_over_it_keeps_it_drawn() {
        let menu = |r| Layer { key: (3, 0), quads: vec![quad(r)], ..Default::default() };
        let cases: Vec<(&str, DrawList)> = vec![
            ("a window over a corner", {
                let mut l = desktop();
                l.layers.push(menu(rect(1000.0, 600.0, 300.0, 300.0)));
                l
            }),
            ("a shadow's edge", {
                let mut l = desktop();
                let mut shadow = quad(rect(1010.0, 0.0, 300.0, 300.0));
                shadow.blur = 20.0;
                l.layers.push(Layer { key: (3, 0), quads: vec![shadow], ..Default::default() });
                l
            }),
            ("its own window's text", {
                let mut l = desktop();
                l.layers[1].texts.push(text(rect(100.0, 100.0, 200.0, 30.0)));
                l
            }),
            ("an image after it", {
                let mut l = desktop();
                let mut over = video(rect(500.0, 300.0, 100.0, 100.0));
                over.shared = None;
                l.layers[1].images.push(over);
                l
            }),
            ("a window moving in from elsewhere", {
                let mut l = desktop();
                let mut m = menu(rect(2000.0, 900.0, 300.0, 300.0));
                let at = rect(2000.0, 900.0, 300.0, 300.0);
                m.effect = Some(Effect { opacity: 0.5, from: at, to: rect(400.0, 300.0, 300.0, 300.0) });
                l.layers.push(m);
                l
            }),
        ];
        for (what, mut list) in cases {
            let before = list.clone();
            assert_eq!(take(&mut list, 1.0, (3440, 1440), |_| true), None, "{what}");
            assert_eq!(list, before, "{what}: left as it was");
        }
    }

    #[test]
    fn things_beside_or_under_it_dont_count() {
        let mut list = desktop();
        // A window elsewhere, and one under it (an earlier layer).
        list.layers.push(Layer {
            key: (3, 0),
            quads: vec![quad(rect(1100.0, 0.0, 400.0, 400.0))],
            ..Default::default()
        });
        list.layers.insert(
            1,
            Layer { key: (4, 0), quads: vec![quad(rect(0.0, 0.0, 2000.0, 1000.0))], ..Default::default() },
        );
        // Clipped away: a menu item scrolled out of its list over the video.
        let mut hidden = quad(rect(100.0, 100.0, 50.0, 50.0));
        hidden.clip = rect(1500.0, 0.0, 10.0, 10.0);
        list.layers.push(Layer { key: (5, 0), quads: vec![hidden], ..Default::default() });
        assert!(take(&mut list, 1.0, (3440, 1440), |_| true).is_some());
    }

    #[test]
    fn only_a_whole_square_unmoved_video_on_screen_fits_a_plane() {
        let check = |what: &str, f: &dyn Fn(&mut DrawList)| {
            let mut list = desktop();
            f(&mut list);
            assert_eq!(take(&mut list, 1.0, (3440, 1440), |_| true), None, "{what}");
        };
        check("rounded", &|l| l.layers[1].images[0].radius = 8.0);
        check("clipped by its window", &|l| l.layers[1].images[0].clip = rect(60.0, 80.0, 500.0, 540.0));
        check("partly off screen", &|l| l.layers[1].images[0].rect.x = 3000.0);
        check("fading in", &|l| {
            let r = rect(40.0, 40.0, 1000.0, 640.0);
            l.layers[1].effect = Some(Effect { opacity: 0.5, from: r, to: r });
        });
        check("not video", &|l| l.layers[1].images[0].shared = Some(buffer(SharedFormat::Rgba)));
        check("a picture", &|l| l.layers[1].images[0].shared = None);
    }

    #[test]
    fn one_the_plane_cant_show_is_drawn() {
        let mut list = desktop();
        let before = list.clone();
        let mut asked = Vec::new();
        assert_eq!(
            take(&mut list, 1.0, (3440, 1440), |p| {
                asked.push(p.dest);
                false
            }),
            None
        );
        assert_eq!(asked, vec![(60, 80, 960, 540)], "asked about that placement");
        assert_eq!(list, before);
    }

    #[test]
    fn a_cropped_or_scaled_video_shows_that_part_at_those_pixels() {
        let mut list = desktop();
        // `fit: cover` showing the middle half across; a screen at 2x.
        list.layers[1].images[0].uv = rect(0.25, 0.0, 0.5, 1.0);
        let p = take(&mut list, 2.0, (3440, 1440), |_| true).unwrap();
        assert_eq!((p.dest, p.src), ((120, 160, 1920, 1080), (480, 0, 960, 1080)));
    }
}
