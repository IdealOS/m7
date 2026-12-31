//! Try decoded pictures as the encoder's input, with no copying: read an Annex B file with
//! the Pi's decoder and code each picture again from the dma-buf it's in.
//!
//! cargo run --release -p h264-encoder --example recode -- IN.h264 OUT.h264

#[cfg(target_os = "linux")]
fn main() -> Result<(), String> {
    use std::os::fd::AsFd;
    use std::time::{Duration, Instant};

    use h264_encoder::{Config, Encoder, Frame, Profile};
    use v4l2::{annexb, decoder::Decoder};

    let mut args = std::env::args().skip(1);
    let (from, to) = args.next().zip(args.next()).ok_or("IN.h264 OUT.h264")?;
    let data = std::fs::read(&from).map_err(|e| format!("{from}: {e}"))?;
    let units = annexb::access_units(&data);
    let mut decoder = Decoder::open()?;
    let mut state = None;
    let (mut fed, mut decoded, mut packets) = (0, 0, Vec::new());
    let started = Instant::now();
    while !decoder.finished {
        if started.elapsed() > Duration::from_secs(30) {
            return Err(format!("stalled: {fed} of {} units fed, {decoded} decoded", units.len()));
        }
        while fed < units.len() && decoder.feed(&data[units[fed].clone()], fed as u64)? {
            fed += 1;
        }
        if fed == units.len() && decoder.capture_started {
            decoder.stop()?;
        }
        for event in decoder.events()? {
            println!("after {fed} fed, {decoded} decoded: {event:?}");
            if decoder.capture_started {
                continue;
            }
            let shape = decoder.geometry()?;
            let format = decoder.set_capture_format(&shape, v4l2::PIX_FMT_NV12)?;
            let config = Config {
                width: shape.visible.width,
                height: shape.visible.height,
                fps: 30,
                bitrate: 8_000_000,
                keyframe_every: 30,
                profile: Profile::High,
            };
            println!("{config:?} from {format:?}");
            let buffers = decoder.start_capture_mmap(shape.min_buffers + 2)?;
            let rows = format.sizeimage / format.bytesperline * 2 / 3;
            state = Some((buffers, format.bytesperline, rows, Encoder::open(&config)?));
        }
        let mut idle = true;
        while let Some(picture) = decoder.frame()? {
            let (buffers, stride, rows, encoder) = state.as_mut().ok_or("a picture before its shape")?;
            let fd = buffers[picture.index as usize].as_fd();
            let frame = Frame::DmaBuf { fd, stride: *stride, rows: *rows };
            packets.extend(encoder.encode(frame, picture.stamp, false)?);
            decoder.requeue(picture.index)?;
            decoded += 1;
            idle = false;
        }
        if idle {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    let (.., encoder) = state.ok_or("nothing was decoded")?;
    packets.extend(encoder.finish()?);
    let secs = started.elapsed().as_secs_f64();
    println!(
        "{} units, {decoded} pictures ({} broken), {} packets in {secs:.2} s ({:.1} fps)",
        units.len(),
        decoder.errors,
        packets.len(),
        decoded as f64 / secs
    );
    if packets.len() != units.len() || !packets.iter().map(|p| p.at).eq(0..units.len() as u64) {
        return Err("not every picture came through, in order".into());
    }
    let all: Vec<u8> = packets.into_iter().flat_map(|p| p.data).collect();
    std::fs::write(&to, all).map_err(|e| format!("{to}: {e}"))
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("only on Linux");
}
