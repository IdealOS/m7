//! [`again`] (`osctl boot again`): on a PC started through EFI, have its firmware start the same
//! thing at the next start, once. Otherwise a PC with Moxon on a USB drive restarts into
//! whatever is first in its boot order, such as the Windows inside.
//!
//! The firmware says which of its boot entries it started from in `BootCurrent`, and
//! starts the one `BootNext` names, a single time, before going by `BootOrder`. So this
//! copies the first to the second. It writes nothing else: no entry, no order.
//!
//! The variables are files in efivarfs, each its attributes (4 bytes) and then its data.
//! The kernel makes the files of variables it doesn't know immutable, as deleting some
//! firmware's own can stop a PC starting for good; `BootNext` isn't among those.
//! The image doesn't mount efivarfs, so nothing else can reach the variables. Here it's
//! mounted for the calling thread alone, and is gone when that ends.

use std::io::{ErrorKind, Write};
use std::path::Path;

/// Kept with the power off, and there both before and after the system starts.
const ATTRIBUTES: u32 = 0x7;
/// The bit of an entry's attributes that says it may be started.
const ACTIVE: u32 = 0x1;

/// The file of the EFI specification's own variable `name`.
fn file(name: &str) -> String {
    format!("{name}-8be4df61-93ca-11d2-aa0d-00e098032b8c")
}

/// Variable `name`'s data in `dir`, or `None` if there's no such variable.
fn read(dir: &Path, name: &str) -> Result<Option<Vec<u8>>, String> {
    match std::fs::read(dir.join(file(name))) {
        Ok(bytes) => match bytes.split_at_checked(4) {
            Some((_, data)) => Ok(Some(data.to_vec())),
            None => Err(format!("{name} has no attributes")),
        },
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("can't read {name}: {e}")),
    }
}

/// Variable `name`'s data as an entry's number.
fn number(dir: &Path, name: &str) -> Result<Option<u16>, String> {
    let Some(data) = read(dir, name)? else { return Ok(None) };
    let bytes = data.try_into().map_err(|_| format!("{name} isn't an entry's number"))?;
    Ok(Some(u16::from_le_bytes(bytes)))
}

/// What the firmware would be told to start next.
enum Next {
    /// The entry this start came from, which isn't chosen yet.
    Choose(u16),
    /// Something's chosen already. What to say about it.
    Chosen(String),
}

/// What's next by the variables at `dir`. An error if the entry this start came from
/// can't be started again.
fn look(dir: &Path) -> Result<Next, String> {
    let this = number(dir, "BootCurrent")?.ok_or("the firmware doesn't say what it started")?;
    let entry = format!("Boot{this:04X}");
    let data = read(dir, &entry)?.ok_or_else(|| format!("the entry it started, {entry}, is gone"))?;
    let attributes = data.first_chunk().map(|b| u32::from_le_bytes(*b));
    if attributes.is_none_or(|a| a & ACTIVE == 0) {
        return Err(format!("the entry it started, {entry}, is turned off"));
    }
    Ok(match number(dir, "BootNext")? {
        Some(next) if next == this => Next::Chosen(format!("The next start is already {entry}.")),
        Some(next) => Next::Chosen(format!("The next start is Boot{next:04X}, chosen before; left alone.")),
        None => Next::Choose(this),
    })
}

/// Whether [`next_is_this`] should work with the variables at `dir`. Writes nothing.
pub fn can_choose(dir: &Path) -> Result<(), String> {
    look(dir).map(|_| ())
}

/// Set `BootNext` to `BootCurrent` in the variables at `dir`, if that's an entry there
/// is and may be started. One already chosen for the next start stays. What it says.
pub fn next_is_this(dir: &Path) -> Result<String, String> {
    let this = match look(dir)? {
        Next::Choose(this) => this,
        Next::Chosen(said) => return Ok(said),
    };
    let entry = format!("Boot{this:04X}");
    // In one write, as efivarfs asks.
    let mut bytes = ATTRIBUTES.to_le_bytes().to_vec();
    bytes.extend(this.to_le_bytes());
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dir.join(file("BootNext")))
        .and_then(|mut f| f.write_all(&bytes))
        .map_err(|e| format!("can't write BootNext: {e}"))?;
    if number(dir, "BootNext")? != Some(this) {
        return Err("the firmware didn't keep BootNext".into());
    }
    Ok(format!("The next start is {entry} again, once."))
}

/// Have the firmware start the same entry next, and return what to say about it. On
/// anything not started through EFI, nothing to do. For a program that ends after this:
/// see [`variables`].
pub fn again() -> Result<String, String> {
    match variables()? {
        Some(dir) => next_is_this(dir),
        None => Ok("Not started through EFI: nothing to set.".into()),
    }
}

/// The folder of the firmware's variables, or `None` on anything not started through EFI.
/// The calling thread, and those it starts later, get mounts of their own to see it in.
/// Using it needs no disk.
pub fn variables() -> Result<Option<&'static Path>, String> {
    if Path::new("/sys/firmware/efi").is_dir() { mounted().map(Some) } else { Ok(None) }
}

/// Mount the variables where this thread alone sees them.
#[cfg(target_os = "linux")]
fn mounted() -> Result<&'static Path, String> {
    const AT: &std::ffi::CStr = c"/sys/firmware/efi/efivars";
    let check = |what: &str, r: libc::c_int| match r {
        0 => Ok(()),
        _ => Err(format!("can't {what}: {}", std::io::Error::last_os_error())),
    };
    let (none, private) = (std::ptr::null(), libc::MS_REC | libc::MS_PRIVATE);
    let flags = libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC;
    // SAFETY: plain system calls on static strings. They change this thread's mounts only.
    unsafe {
        check("get its own mounts (as root?)", libc::unshare(libc::CLONE_NEWNS))?;
        check("keep its mounts to itself", libc::mount(none, c"/".as_ptr(), none, private, none.cast()))?;
        let kind = c"efivarfs".as_ptr();
        check("mount the EFI variables", libc::mount(kind, AT.as_ptr(), kind, flags, none.cast()))?;
    }
    Ok(Path::new("/sys/firmware/efi/efivars"))
}

#[cfg(not(target_os = "linux"))]
fn mounted() -> Result<&'static Path, String> {
    Err("only Linux has the EFI variables as files".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of variables, as (name, attributes, data), and what's in it after.
    struct Vars(std::path::PathBuf);

    impl Vars {
        fn new(name: &str, vars: &[Var]) -> Vars {
            let dir = std::env::temp_dir().join(format!("osctl-efi-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            for (name, data) in vars {
                std::fs::write(dir.join(file(name)), [&[7, 0, 0, 0], *data].concat()).unwrap();
            }
            Vars(dir)
        }

        fn all(&self) -> std::collections::BTreeMap<String, Vec<u8>> {
            std::fs::read_dir(&self.0)
                .unwrap()
                .map(|e| e.unwrap())
                .map(|e| (e.file_name().into_string().unwrap(), std::fs::read(e.path()).unwrap()))
                .collect()
        }
    }

    impl Drop for Vars {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A variable: its name and its data.
    type Var<'a> = (&'a str, &'a [u8]);

    const ORDER: Var = ("BootOrder", &[0, 0, 0x1A, 0]);
    const WINDOWS: Var = ("Boot0000", &[1, 0, 0, 0, 4, 0]);
    const STICK: Var = ("Boot001A", &[1, 0, 0, 0, 4, 0]);
    const FROM_STICK: Var = ("BootCurrent", &[0x1A, 0]);

    #[test]
    fn the_next_start_is_the_entry_this_one_came_from() {
        let vars = Vars::new("next", &[ORDER, WINDOWS, STICK, FROM_STICK]);
        let before = vars.all();
        can_choose(&vars.0).unwrap();
        assert_eq!(vars.all(), before, "only looking");
        assert_eq!(next_is_this(&vars.0).unwrap(), "The next start is Boot001A again, once.");
        let mut after = vars.all();
        assert_eq!(after.remove(&file("BootNext")).unwrap(), [7, 0, 0, 0, 0x1A, 0]);
        assert_eq!(after, before, "nothing else is touched");
        // Asked twice, as `reboot` after the Apps menu's Restart does.
        assert!(next_is_this(&vars.0).unwrap().contains("already Boot001A"));
    }

    #[test]
    fn one_chosen_before_stays() {
        let vars = Vars::new("chosen", &[ORDER, WINDOWS, STICK, FROM_STICK, ("BootNext", &[0, 0])]);
        let before = vars.all();
        assert!(next_is_this(&vars.0).unwrap().contains("Boot0000"));
        assert_eq!(vars.all(), before);
    }

    #[test]
    fn an_entry_that_cant_be_started_is_never_next() {
        let off: Var = ("Boot001A", &[0, 0, 0, 0, 4, 0]);
        let cases: [(&str, &[Var], &str); 6] = [
            ("nothing", &[], "doesn't say"),
            ("not-said", &[ORDER, STICK], "doesn't say"),
            ("gone", &[ORDER, WINDOWS, FROM_STICK], "is gone"),
            ("off", &[ORDER, off, FROM_STICK], "turned off"),
            ("cut-short", &[ORDER, ("Boot001A", &[1]), FROM_STICK], "turned off"),
            ("not-a-number", &[ORDER, STICK, ("BootCurrent", &[0x1A])], "isn't an entry's number"),
        ];
        for (name, with, why) in cases {
            let vars = Vars::new(name, with);
            let before = vars.all();
            let e = next_is_this(&vars.0).unwrap_err();
            assert_eq!(can_choose(&vars.0).unwrap_err(), e);
            assert!(e.contains(why), "{name}: {e}");
            assert_eq!(vars.all(), before, "{name}");
        }
    }
}
