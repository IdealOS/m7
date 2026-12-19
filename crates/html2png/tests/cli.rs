//! html2png from the outside: an email with an attached and an inline
//! picture, drawn with each option that changes the picture.

use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

/// Run html2png on `input` with `args`, and the PNG it wrote as (width,
/// height, RGBA).
fn draw(input: &Path, args: &[&str]) -> (u32, u32, Vec<u8>) {
    let dir = std::env::temp_dir().join(format!("html2png-{}-{}", std::process::id(), args.join("_")));
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("out.png");
    let status = Command::new(env!("CARGO_BIN_EXE_html2png"))
        .arg(input)
        .args(["-o", out.to_str().unwrap()])
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "{args:?}");
    let mut reader =
        png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&out).unwrap())).read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    (info.width, info.height, buf[..info.buffer_size()].to_vec())
}

fn pixel(png: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 4] {
    let i = ((y * png.0 + x) * 4) as usize;
    png.2[i..i + 4].try_into().unwrap()
}

#[test]
fn an_email_draws_with_its_attached_picture() {
    let png = draw(&fixture("notes.eml"), &[]);
    assert_eq!(png.0, 600, "email's width");
    assert!(png.1 > 150 && png.1 < 400, "the whole message: {}", png.1);
    // The banner, an attachment by Content-ID, stretched to 120 x 60.
    assert_eq!(pixel(&png, 60, 30), [220, 30, 30, 255]);
    // Page background away from everything.
    assert_eq!(pixel(&png, 590, png.1 - 2), [255, 255, 255, 255]);
    // Some text was drawn: dark pixels under the heading.
    let dark =
        (0..600).flat_map(|x| (70..110).map(move |y| (x, y))).filter(|&(x, y)| pixel(&png, x, y)[0] < 100);
    assert!(dark.count() > 100);
}

#[test]
fn options_change_the_picture() {
    let input = fixture("notes.eml");
    let off = draw(&input, &["--pictures", "off"]);
    assert_ne!(pixel(&off, 60, 30), [220, 30, 30, 255], "a box, not the banner");
    let dark = draw(&input, &["--dark"]);
    let bg = pixel(&dark, 590, dark.1 - 2);
    assert!(bg[0] < 40 && bg[1] < 40 && bg[2] < 40, "dark: {bg:?}");
    let short = draw(&input, &["--height", "50"]);
    assert_eq!((short.0, short.1), (600, 50));
    let twice = draw(&input, &["--scale", "2", "--height", "50", "--width", "300"]);
    assert_eq!((twice.0, twice.1), (600, 100));
    assert_eq!(pixel(&twice, 100, 50), [220, 30, 30, 255], "the banner at 2x");
}

#[test]
fn a_bad_option_or_input_fails_with_a_message() {
    let bad =
        Command::new(env!("CARGO_BIN_EXE_html2png")).args(["--width", "huge", "x.html"]).output().unwrap();
    assert_eq!(bad.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("--width"));
    let missing = Command::new(env!("CARGO_BIN_EXE_html2png")).arg("/no/such/file.html").output().unwrap();
    assert_eq!(missing.status.code(), Some(1));
}
