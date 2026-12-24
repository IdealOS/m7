//! Installing the voices from the device itself: what `tools/install-voices`
//! does from a Mac, done by speechd when an app asks (Voice Lab's Install
//! button), so a reflashed device can get its voices back on its own.
//!
//! The same five archives, from the same sherpa-onnx releases on GitHub, are
//! streamed straight through bzip2 and tar, and only the files speechd reads
//! are kept (as [`voices`](crate::voices) and [`listen`](crate::listen) lay
//! them out). Nothing is saved but those files, so no archive ever sits on the
//! disk.
//!
//! Each archive's SHA-256 is checked over every byte as it streams by, and its
//! size must be the one below. The files go into a new directory beside the
//! voices directory (`/data/voices.new`), which is swapped in only once every
//! archive has checked out, so a bad or cut-off download leaves the voices
//! there untouched and speechd never sees half of them.
//!
//! The URLs, sums and sizes must stay the same as `tools/install-voices`'s.

use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use protocol::progress::Progress;
use sha2::{Digest, Sha256};

/// The sherpa-onnx release the runtime comes from (see `tools/install-voices`).
pub const VERSION: &str = "v1.13.8";

const RELEASES: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download";

/// One archive to fetch, and what to keep from it.
#[derive(Debug, Clone, Copy)]
pub struct Archive {
    /// What it is, to show while it's fetched.
    pub name: &'static str,
    /// Its path under [`RELEASES`].
    pub path: &'static str,
    pub sha256: &'static str,
    /// Its size in bytes.
    pub size: u64,
    /// What to keep: a path in the archive (after its top directory), a file or
    /// a directory, and where it goes under the voices directory.
    pub keep: &'static [(&'static str, &'static str)],
}

impl Archive {
    pub fn url(&self) -> String {
        format!("{RELEASES}/{}", self.path)
    }
}

/// The runtime: sherpa-onnx's C library and the one it needs, and its recognizer
/// (which finds that one beside it), for the machine speechd runs on.
const fn runtime(path: &'static str, sha256: &'static str, size: u64) -> Archive {
    Archive {
        name: "the speech runtime",
        path,
        sha256,
        size,
        keep: &[
            ("bin/sherpa-onnx-offline", "runtime/sherpa-onnx-offline"),
            // One of each pair is in an archive: .so for Linux, .dylib for a Mac.
            ("lib/libsherpa-onnx-c-api.so", "runtime/libsherpa-onnx-c-api.so"),
            ("lib/libonnxruntime.so", "runtime/libonnxruntime.so"),
            ("lib/libsherpa-onnx-c-api.dylib", "runtime/libsherpa-onnx-c-api.dylib"),
            ("lib/libonnxruntime.dylib", "runtime/libonnxruntime.dylib"),
        ],
    }
}

/// The runtime for this machine, if sherpa-onnx makes one.
pub fn runtime_archive() -> Option<Archive> {
    if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some(runtime(
            "v1.13.8/sherpa-onnx-v1.13.8-linux-aarch64-shared-cpu.tar.bz2",
            "4e3734f82bc1379fd91f219f5869c7e9d03b7a4f7561907d8abca4849c51a789",
            28_091_778,
        ))
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(runtime(
            "v1.13.8/sherpa-onnx-v1.13.8-linux-x64-shared.tar.bz2",
            "c0bdb7907d3a74bba1d55d22bf4d9fa75586cf1530614ebe88a27b9118e015c4",
            28_156_791,
        ))
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some(runtime(
            "v1.13.8/sherpa-onnx-v1.13.8-osx-arm64-shared.tar.bz2",
            "b10e5c7e2c30ea03de9c442655d14860d9edc475c6251d58a8f5f06e913a1d56",
            20_314_448,
        ))
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        Some(runtime(
            "v1.13.8/sherpa-onnx-v1.13.8-osx-x64-shared.tar.bz2",
            "54aad64acee9d2d596535a6080d6f22602a720af5460e1d50461b1e1b06bee40",
            22_846_038,
        ))
    } else {
        None
    }
}

/// The voices and recognizers, the same on every machine.
pub const MODELS: &[Archive] = &[
    Archive {
        name: "Piper",
        path: "tts-models/vits-piper-en_US-lessac-medium.tar.bz2",
        sha256: "9e3febfacf0abf4270172d2958bcec246032b7e88efc2720840cc80c93de334e",
        size: 67_230_653,
        keep: &[
            ("en_US-lessac-medium.onnx", "piper-lessac-medium/en_US-lessac-medium.onnx"),
            ("tokens.txt", "piper-lessac-medium/tokens.txt"),
            ("espeak-ng-data", "piper-lessac-medium/espeak-ng-data"),
            ("MODEL_CARD", "piper-lessac-medium/MODEL_CARD"),
        ],
    },
    Archive {
        name: "Kitten nano",
        path: "tts-models/kitten-nano-en-v0_8-fp32.tar.bz2",
        sha256: "16092117bfe591ddcd58d078e1454603b8e1caea46f85653b2c2efae76bd883e",
        size: 63_815_222,
        keep: &[
            ("model.fp32.onnx", "kitten-nano/model.fp32.onnx"),
            ("voices.bin", "kitten-nano/voices.bin"),
            ("tokens.txt", "kitten-nano/tokens.txt"),
            ("espeak-ng-data", "kitten-nano/espeak-ng-data"),
            ("LICENSE", "kitten-nano/LICENSE"),
        ],
    },
    Archive {
        name: "Moonshine v2 tiny",
        path: "asr-models/sherpa-onnx-moonshine-tiny-en-quantized-2026-02-27.tar.bz2",
        sha256: "9ec31b342d8fa3240c3b81b8f82e1cf7e3ac467c93ca5a999b741d5887164f8d",
        size: 29_858_559,
        keep: &[
            ("encoder_model.ort", "moonshine-v2-tiny/encoder_model.ort"),
            ("decoder_model_merged.ort", "moonshine-v2-tiny/decoder_model_merged.ort"),
            ("tokens.txt", "moonshine-v2-tiny/tokens.txt"),
            ("LICENSE", "moonshine-v2-tiny/LICENSE"),
            ("test_wavs/0.wav", "clips/jfk.wav"),
        ],
    },
    Archive {
        name: "Moonshine v2 base",
        path: "asr-models/sherpa-onnx-moonshine-base-en-quantized-2026-02-27.tar.bz2",
        sha256: "43232c1d13013d37317163baec3135bd771a186a4356f28c889bab453bb0e891",
        size: 111_266_225,
        keep: &[
            ("encoder_model.ort", "moonshine-v2-base/encoder_model.ort"),
            ("decoder_model_merged.ort", "moonshine-v2-base/decoder_model_merged.ort"),
            ("tokens.txt", "moonshine-v2-base/tokens.txt"),
            ("LICENSE", "moonshine-v2-base/LICENSE"),
        ],
    },
];

/// Every archive to fetch on this machine: the runtime first.
pub fn archives() -> Option<Vec<Archive>> {
    let mut all = vec![runtime_archive()?];
    all.extend_from_slice(MODELS);
    Some(all)
}

/// Why installing stopped.
#[derive(Debug)]
pub enum Failed {
    /// Asked to stop.
    Stopped,
    Error(String),
}

impl From<String> for Failed {
    fn from(why: String) -> Self {
        Failed::Error(why)
    }
}

/// Opens an archive to read: from the web, or (in tests) from anywhere.
pub trait Source: Send + Sync {
    fn open(&self, archive: &Archive) -> Result<Box<dyn Read + Send>, String>;
}

/// Fetches from GitHub over HTTPS (redirects followed, to its file servers).
pub struct Web {
    agent: ureq::Agent,
}

impl Default for Web {
    fn default() -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            // The biggest archive at a slow 1 MB/s takes six minutes.
            .timeout_recv_body(Some(Duration::from_secs(60 * 60)))
            .user_agent("idealos-speechd")
            .build()
            .into();
        Web { agent }
    }
}

impl Source for Web {
    fn open(&self, archive: &Archive) -> Result<Box<dyn Read + Send>, String> {
        let url = archive.url();
        let response = self.agent.get(&url).call().map_err(|e| format!("couldn't fetch {url}: {e}"))?;
        Ok(Box::new(response.into_body().into_reader()))
    }
}

/// Reads an archive, hashing every byte, counting them for progress, and
/// stopping when asked or when there's more than its size.
struct Checked<'a, R> {
    inner: R,
    hash: Sha256,
    read: u64,
    size: u64,
    stop: &'a AtomicBool,
    on_read: &'a mut dyn FnMut(u64),
}

impl<R: Read> Read for Checked<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.stop.load(Ordering::Relaxed) {
            // Not ErrorKind::Interrupted, which readers retry.
            return Err(io::Error::other("stopped"));
        }
        let n = self.inner.read(buf)?;
        self.hash.update(&buf[..n]);
        self.read += n as u64;
        if self.read > self.size {
            return Err(io::Error::other(format!("it's bigger than {} bytes", self.size)));
        }
        (self.on_read)(n as u64);
        Ok(n)
    }
}

/// Where an entry at `rel` (its path after the archive's top directory) goes
/// under `dest`, if it's one to keep.
fn kept(keep: &[(&str, &str)], rel: &Path) -> Option<PathBuf> {
    // Nothing that climbs out, or starts anywhere but here.
    if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    keep.iter().find_map(|(from, to)| {
        let rest = rel.strip_prefix(from).ok()?;
        Some(if rest.as_os_str().is_empty() { PathBuf::from(to) } else { Path::new(to).join(rest) })
    })
}

/// Stream `archive` from `source` into `dest`, keeping what it says to keep,
/// telling `on_read` of each run of bytes read.
fn unpack(
    source: &dyn Source,
    archive: &Archive,
    dest: &Path,
    stop: &AtomicBool,
    on_read: &mut dyn FnMut(u64),
) -> Result<(), Failed> {
    let reader = source.open(archive)?;
    let mut checked =
        Checked { inner: reader, hash: Sha256::new(), read: 0, size: archive.size, stop, on_read };
    let what = archive.path.rsplit('/').next().unwrap_or(archive.path);
    let bad = |e: io::Error| {
        if stop.load(Ordering::Relaxed) {
            Failed::Stopped
        } else {
            Failed::Error(format!("couldn't read {what}: {e}"))
        }
    };
    {
        let mut tar = tar::Archive::new(bzip2::read::MultiBzDecoder::new(&mut checked));
        for entry in tar.entries().map_err(bad)? {
            let mut entry = entry.map_err(bad)?;
            let path = entry.path().map_err(bad)?.into_owned();
            // Past the archive's own top directory.
            let rel: PathBuf = path.components().skip(1).collect();
            let Some(to) = kept(archive.keep, &rel) else { continue };
            let to = dest.join(to);
            let kind = entry.header().entry_type();
            if kind.is_dir() {
                fs::create_dir_all(&to).map_err(|e| format!("couldn't make {}: {e}", to.display()))?;
            } else if kind.is_file() {
                let mode = entry.header().mode().unwrap_or(0o644);
                if let Some(parent) = to.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("couldn't make {}: {e}", parent.display()))?;
                }
                let mut out =
                    File::create(&to).map_err(|e| format!("couldn't write {}: {e}", to.display()))?;
                io::copy(&mut entry, &mut out).map_err(bad)?;
                // Readable by the runtime's sandbox user; programs runnable.
                let mode = if mode & 0o111 != 0 { 0o755 } else { 0o644 };
                fs::set_permissions(&to, fs::Permissions::from_mode(mode))
                    .map_err(|e| format!("couldn't set {}'s mode: {e}", to.display()))?;
            }
        }
    }
    // The rest (tar's padding, bzip2's end) is part of the sum too.
    io::copy(&mut checked, &mut io::sink()).map_err(bad)?;
    if checked.read != archive.size {
        return Err(Failed::Error(format!("{what} ended at {} of {} bytes", checked.read, archive.size)));
    }
    let sum: String = checked.hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if sum != archive.sha256 {
        return Err(Failed::Error(format!("{what} has SHA-256 {sum}, not {}", archive.sha256)));
    }
    Ok(())
}

/// `voices` with `suffix` added to its name: `/data/voices.new`.
fn beside(voices: &Path, suffix: &str) -> PathBuf {
    let mut name = voices.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    voices.with_file_name(name)
}

fn remove(dir: &Path) -> Result<(), String> {
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            Err(format!("couldn't remove {}: {e}", dir.display()))
        }
        _ => Ok(()),
    }
}

/// Fetch `archives` from `source` into a new directory and swap it in for
/// `voices`, telling `progress` how many of all their bytes have been read and
/// which one is under way.
pub fn install(
    source: &dyn Source,
    archives: &[Archive],
    voices: &Path,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<(), Failed> {
    let new = beside(voices, ".new");
    let old = beside(voices, ".old");
    remove(&new)?;
    fs::create_dir_all(&new).map_err(|e| format!("couldn't make {}: {e}", new.display()))?;
    let fetched = (|| {
        let total: u64 = archives.iter().map(|a| a.size).sum();
        let mut done = 0;
        for a in archives {
            let step = format!("Fetching {}", a.name);
            progress(Progress::bytes(done, Some(total)).with_step(&step));
            unpack(source, a, &new, stop, &mut |n| {
                done += n;
                progress(Progress::bytes(done, Some(total)).with_step(&step));
            })?;
        }
        fs::write(new.join("runtime/VERSION"), format!("{VERSION}\n"))
            .map_err(|e| format!("couldn't write the runtime's VERSION: {e}"))?;
        fs::set_permissions(&new, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("couldn't set {}'s mode: {e}", new.display()))?;
        Ok::<_, Failed>(())
    })();
    if let Err(e) = fetched {
        let _ = remove(&new);
        return Err(e);
    }
    // Swap it in: the voices there (if any) step aside, then go.
    remove(&old)?;
    if voices.exists() {
        fs::rename(voices, &old).map_err(|e| format!("couldn't move {} aside: {e}", voices.display()))?;
    }
    if let Err(e) = fs::rename(&new, voices) {
        let _ = fs::rename(&old, voices);
        return Err(Failed::Error(format!("couldn't put the voices in {}: {e}", voices.display())));
    }
    if let Err(e) = remove(&old) {
        log::warn!("speechd: the voices are in, but {e}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Archives made here, served from memory.
    struct Fake(HashMap<&'static str, Vec<u8>>);

    impl Source for Fake {
        fn open(&self, archive: &Archive) -> Result<Box<dyn Read + Send>, String> {
            let bytes = self.0.get(archive.path).ok_or("no such archive")?.clone();
            Ok(Box::new(io::Cursor::new(bytes)))
        }
    }

    /// A .tar.bz2 of `files` (path, contents, mode) under the top directory `top`.
    fn tarball(top: &str, files: &[(&str, &str, u32)]) -> Vec<u8> {
        let mut tar = tar::Builder::new(Vec::new());
        for (path, body, mode) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(body.len() as u64);
            h.set_mode(*mode);
            h.set_cksum();
            tar.append_data(&mut h, format!("{top}/{path}"), body.as_bytes()).unwrap();
        }
        let raw = tar.into_inner().unwrap();
        let mut bz = bzip2::read::BzEncoder::new(&raw[..], bzip2::Compression::fast());
        let mut out = Vec::new();
        bz.read_to_end(&mut out).unwrap();
        out
    }

    fn sha(bytes: &[u8]) -> &'static str {
        let s: String = Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
        Box::leak(s.into_boxed_str())
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("speechd-install-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// A runtime and a voice, as small archives, and a source serving them.
    fn small() -> (Vec<Archive>, Fake) {
        let rt = tarball(
            "sherpa",
            &[
                ("lib/libsherpa-onnx-c-api.so", "library", 0o755),
                ("bin/sherpa-onnx-offline", "asr", 0o755),
                ("bin/something-else", "no", 0o755),
                ("lib/big.a", "no", 0o644),
            ],
        );
        let voice = tarball(
            "vits",
            &[
                ("model.onnx", "model", 0o600),
                ("espeak-ng-data/en_dict", "dict", 0o644),
                ("espeak-ng-data/voices/en", "en", 0o644),
                ("README", "no", 0o644),
            ],
        );
        let archives = vec![
            Archive {
                name: "the runtime",
                path: "rt.tar.bz2",
                sha256: sha(&rt),
                size: rt.len() as u64,
                keep: &[
                    ("bin/sherpa-onnx-offline", "runtime/sherpa-onnx-offline"),
                    ("lib/libsherpa-onnx-c-api.so", "runtime/libsherpa-onnx-c-api.so"),
                ],
            },
            Archive {
                name: "a voice",
                path: "voice.tar.bz2",
                sha256: sha(&voice),
                size: voice.len() as u64,
                keep: &[("model.onnx", "v/model.onnx"), ("espeak-ng-data", "v/espeak-ng-data")],
            },
        ];
        let source = Fake(HashMap::from([("rt.tar.bz2", rt), ("voice.tar.bz2", voice)]));
        (archives, source)
    }

    #[test]
    fn keeps_only_what_it_needs_and_swaps_it_in() {
        let d = dir("ok");
        let voices = d.join("voices");
        fs::create_dir_all(&voices).unwrap();
        fs::write(voices.join("stale"), "old").unwrap();
        let (archives, source) = small();
        let mut parts = Vec::new();
        install(&source, &archives, &voices, &AtomicBool::new(false), &mut |p| parts.push(p)).unwrap();

        let read = |p: &str| fs::read_to_string(voices.join(p)).unwrap();
        assert_eq!(read("runtime/libsherpa-onnx-c-api.so"), "library");
        assert_eq!(read("runtime/sherpa-onnx-offline"), "asr");
        assert_eq!(read("runtime/VERSION"), "v1.13.8\n");
        assert_eq!(read("v/model.onnx"), "model");
        assert_eq!(read("v/espeak-ng-data/voices/en"), "en");
        assert!(!voices.join("stale").exists(), "the old voices are gone");
        assert!(!voices.join("runtime/something-else").exists());
        assert!(!d.join("voices.new").exists() && !d.join("voices.old").exists());
        let mode = |p: &str| fs::metadata(voices.join(p)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode("runtime/libsherpa-onnx-c-api.so"), 0o755);
        assert_eq!(mode("v/model.onnx"), 0o644, "readable by the sandboxed runtime");

        let total: u64 = archives.iter().map(|a| a.size).sum();
        let last = parts.last().unwrap();
        assert_eq!((last.done, last.total), (total, Some(total)));
        assert_eq!(parts[0].step.as_deref(), Some("Fetching the runtime"));
        assert!(parts.iter().any(|p| p.step.as_deref() == Some("Fetching a voice")));
        assert!(parts.windows(2).all(|w| w[0].done <= w[1].done));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_bad_sum_leaves_the_voices_there_alone() {
        let d = dir("bad");
        let voices = d.join("voices");
        fs::create_dir_all(&voices).unwrap();
        fs::write(voices.join("kept"), "yes").unwrap();
        let (mut archives, source) = small();
        archives[1].sha256 = "00";
        let e = install(&source, &archives, &voices, &AtomicBool::new(false), &mut |_| {}).unwrap_err();
        assert!(matches!(&e, Failed::Error(why) if why.contains("SHA-256")), "{e:?}");
        assert_eq!(fs::read_to_string(voices.join("kept")).unwrap(), "yes");
        assert!(!d.join("voices.new").exists());

        // Nor one longer or shorter than it should be.
        let (mut archives, source) = small();
        archives[0].size -= 1;
        let e = install(&source, &archives, &voices, &AtomicBool::new(false), &mut |_| {}).unwrap_err();
        assert!(matches!(&e, Failed::Error(why) if why.contains("bigger")), "{e:?}");
        let (mut archives, source) = small();
        archives[0].size += 1;
        let e = install(&source, &archives, &voices, &AtomicBool::new(false), &mut |_| {}).unwrap_err();
        assert!(matches!(&e, Failed::Error(why) if why.contains("ended at")), "{e:?}");
        assert_eq!(fs::read_to_string(voices.join("kept")).unwrap(), "yes");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn stops_when_asked() {
        let d = dir("stop");
        let voices = d.join("voices");
        let (archives, source) = small();
        let e = install(&source, &archives, &voices, &AtomicBool::new(true), &mut |_| {}).unwrap_err();
        assert!(matches!(e, Failed::Stopped), "{e:?}");
        assert!(!voices.exists() && !d.join("voices.new").exists());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn keeps_nothing_that_climbs_out() {
        let keep = &[("espeak-ng-data", "v/espeak-ng-data"), ("a", "v/a")];
        assert_eq!(kept(keep, Path::new("espeak-ng-data/x")), Some(PathBuf::from("v/espeak-ng-data/x")));
        assert_eq!(kept(keep, Path::new("a")), Some(PathBuf::from("v/a")));
        assert_eq!(kept(keep, Path::new("ab")), None, "a prefix of a name isn't a match");
        assert_eq!(kept(keep, Path::new("espeak-ng-data/../../etc/passwd")), None);
        assert_eq!(kept(keep, Path::new("/a")), None);
    }

    /// The real thing, from GitHub (about 290 MB):
    /// `SPEECHD_INSTALL_DIR=/tmp/v cargo test -p speechd fetches_the_real -- --ignored`.
    #[test]
    #[ignore]
    fn fetches_the_real_archives() {
        let voices =
            PathBuf::from(std::env::var("SPEECHD_INSTALL_DIR").expect("SPEECHD_INSTALL_DIR")).join("voices");
        let mut last = Progress::default();
        install(&Web::default(), &archives().unwrap(), &voices, &AtomicBool::new(false), &mut |p| last = p)
            .unwrap();
        assert!(last.is_complete());
        for v in crate::voices::VOICES {
            assert!(v.installed(&voices), "{}", v.id);
        }
        for r in crate::listen::RECOGNIZERS {
            assert!(r.installed(&voices), "{}", r.id);
        }
        for c in crate::listen::CLIPS {
            assert!(c.path(&voices).exists(), "{}", c.id);
        }
    }

    #[test]
    fn the_archives_match_the_script() {
        let script = include_str!("../../../tools/install-voices");
        for a in MODELS.iter().chain(runtime_archive().as_ref()) {
            assert!(script.contains(a.sha256), "{} isn't in tools/install-voices", a.sha256);
        }
        assert!(script.contains(&format!("VERSION={VERSION}")));
    }
}
