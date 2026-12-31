//! The build stamp: which branch and commit a binary was built from.
//! Every binary that links bus-client carries it in an ELF section of its own,
//! [`SECTION`], so session can read each one's off disk without running it
//! (`about`, [`crate::session::AboutResult`]).

mod stamp {
    include!(concat!(env!("OUT_DIR"), "/build_stamp.rs"));
}

/// The section the stamp is kept in, in a Linux binary.
pub const SECTION: &str = ".moxon_build";
/// The section in programs built before the rename (#1599), which a device may still run.
pub const OLD_SECTION: &str = ".idealos_build";

/// The stamp, as JSON ([`crate::session::BuildStamp`]).
pub const JSON: &str = stamp::JSON;

/// The stamp in its section. Something must use it for the linker to keep it:
/// [`keep`] does.
#[used]
#[cfg_attr(target_os = "linux", unsafe(link_section = ".moxon_build"))]
static STAMP: [u8; stamp::BYTES.len()] = stamp::BYTES;

/// Keep the stamp in the binary calling this (bus-client calls it as it
/// connects).
pub fn keep() {
    std::hint::black_box(&STAMP);
}

/// This binary's own stamp.
pub fn stamp() -> crate::session::BuildStamp {
    serde_json::from_str(JSON).expect("build.rs writes valid JSON")
}

/// The third-party crates in a Cargo.lock: those from a registry or git (with a
/// `source`), not the workspace's own. Sorted by name, as the lock file is.
pub fn crates(lock: &str) -> Vec<crate::session::CrateInfo> {
    lock.split("[[package]]")
        .skip(1)
        .filter_map(|p| {
            let field = |k: &str| {
                p.lines().find_map(|l| {
                    l.strip_prefix(k)?
                        .trim_start()
                        .strip_prefix('=')?
                        .trim()
                        .strip_prefix('"')?
                        .strip_suffix('"')
                })
            };
            field("source")?;
            Some(crate::session::CrateInfo { name: field("name")?.into(), version: field("version")?.into() })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn lists_only_third_party_crates_from_the_lock_file() {
        let lock = "version = 4\n\n[[package]]\nname = \"anyhow\"\nversion = \"1.0.98\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"x\"\n\n[[package]]\nname = \"audiod\"\nversion = \"0.1.0\"\ndependencies = [\n \"anyhow\",\n]\n";
        assert_eq!(
            super::crates(lock),
            [crate::session::CrateInfo { name: "anyhow".into(), version: "1.0.98".into() }]
        );
    }

    #[test]
    fn the_stamp_is_valid_and_says_the_version() {
        let s = super::stamp();
        assert_eq!(s.version, env!("CARGO_PKG_VERSION"));
        assert!(s.committed >= 0);
    }
}
