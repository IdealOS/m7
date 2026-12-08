//! Writes the build stamp (see `src/build.rs`): the branch and commit built, and
//! when that commit was made. A device build gets them from
//! `IDEALOS_BUILD_BRANCH`, `IDEALOS_BUILD_COMMIT` and `IDEALOS_BUILD_TIME`
//! (seconds since the epoch), which tools/_vm.sh writes into `build-stamp.env`
//! for Buildroot, since the source it builds from has no `.git`; elsewhere from
//! git. The commit's time rather than the time now, so the stamp (and every
//! crate that uses it) only changes with the commit; when a binary was built is
//! its file's time.

use std::path::{Path, PathBuf};
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    let s = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.status.success() && !s.is_empty()).then_some(s)
}

fn main() {
    for v in ["IDEALOS_BUILD_BRANCH", "IDEALOS_BUILD_COMMIT", "IDEALOS_BUILD_TIME"] {
        println!("cargo:rerun-if-env-changed={v}");
    }
    let env = |v: &str| std::env::var(v).ok().filter(|s| !s.is_empty());
    let mut branch = env("IDEALOS_BUILD_BRANCH");
    let mut commit = env("IDEALOS_BUILD_COMMIT");
    if branch.is_none() || commit.is_none() {
        // Run again when the checkout moves to another commit or branch.
        if let Some(dir) = git(&["rev-parse", "--absolute-git-dir"]) {
            let head = Path::new(&dir).join("HEAD");
            println!("cargo:rerun-if-changed={}", head.display());
            if let Some(r) = std::fs::read_to_string(&head)
                .ok()
                .and_then(|h| h.strip_prefix("ref: ").map(|r| r.trim().to_owned()))
            {
                let common = git(&["rev-parse", "--git-common-dir"])
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from(&dir));
                let common = if common.is_absolute() { common } else { PathBuf::from(&dir).join(common) };
                for base in [PathBuf::from(&dir), common] {
                    let f = base.join(&r);
                    if f.exists() {
                        println!("cargo:rerun-if-changed={}", f.display());
                    }
                }
            }
        } else {
            println!("cargo:rerun-if-changed=build.rs");
        }
        branch = branch.or_else(|| git(&["rev-parse", "--abbrev-ref", "HEAD"]));
        commit = commit.or_else(|| git(&["rev-parse", "--short=10", "HEAD"]));
    }
    let time = env("IDEALOS_BUILD_TIME")
        .or_else(|| git(&["log", "-1", "--format=%ct"]))
        .and_then(|t| t.parse::<i64>().ok())
        .unwrap_or(0);
    let quote =
        |s: &str| s.chars().filter(|c| !c.is_control() && *c != '"' && *c != '\\').collect::<String>();
    let json = format!(
        "{{\"version\":\"{}\",\"branch\":\"{}\",\"commit\":\"{}\",\"committed\":{}}}",
        std::env::var("CARGO_PKG_VERSION").unwrap_or_default(),
        quote(branch.as_deref().unwrap_or("")),
        quote(commit.as_deref().unwrap_or("")),
        time * 1000
    );
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("build_stamp.rs");
    let bytes: Vec<String> = json.bytes().map(|b| b.to_string()).collect();
    std::fs::write(
        out,
        format!(
            "/// The stamp's JSON.\npub const JSON: &str = {json:?};\n/// The same bytes, for the binary's own section.\npub const BYTES: [u8; {}] = [{}];\n",
            json.len(),
            bytes.join(", ")
        ),
    )
    .unwrap();
}
