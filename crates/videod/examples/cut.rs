//! Cut an MP4 file as the `cut` method does, with the machine's own decoder and encoder:
//! to try them on a device without the rest of the system.
//!
//! cargo run --release -p videod --example cut -- IN.mp4 OUT.mp4 FROM-TO...
//!
//! A part that's FROM-TOxN is made N times faster.
//!
//! With FILL=FROM-TO or BLUR=FROM-TO, the middle of the picture is covered in those
//! frames; with LAY=FROM-TO=IN.png, that picture's laid on them, its top left a tenth in.
//! With FADE=FRAMES, each part comes up from black and goes to it again over so many.
//! With CARD=BEFORE-FRAMES=IN.png, it's all there is for FRAMES before part BEFORE.

use std::fs::File;
use std::sync::Arc;
use std::time::Instant;

use protocol::video::{Card, Cover, CoverKind, CutPart, Overlay};
use videod::cut::{Place, Tools, cut_file};
use videod::lay::Drawn;

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let (from, to) = args.next().zip(args.next()).ok_or("IN.mp4 OUT.mp4 FROM-TO...")?;
    let fade = std::env::var("FADE").ok().and_then(|f| f.parse().ok()).unwrap_or(0);
    let range = |a: String| {
        let (a, speed) = a.split_once('x').unwrap_or((&a, "1"));
        let (from, to) = a.split_once('-')?;
        let (from, to, speed) = (from.parse().ok()?, to.parse().ok()?, speed.parse().ok()?);
        Some(CutPart { from, to, speed, fade_in: fade, fade_out: fade })
    };
    let parts = args.map(range).collect::<Option<Vec<_>>>().ok_or("parts are FROM-TO, in frames")?;
    let covers: Vec<Cover> = [("FILL", CoverKind::Fill), ("BLUR", CoverKind::Blur)]
        .into_iter()
        .filter_map(|(name, kind)| {
            let CutPart { from, to, .. } = range(std::env::var(name).ok()?)?;
            Some(Cover { from, to, x: 0.25, y: 0.25, w: 0.5, h: 0.5, kind })
        })
        .collect();
    let mut overlays = Vec::new();
    if let Ok(lay) = std::env::var("LAY") {
        let (when, path) = lay.split_once('=').ok_or("LAY is FROM-TO=IN.png")?;
        let CutPart { from, to, .. } = range(when.into()).ok_or("LAY is FROM-TO=IN.png")?;
        let png = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        overlays.push((Overlay { from, to, x: 0.1, y: 0.1, blob: String::new() }, png));
    }
    let mut cards = Vec::new();
    if let Ok(card) = std::env::var("CARD") {
        let (where_, path) = card.split_once('=').ok_or("CARD is BEFORE-FRAMES=IN.png")?;
        let CutPart { from, to, .. } = range(where_.into()).ok_or("CARD is BEFORE-FRAMES=IN.png")?;
        let png = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        cards.push((
            Card { before: from, frames: to, blob: String::new(), fade_in: fade, fade_out: fade },
            png,
        ));
    }
    let mut drawn = Drawn { covers, overlays, cards, ..Default::default() };
    // Nothing else has the decoder.
    let (places, mut asked) = tokio::sync::mpsc::unbounded_channel::<tokio::sync::oneshot::Sender<_>>();
    std::thread::spawn(move || {
        while let Some(ask) = asked.blocking_recv() {
            let _ = ask.send(Some(Place::default()));
        }
    });
    let config = videod::Config::device();
    let scratch = std::env::temp_dir().join("videod-cut");
    let tools = Tools {
        make_source: config.make_source,
        make_encoder: Arc::new(videod::recode::hardware),
        scratch,
        places,
    };
    let started = Instant::now();
    let film = File::open(&from).map_err(|e| format!("{from}: {e}"))?;
    let mut new = cut_file(film, &parts, &mut drawn, &tools).map_err(|e| e.message)?;
    println!("cut in {:.2} s", started.elapsed().as_secs_f64());
    let mut out = File::create(&to).map_err(|e| format!("{to}: {e}"))?;
    std::io::copy(&mut new, &mut out).map_err(|e| format!("{to}: {e}"))?;
    Ok(())
}
