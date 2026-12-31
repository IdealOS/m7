//! Time seeks to exact frames with the machine's own decoder, one after another in one
//! player, and keep the pictures they show.
//!
//! cargo run --release -p videod --example seek -- IN.mp4 OUT FRAME...
//!
//! Each picture is written to OUT-FRAME.nv12, its rows as long as the picture's wide.

use std::fs::File;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use videod::container::Container;
use videod::player::{Command, Out, run};
use videod::stream::Mapped;

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let (film, to) = args.next().zip(args.next()).ok_or("IN.mp4 OUT FRAME...")?;
    let frames: Vec<u32> =
        args.map(|a| a.parse().map_err(|e| format!("{a}: {e}"))).collect::<Result<_, _>>()?;
    let demux = Container::open(File::open(&film).map_err(|e| format!("{film}: {e}"))?)?;
    let make = videod::Config::device().make_source;
    let (commands, received) = channel();
    let (said, heard) = channel();
    let player = std::thread::spawn(move || {
        run(&make, Box::new(demux), Arc::default(), &received, |out| {
            let _ = said.send(out);
        });
    });
    let next =
        |wait: u64| heard.recv_timeout(Duration::from_secs(wait)).map_err(|e| format!("no answer: {e}"));
    let (mut pictures, mut shown) = (None, None);
    // The first frame shows by itself.
    while shown.is_none() {
        match next(10)? {
            Out::Ready { layout, buffers, .. } => pictures = Some((layout, buffers)),
            Out::Show(index) => shown = Some(index),
            Out::NoDecoder(e) | Out::Failed(e) => return Err(e),
            _ => {}
        }
    }
    let (layout, buffers) = pictures.ok_or("a frame with no buffers")?;
    for frame in frames {
        let asked = Instant::now();
        commands.send(Command::SeekExactly(frame)).map_err(|e| e.to_string())?;
        let index = loop {
            match next(10)? {
                Out::Show(index) => break index,
                Out::NoDecoder(e) | Out::Failed(e) => return Err(e),
                _ => {}
            }
        };
        println!("frame {frame}: {:.0} ms", asked.elapsed().as_secs_f64() * 1e3);
        // As the compositor does: the last one's given back once there's another.
        if let Some(old) = shown.replace(index) {
            commands.send(Command::Release(old)).map_err(|e| e.to_string())?;
        }
        let (stride, chroma) = (layout.stride as usize, layout.chroma_offset as usize);
        let (width, height) = (layout.width as usize, layout.height as usize);
        let map = Mapped::map(&buffers[index as usize], chroma + stride * (height / 2))?;
        let picture = map.to_vec();
        let rows =
            picture.chunks(stride).take(height).chain(picture[chroma..].chunks(stride).take(height / 2));
        let tight: Vec<u8> = rows.flat_map(|r| &r[..width]).copied().collect();
        std::fs::write(format!("{to}-{frame}.nv12"), tight).map_err(|e| e.to_string())?;
    }
    drop(commands);
    player.join().map_err(|_| "the player panicked".to_owned())
}
