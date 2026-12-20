//! Installing the language model from the device itself: `install_model`
//! fetches it from its GitHub release into the models directory's `llm`, so a
//! new or reflashed device can get it with a click.
//!
//! It's streamed to a hidden `.part` file beside where it goes, its SHA-256
//! checked over every byte and its size checked, then renamed into place, so a
//! cut-off or bad download never looks like a model.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use protocol::progress::Progress;
use sha2::{Digest, Sha256};

/// A model to fetch.
#[derive(Debug, Clone, Copy)]
pub struct Download {
    /// What it is, to show while it's fetched.
    pub name: &'static str,
    pub url: &'static str,
    /// Its file name in the models directory's `llm`.
    pub file: &'static str,
    pub sha256: &'static str,
    /// Its size in bytes.
    pub size: u64,
}

/// The model IdealOS uses: Qwen3.5-0.8B fine-tuned (in IdealOS/model-training)
/// to sort mail and write SQL, at 4 bits.
pub const MODEL: Download = Download {
    name: "idealos-0.8b",
    url: "https://github.com/IdealOS/m7/releases/download/llm-idealos-0.8b-v1/idealos-0.8b-q4_0.gguf",
    file: "idealos-0.8b-q4_0.gguf",
    sha256: "d93860a9f68cb4f8732fbe921b4c56646f02dfb3b7afdcb8aa47807012f47b01",
    size: 501_450_368,
};

/// Where to fetch a model from, and which.
#[derive(Clone)]
pub struct Installer {
    pub source: std::sync::Arc<dyn Source>,
    pub download: Download,
}

impl Default for Installer {
    fn default() -> Self {
        Installer { source: std::sync::Arc::new(Web::default()), download: MODEL }
    }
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

/// Opens a download to read: from the web, or (in tests) from anywhere.
pub trait Source: Send + Sync {
    fn open(&self, download: &Download) -> Result<Box<dyn Read + Send>, String>;
}

/// Fetches over HTTPS (redirects followed, to GitHub's file servers).
pub struct Web {
    agent: ureq::Agent,
}

impl Default for Web {
    fn default() -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            // 500 MB at a slow 1 MB/s takes over eight minutes.
            .timeout_recv_body(Some(Duration::from_secs(2 * 60 * 60)))
            .user_agent("idealos-modeld")
            .build()
            .into();
        Web { agent }
    }
}

impl Source for Web {
    fn open(&self, download: &Download) -> Result<Box<dyn Read + Send>, String> {
        let response = self
            .agent
            .get(download.url)
            .call()
            .map_err(|e| format!("couldn't fetch {}: {e}", download.url))?;
        Ok(Box::new(response.into_body().into_reader()))
    }
}

/// Where `download` goes in `models`.
pub fn path(models: &Path, download: &Download) -> PathBuf {
    models.join(crate::llm::DIR).join(download.file)
}

/// Fetch `download` from `source` into `models`' `llm` directory, telling
/// `progress` how many bytes have come. Answers where it went.
pub fn install(
    source: &dyn Source,
    download: &Download,
    models: &Path,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<PathBuf, Failed> {
    let dir = models.join(crate::llm::DIR);
    fs::create_dir_all(&dir).map_err(|e| format!("couldn't make {}: {e}", dir.display()))?;
    let to = dir.join(download.file);
    // Hidden, and not .gguf, so it's never taken for a model.
    let part = dir.join(format!(".{}.part", download.file));
    let fetched = fetch(source, download, &part, stop, progress);
    if let Err(e) = fetched {
        let _ = fs::remove_file(&part);
        return Err(e);
    }
    fs::rename(&part, &to).map_err(|e| {
        let _ = fs::remove_file(&part);
        format!("couldn't put the model in {}: {e}", to.display())
    })?;
    Ok(to)
}

fn fetch(
    source: &dyn Source,
    download: &Download,
    part: &Path,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<(), Failed> {
    let step = format!("Fetching {}", download.name);
    progress(Progress::bytes(0, Some(download.size)).with_step(&step));
    let mut from = source.open(download)?;
    let mut out = File::create(part).map_err(|e| format!("couldn't write {}: {e}", part.display()))?;
    let mut hash = Sha256::new();
    let mut read = 0u64;
    let mut buf = vec![0; 256 * 1024];
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(Failed::Stopped);
        }
        let n = match from.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(Failed::Error(format!("couldn't read the model: {e}"))),
        };
        read += n as u64;
        if read > download.size {
            return Err(Failed::Error(format!("the model is bigger than {} bytes", download.size)));
        }
        hash.update(&buf[..n]);
        out.write_all(&buf[..n]).map_err(|e| format!("couldn't write {}: {e}", part.display()))?;
        progress(Progress::bytes(read, Some(download.size)).with_step(&step));
    }
    if read != download.size {
        return Err(Failed::Error(format!("the model ended at {read} of {} bytes", download.size)));
    }
    let sum: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if sum != download.sha256 {
        return Err(Failed::Error(format!("the model has SHA-256 {sum}, not {}", download.sha256)));
    }
    out.sync_all().map_err(|e| format!("couldn't write {}: {e}", part.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Bytes(Vec<u8>);

    impl Source for Bytes {
        fn open(&self, _: &Download) -> Result<Box<dyn Read + Send>, String> {
            Ok(Box::new(io::Cursor::new(self.0.clone())))
        }
    }

    fn sha(bytes: &[u8]) -> &'static str {
        let s: String = Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
        Box::leak(s.into_boxed_str())
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("modeld-install-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    fn download(body: &[u8]) -> Download {
        Download { name: "test", url: "", file: "t.gguf", sha256: sha(body), size: body.len() as u64 }
    }

    #[test]
    fn a_good_download_lands_and_a_bad_one_leaves_nothing() {
        let body = vec![7u8; 600_000];
        let d = dir("good");
        let stop = AtomicBool::new(false);
        let mut seen = vec![];
        let to = install(&Bytes(body.clone()), &download(&body), &d, &stop, &mut |p| seen.push(p)).unwrap();
        assert_eq!(fs::read(&to).unwrap(), body);
        assert!(seen.len() >= 3, "progress as it came");
        assert_eq!(crate::llm::find_model(&d), Some(to.clone()));

        // Wrong sum, too short, too long, stopped: nothing new, no .part.
        let bad = dir("bad");
        let mut wrong = download(&body);
        wrong.sha256 = "00";
        let mut short = download(&body);
        short.size += 1;
        let mut long = download(&body);
        long.size -= 1;
        for (dl, says) in [(wrong, "SHA-256"), (short, "ended at"), (long, "bigger")] {
            match install(&Bytes(body.clone()), &dl, &bad, &stop, &mut |_| {}) {
                Err(Failed::Error(why)) => assert!(why.contains(says), "{why}"),
                other => panic!("{other:?}"),
            }
        }
        let stopped = AtomicBool::new(true);
        assert!(matches!(
            install(&Bytes(body.clone()), &download(&body), &bad, &stopped, &mut |_| {}),
            Err(Failed::Stopped)
        ));
        assert_eq!(fs::read_dir(bad.join(crate::llm::DIR)).unwrap().count(), 0);
        let _ = fs::remove_dir_all(d);
        let _ = fs::remove_dir_all(bad);
    }
}
