//! Where a service keeps its files: under `/data` on the device, and under the
//! user's own folders anywhere else (a developer's machine, a test).
//!
//! On the device `/data` is the one writable filesystem; the root is read-only.

use std::path::{Path, PathBuf};

/// The device's writable filesystem.
pub const DATA: &str = "/data";

/// Whether this is the device: Linux, with the image's `/data/etc`.
pub fn on_device() -> bool {
    cfg!(target_os = "linux") && Path::new(DATA).join("etc").is_dir()
}

/// A service's state: `/data/NAME` on the device, else `idealos/NAME` under the
/// user's state folder (`$XDG_STATE_HOME`, or `~/.local/state`, or the temporary
/// folder with no home).
pub fn state(name: &str) -> PathBuf {
    place(on_device(), name, name, state_home())
}

/// A service's data: `/data/DEVICE` on the device, else `idealos/ELSEWHERE` under
/// the user's data folder (`$XDG_DATA_HOME`, or `~/.local/share`). The two differ
/// where the device gives a file a folder of its own: `db/idealos.db` and
/// `idealos.db`.
pub fn data(device: &str, elsewhere: &str) -> PathBuf {
    place(on_device(), device, elsewhere, data_home())
}

/// Make the folder `dir`, and whatever is above it, readable by its owner only.
/// One made before, perhaps by someone else, is made private all the same.
pub fn private_dir(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| format!("{}: {e}", dir.display()))
}

/// The system's own folder in `~/.local/share`, wherever `$XDG_DATA_HOME` is:
/// what a desktop in a folder of its own shares with the rest (wikis, voices).
/// None with no home.
pub fn home_data() -> Option<PathBuf> {
    Some(ours(&PathBuf::from(std::env::var_os("HOME")?).join(".local/share")))
}

fn place(on_device: bool, device: &str, elsewhere: &str, home: PathBuf) -> PathBuf {
    if on_device { Path::new(DATA).join(device) } else { ours(&home).join(elsewhere) }
}

/// The system's folder in `home`: `idealos`, or `moxon` (#1597) where that's the one
/// there is. The old one comes first, so that a new, empty folder never hides it.
fn ours(home: &Path) -> PathBuf {
    let (new, old) = (home.join("moxon"), home.join("idealos"));
    if new.is_dir() && !old.is_dir() { new } else { old }
}

fn state_home() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(std::env::temp_dir)
}

fn data_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| ".".into())).join(".local/share")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn under_data_on_the_device_and_under_the_users_folder_elsewhere() {
        let home = PathBuf::from("/home/me/.local/share");
        assert_eq!(
            place(true, "db/idealos.db", "idealos.db", home.clone()),
            PathBuf::from("/data/db/idealos.db")
        );
        assert_eq!(
            place(false, "db/idealos.db", "idealos.db", home),
            PathBuf::from("/home/me/.local/share/idealos/idealos.db")
        );
        assert_eq!(place(true, "feeds", "feeds", PathBuf::from("/x")), PathBuf::from("/data/feeds"));
    }

    #[test]
    fn the_folder_there_is_used_by_either_name() {
        let home = std::env::temp_dir().join(format!("bus-client-ours-{}", std::process::id()));
        assert_eq!(ours(&home), home.join("idealos"), "neither");
        std::fs::create_dir_all(home.join("moxon")).unwrap();
        assert_eq!(place(false, "voices", "voices", home.clone()), home.join("moxon/voices"));
        std::fs::create_dir_all(home.join("idealos")).unwrap();
        assert_eq!(ours(&home), home.join("idealos"), "the data from before isn't hidden");
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_private_folder_is_its_owners_alone_even_if_it_was_there() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("bus-client-paths-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        private_dir(&dir).unwrap();
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        let inner = dir.join("a/b");
        private_dir(&inner).unwrap();
        assert_eq!(std::fs::metadata(&inner).unwrap().permissions().mode() & 0o777, 0o700);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
