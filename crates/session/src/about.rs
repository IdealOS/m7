//! `about`: each of the system's binaries and what it was built from, the
//! third-party crates in the build, and the displays plugged in.
//!
//! A binary's build stamp is read off disk, from the ELF section
//! `protocol::build` puts it in, without running the binary: only its headers
//! and that section are read, a few KB, however big the binary is.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use protocol::session::{AboutResult, BINARIES, BinaryInfo, BuildStamp, DisplayInfo};

/// The workspace's lock file, read as session is built: every crate in the build.
const CARGO_LOCK: &str = include_str!("../../../Cargo.lock");

/// Where a deployed binary goes, over the image's (see dev-exec).
const DEPLOYED: &str = "/opt/moxon/bin";

pub fn about() -> AboutResult {
    AboutResult {
        build: protocol::build::stamp(),
        binaries: binaries(&dirs()),
        crates: protocol::build::crates(CARGO_LOCK),
        displays: displays(Path::new("/sys/class/drm")),
    }
}

/// Where to look for the binaries, first first: on a device, a deployed copy
/// over the image's, as dev-exec runs them; elsewhere, beside session.
fn dirs() -> Vec<PathBuf> {
    if Path::new("/usr/libexec/moxon/dev-exec").exists() {
        return vec![DEPLOYED.into(), "/usr/bin".into()];
    }
    std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)).into_iter().collect()
}

fn binaries(dirs: &[PathBuf]) -> Vec<BinaryInfo> {
    BINARIES
        .iter()
        .map(|name| {
            let found = dirs.iter().map(|d| d.join(name)).find(|p| p.is_file());
            let Some(path) = found else {
                return BinaryInfo {
                    name: (*name).into(),
                    path: None,
                    deployed: false,
                    bytes: 0,
                    modified: 0,
                    build: None,
                };
            };
            let meta = std::fs::metadata(&path).ok();
            let modified = meta
                .as_ref()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as i64);
            BinaryInfo {
                name: (*name).into(),
                deployed: path.starts_with(DEPLOYED),
                bytes: meta.map_or(0, |m| m.len()),
                modified,
                build: stamp_of(&path),
                path: Some(path.display().to_string()),
            }
        })
        .collect()
}

/// The build stamp in an ELF binary's `protocol::build::SECTION`, if it has one.
fn stamp_of(path: &Path) -> Option<BuildStamp> {
    let mut f = File::open(path).ok()?;
    let bytes = elf_section(&mut f, protocol::build::SECTION)
        .or_else(|| elf_section(&mut f, protocol::build::OLD_SECTION))?;
    serde_json::from_slice(&bytes).ok()
}

/// `size` bytes from `offset` in `f`, if there are no more than `most`.
fn read_at(f: &mut (impl Read + Seek), offset: u64, size: u64, most: u64) -> Option<Vec<u8>> {
    if size > most {
        return None;
    }
    let mut out = vec![0u8; size as usize];
    f.seek(SeekFrom::Start(offset)).ok()?;
    f.read_exact(&mut out).ok()?;
    Some(out)
}

/// The contents of section `name` of a 64-bit little-endian ELF file.
fn elf_section(f: &mut (impl Read + Seek), name: &str) -> Option<Vec<u8>> {
    let mut h = [0u8; 64];
    f.read_exact(&mut h).ok()?;
    // ELF magic, 64-bit, little-endian.
    if &h[..4] != b"\x7fELF" || h[4] != 2 || h[5] != 1 {
        return None;
    }
    let u16_at = |b: &[u8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]) as usize;
    let u32_at = |b: &[u8], i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as usize;
    let u64_at = |b: &[u8], i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    let (shoff, shentsize, shnum, shstrndx) =
        (u64_at(&h, 0x28), u16_at(&h, 0x3a), u16_at(&h, 0x3c), u16_at(&h, 0x3e));
    if shentsize < 64 || shnum == 0 || shnum > 4096 || shstrndx >= shnum {
        return None;
    }
    let mut table = vec![0u8; shentsize * shnum];
    f.seek(SeekFrom::Start(shoff)).ok()?;
    f.read_exact(&mut table).ok()?;
    let section = |i: usize| &table[i * shentsize..(i + 1) * shentsize];
    let read = |f: &mut _, s: &[u8], most| read_at(f, u64_at(s, 0x18), u64_at(s, 0x20), most);
    let names = read(f, section(shstrndx), 1 << 20)?;
    (0..shnum)
        .find_map(|i| {
            let s = section(i);
            let at = u32_at(s, 0);
            let end = names.get(at..)?.iter().position(|&b| b == 0)? + at;
            (&names[at..end] == name.as_bytes()).then_some(s)
        })
        .and_then(|s| read(f, s, 64 * 1024))
}

/// The displays plugged in, from DRM's connectors under `root`
/// (/sys/class/drm): each `card*-*` whose `status` is `connected`.
fn displays(root: &Path) -> Vec<DisplayInfo> {
    let Ok(entries) = std::fs::read_dir(root) else { return Vec::new() };
    let mut out: Vec<DisplayInfo> = entries
        .flatten()
        .filter_map(|e| {
            let file = e.file_name().to_string_lossy().into_owned();
            let connector = file.split_once('-').filter(|(card, _)| card.starts_with("card"))?.1.to_owned();
            let dir = e.path();
            if std::fs::read_to_string(dir.join("status")).ok()?.trim() != "connected" {
                return None;
            }
            let mode = std::fs::read_to_string(dir.join("modes"))
                .ok()
                .and_then(|m| m.lines().next().map(str::to_owned));
            let name = std::fs::read(dir.join("edid")).ok().and_then(|e| edid_name(&e));
            Some(DisplayInfo { connector, name, mode })
        })
        .collect();
    out.sort_by(|a, b| a.connector.cmp(&b.connector));
    out
}

/// A display's name from its EDID: the monitor name descriptor (tag 0xFC) in
/// the base block, or else its maker's three-letter code and product number.
fn edid_name(edid: &[u8]) -> Option<String> {
    if edid.len() < 128 || edid[..8] != [0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0] {
        return None;
    }
    for at in [54, 72, 90, 108] {
        let d = &edid[at..at + 18];
        if d[..3] == [0, 0, 0] && d[3] == 0xfc {
            let text: String = d[5..].iter().take_while(|&&b| b != 0x0a).map(|&b| b as char).collect();
            let text = text.trim();
            if !text.is_empty() {
                return Some(text.to_owned());
            }
        }
    }
    let id = u16::from_be_bytes([edid[8], edid[9]]);
    let letter = |shift: u16| (b'A' - 1 + ((id >> shift) & 0x1f) as u8) as char;
    let product = u16::from_le_bytes([edid[10], edid[11]]);
    Some(format!("{}{}{} {product:04X}", letter(10), letter(5), letter(0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal EDID: the header, a maker code, and a monitor name descriptor.
    fn edid(name: Option<&str>) -> Vec<u8> {
        let mut e = vec![0u8; 128];
        e[..8].copy_from_slice(&[0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0]);
        // "DEL": D=4, E=5, L=12.
        e[8..10].copy_from_slice(&((4u16 << 10) | (5 << 5) | 12).to_be_bytes());
        e[10..12].copy_from_slice(&0xa0b1u16.to_le_bytes());
        if let Some(n) = name {
            e[54 + 3] = 0xfc;
            let mut text = n.as_bytes().to_vec();
            text.push(0x0a);
            text.resize(13, b' ');
            e[54 + 5..54 + 18].copy_from_slice(&text);
        }
        e
    }

    #[test]
    fn names_a_display_from_its_edid() {
        assert_eq!(edid_name(&edid(Some("DELL U2720Q"))).as_deref(), Some("DELL U2720Q"));
        assert_eq!(edid_name(&edid(None)).as_deref(), Some("DEL A0B1"));
        assert_eq!(edid_name(&[0; 64]), None);
    }

    #[test]
    fn lists_connected_displays_from_drm() {
        let root = std::env::temp_dir().join(format!("session-drm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (dir, status) in [("card1-HDMI-A-1", "connected"), ("card1-HDMI-A-2", "disconnected")] {
            let d = root.join(dir);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("status"), format!("{status}\n")).unwrap();
            std::fs::write(d.join("modes"), "3840x2160\n1920x1080\n").unwrap();
            std::fs::write(d.join("edid"), edid(Some("DELL U2720Q"))).unwrap();
        }
        std::fs::create_dir_all(root.join("card1")).unwrap();
        let found = displays(&root);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(
            found,
            [DisplayInfo {
                connector: "HDMI-A-1".into(),
                name: Some("DELL U2720Q".into()),
                mode: Some("3840x2160".into()),
            }]
        );
    }

    #[test]
    fn lists_the_crates_session_was_built_with() {
        let real = protocol::build::crates(CARGO_LOCK);
        assert!(real.iter().any(|c| c.name == "serde"));
        assert!(!real.iter().any(|c| c.name == "session"), "the workspace's own crates aren't listed");
    }

    #[test]
    fn reads_a_binarys_build_stamp_without_running_it() {
        // This test binary links protocol (through session) and keeps the stamp.
        protocol::build::keep();
        let me = std::env::current_exe().unwrap();
        if cfg!(target_os = "linux") {
            assert_eq!(stamp_of(&me), Some(protocol::build::stamp()));
        }
        assert_eq!(stamp_of(Path::new("/nonexistent")), None);
    }
}
