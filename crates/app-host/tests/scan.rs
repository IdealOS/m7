//! `install::scan`, what `app-host --install DIR` installs: one folder per app id,
//! and never a backup copy that would overwrite the real app.

use std::path::{Path, PathBuf};

use app_host::install::{code_file, plain_folder_name, scan};

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn app(dir: &Path, folder: &str, id: &str) {
    let d = dir.join(folder);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("manifest.json"), format!(r#"{{"id": "{id}", "name": "{folder}"}}"#)).unwrap();
    std::fs::write(d.join("app.js"), "").unwrap();
}

fn names(apps: &[(PathBuf, app_host::install::Manifest)]) -> Vec<String> {
    apps.iter().map(|(p, m)| format!("{}={}", p.file_name().unwrap().to_str().unwrap(), m.id)).collect()
}

#[test]
fn plain_names() {
    for ok in ["inspector", "web", "my-app", "app_2"] {
        assert!(plain_folder_name(ok), "{ok}");
    }
    for bad in ["", "inspector.pre-memory", ".hidden", "-x", "a b", "notes.bak"] {
        assert!(!plain_folder_name(bad), "{bad}");
    }
}

#[test]
fn skips_backups_and_duplicate_ids() {
    let dir = Dir(std::env::temp_dir().join(format!("ah-scan-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    // The 2026-12-03 case: a backup with the real app's id sorts after it.
    app(&dir.0, "inspector", "org.moxon-os.inspector");
    app(&dir.0, "inspector.pre-memory", "org.moxon-os.inspector");
    // Two plain folders with one id: the first by name wins.
    app(&dir.0, "notes", "org.moxon-os.notes");
    app(&dir.0, "notes2", "org.moxon-os.notes");
    app(&dir.0, "web", "org.moxon-os.web");
    // Not an app: no app.js.
    std::fs::create_dir_all(dir.0.join("empty")).unwrap();

    let found = scan(&dir.0).unwrap();
    assert_eq!(
        names(&found.apps),
        ["inspector=org.moxon-os.inspector", "notes=org.moxon-os.notes", "web=org.moxon-os.web"]
    );
    assert_eq!(found.skipped.len(), 2, "{:?}", found.skipped);
    assert!(found.skipped[0].contains("inspector.pre-memory") && found.skipped[0].contains("not a plain"));
    let dup = &found.skipped[1];
    assert!(
        dup.contains("notes2") && dup.contains("org.moxon-os.notes") && dup.ends_with("(that one wins)"),
        "{dup}"
    );
    assert!(dup.contains(&format!("which {} already gives", dir.0.join("notes").display())), "{dup}");
}

/// tools/deploy-to-pi leaves a placeholder app.js beside the sources, for a device
/// whose installer is from before apps ran from them.
#[test]
fn an_apps_sources_win_over_a_bundle_beside_them() {
    let dir = Dir(std::env::temp_dir().join(format!("ah-both-{}", std::process::id())));
    app(&dir.0, "notes", "org.moxon-os.notes");
    let notes = dir.0.join("notes");
    assert_eq!(code_file(&notes), Some(notes.join("app.js")));
    std::fs::write(notes.join("app.wasm"), "").unwrap();
    assert_eq!(code_file(&notes), Some(notes.join("app.wasm")));
    std::fs::write(notes.join("sources.json"), "{}").unwrap();
    assert_eq!(code_file(&notes), Some(notes.join("sources.json")));
}
