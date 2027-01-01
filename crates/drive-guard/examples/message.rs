//! Draw the message to a PNG: `cargo run -p drive-guard --example message out.png [width height]`.

use drive_guard::message::{Fonts, Message, Next, draw};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |i: usize, or| args.get(i).and_then(|a| a.parse().ok()).unwrap_or(or);
    let size = (number(1, 1366), number(2, 768));
    let facts = [
        "Slept 60 minutes. Wake 4 since Moxon started.",
        "Before that the drive answered each time, in 0.2 to 0.4 s; its port was quiet.",
        "This time USB port 2-1 reported: port error as it woke, disconnect after 2 s.",
        "The drive came back after 14 s in the same socket: port 1-1, high-speed.",
    ];
    let lines = [
        "usb 2-1: USB disconnect, device number 2",
        "I/O error, dev sda, sector 2048 op 0x0:(READ) flags 0x0 phys_seg 1 prio class 0",
        "EXT4-fs (sda4): shut down requested (2)",
    ];
    let message = Message {
        usb: true,
        next: Next::MaybeAnother,
        restarting: false,
        facts: facts.map(str::to_owned).to_vec(),
        lines: lines.map(str::to_owned).to_vec(),
    };
    let fonts = Fonts::load().expect("built in");
    let (picture, _) = draw(&fonts, &message, size, Some((size.0 as f32 * 0.6, size.1 as f32 * 0.6)));
    let file = std::fs::File::create(args.first().expect("a file to write")).expect("a file to write");
    let mut png = png::Encoder::new(file, size.0 as u32, size.1 as u32);
    png.set_color(png::ColorType::Rgb);
    let bytes: Vec<u8> = picture.pixels.iter().flat_map(|p| p.to_be_bytes()[1..].to_vec()).collect();
    png.write_header().and_then(|mut w| w.write_image_data(&bytes)).expect("a picture");
}
