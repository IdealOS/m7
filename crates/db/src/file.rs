//! What the database's file is called, in the folder it's kept in.

use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};

/// Its name on a device made after the rename to Moxon (#1597).
const NEW: &str = "moxon.db";
/// Its name before that. A device that has it keeps it: the previous system, which
/// an update can go back to, looks for no other. Nor can one name be a link to the
/// other: a vacuum renames a new file over the database's, which would replace the
/// link and leave two databases.
const OLD: &str = "idealos.db";

/// The database's file in the folder `dir`, whether or not it's there yet. With one
/// of each name there, which is the real one can't be told, and opening the wrong
/// one would look like everything was lost: that's an error.
pub fn file_in(dir: &Path) -> Result<PathBuf> {
    let (new, old) = (dir.join(NEW), dir.join(OLD));
    match (new.try_exists()?, old.try_exists()?) {
        (true, true) => {
            let why =
                format!("{} has both {NEW} and {OLD}: move the one that isn't wanted away", dir.display());
            Err(Error::new(ErrorKind::AlreadyExists, why))
        }
        (true, false) => Ok(new),
        // A new one has the old name until the rest of the system has the new one.
        (false, _) => Ok(old),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_the_one_there_by_either_name_and_never_a_guess() {
        let dir = std::env::temp_dir().join(format!("db-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(file_in(&dir).unwrap(), dir.join(OLD), "no folder yet");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(NEW), "").unwrap();
        assert_eq!(file_in(&dir).unwrap(), dir.join(NEW));
        std::fs::write(dir.join(OLD), "").unwrap();
        let why = file_in(&dir).unwrap_err().to_string();
        assert!(why.contains("both moxon.db and idealos.db"), "{why}");
        std::fs::remove_file(dir.join(NEW)).unwrap();
        assert_eq!(file_in(&dir).unwrap(), dir.join(OLD));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
