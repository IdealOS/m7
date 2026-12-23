//! ocrs in the sandboxed `ocr-worker`, as modeld runs it.
//!
//! The tests that read pages need ocrs's models (about 12 MB, not in the
//! repository): in `MODELD_TEST_MODELS`, or where `tools/install-ocr-models --local`
//! puts them. Without them they say so and pass.

use std::fs::File;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};

use modeld::Ocr;
use modeld::ocr::{Ocrs, WORKER_MEMORY};

fn ocrs(models: &Path) -> Ocrs {
    Ocrs {
        worker: env!("CARGO_BIN_EXE_ocr-worker").into(),
        models: models.into(),
        threads: 2,
        memory: WORKER_MEMORY,
        hold: Default::default(),
    }
}

fn models() -> Option<PathBuf> {
    let dir = std::env::var_os("MODELD_TEST_MODELS").map(PathBuf::from).or_else(|| {
        let home = std::env::var_os("HOME")?;
        Some(PathBuf::from(home).join(".local/share/idealos/models"))
    })?;
    if ocrs(&dir).available().is_ok() {
        Some(dir)
    } else {
        eprintln!(
            "no ocrs models in {}: not reading pages (tools/install-ocr-models --local)",
            dir.display()
        );
        None
    }
}

fn open(path: &Path) -> OwnedFd {
    File::open(path).unwrap().into()
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join(name)
}

#[test]
fn a_scanned_page_is_read() {
    let Some(models) = models() else { return };
    // tests/scan.pdf is a page drawn as a picture, with no text of its own.
    let got = ocrs(&models).read(open(&fixture("scan.pdf")), &[1, 2]);
    let text = got[0].as_ref().expect("page 1 read");
    for line in ["INVOICE 4471", "Harbor Plumbing Supply", "Total due by January 15: 41.20"] {
        assert!(text.contains(line), "{line:?} not in {text:?}");
    }
    assert_eq!(got[1], Err("no such page".into()), "a page past the end fails alone");
}

#[test]
fn what_isnt_a_pdf_fails_every_page() {
    // The worker opens the PDF before it loads a model, so this needs none.
    let dir = std::env::temp_dir().join(format!("modeld-ocr-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let junk = dir.join("junk.pdf");
    std::fs::write(&junk, b"not a pdf at all").unwrap();
    let got = ocrs(&dir).read(open(&junk), &[1, 2, 3]);
    assert_eq!(got, vec![Err("not a PDF it can read".to_owned()); 3]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn missing_models_mean_not_available() {
    let o = ocrs(Path::new("/nowhere"));
    let why = o.available().unwrap_err();
    assert!(why.contains("text-detection.onnx") && why.contains("install-ocr-models"), "{why}");
}
