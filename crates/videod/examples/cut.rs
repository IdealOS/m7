//! Cut an MP4 file as the `cut` method does, with the machine's own decoder and encoder:
//! to try them on a device without the rest of the system.
//!
//! cargo run --release -p videod --example cut -- IN.mp4 OUT.mp4 FROM-TO...
//!
//! With FILL=FROM-TO or BLUR=FROM-TO, the middle of the picture is covered in those frames.

use std::fs::File;
use std::sync::Arc;
use std::time::Instant;

use protocol::video::{Cover, CoverKind, CutPart};
use videod::cut::{Place, Tools, cut_file};

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let (from, to) = args.next().zip(args.next()).ok_or("IN.mp4 OUT.mp4 FROM-TO...")?;
    let range = |a: String| {
        let (from, to) = a.split_once('-')?;
        Some(CutPart { from: from.parse().ok()?, to: to.parse().ok()? })
    };
    let parts = args.map(range).collect::<Option<Vec<_>>>().ok_or("parts are FROM-TO, in frames")?;
    let covers: Vec<Cover> = [("FILL", CoverKind::Fill), ("BLUR", CoverKind::Blur)]
        .into_iter()
        .filter_map(|(name, kind)| {
            let CutPart { from, to } = range(std::env::var(name).ok()?)?;
            Some(Cover { from, to, x: 0.25, y: 0.25, w: 0.5, h: 0.5, kind })
        })
        .collect();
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
    let mut new = cut_file(film, &parts, &covers, &tools).map_err(|e| e.message)?;
    println!("cut in {:.2} s", started.elapsed().as_secs_f64());
    let mut out = File::create(&to).map_err(|e| format!("{to}: {e}"))?;
    std::io::copy(&mut new, &mut out).map_err(|e| format!("{to}: {e}"))?;
    Ok(())
}
