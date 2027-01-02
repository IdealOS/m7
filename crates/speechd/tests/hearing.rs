//! Listening with the real recognizer, in its sandbox. It needs the voices, so it
//! runs only when asked: `MOXON_VOICES=DIR cargo test -p speechd --test hearing -- --ignored`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use speechd::listen::{CLIPS, Hearing, Listener, RECOGNIZERS};
use speechd::synth::Runtime;

/// The samples of a 16-bit WAV, at 16 kHz.
fn samples(wav: &Path) -> Vec<f32> {
    let bytes = std::fs::read(wav).unwrap();
    let rate = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
    let data = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
    let all: Vec<f32> = bytes[data..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32_768.0)
        .collect();
    let n = all.len() * 16_000 / rate as usize;
    (0..n).map(|i| all[i * rate as usize / 16_000]).collect()
}

#[test]
#[ignore = "needs the voices installed"]
fn hears_each_utterance_as_its_said() {
    let voices =
        PathBuf::from(std::env::var_os("MOXON_VOICES").expect("MOXON_VOICES is the voices' directory"));
    let scratch = std::env::temp_dir().join(format!("speechd-hears-{}", std::process::id()));
    let speechd = Path::new(env!("CARGO_BIN_EXE_speechd"));
    let clip = samples(&CLIPS[0].path(&voices));
    let runtime = Runtime::running(speechd, voices, scratch.clone(), true);
    let (read, mut write) = std::io::pipe().unwrap();
    let silence = vec![0.0; 16_000];
    let sound: Vec<u8> = [&silence, &clip, &silence, &clip]
        .into_iter()
        .flat_map(|part| part.iter().flat_map(|s: &f32| s.to_le_bytes()))
        .collect();
    let writer = std::thread::spawn(move || write.write_all(&sound).unwrap());
    let mut heard = Vec::new();
    runtime.follow(&RECOGNIZERS[0], read.into(), &AtomicBool::new(false), &mut |h| heard.push(h)).unwrap();
    writer.join().unwrap();
    println!("{heard:#?}");
    assert_eq!(heard[0], Hearing::Ready);
    assert!(heard.contains(&Hearing::Speaking(true)) && heard.contains(&Hearing::Speaking(false)));
    let text: Vec<&str> = heard
        .iter()
        .filter_map(|h| if let Hearing::Heard { text, .. } = h { Some(text.as_str()) } else { None })
        .collect();
    let all = text.join(" ").to_lowercase();
    assert_eq!(all.matches("what you can do for your country").count(), 2, "{all}");
    std::fs::remove_dir_all(&scratch).unwrap();
}
