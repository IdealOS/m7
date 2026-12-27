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

fn place(on_device: bool, device: &str, elsewhere: &str, home: PathBuf) -> PathBuf {
    if on_device { Path::new(DATA).join(device) } else { home.join("idealos").join(elsewhere) }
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
}
