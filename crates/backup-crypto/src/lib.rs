//! Encryption for offsite backups (epic moxonhq/moxon-os#142, step #145).
//!
//! Everything is encrypted on the device before it leaves; the server stores bytes and
//! names it can't read. The pieces:
//!
//! - [`recovery`]: the twelve-word recovery code, made at setup and shown once.
//! - [`keys`]: the vault key that encrypts everything, and the key file on the server
//!   that holds it wrapped under the recovery code.
//! - [`object`]: the encrypted object format, and object names.
//! - [`reset`]: sealing the password vault's key so the code can reset its passphrase.
//! - [`request`]: signing requests to the backup server.
//! - [`sync`]: sealing sync records, and naming their logs.
//! - [`STORAGE_ADVICE`]: what to tell people about keeping the code.
//!
//! Setting up a device's offsite backup, in order (backupd does this from #144 on):
//!
//! 1. [`RecoveryCode::generate`] and show it with [`STORAGE_ADVICE`]; have the person
//!    type it back ([`RecoveryCode::parse`]) to show they have it.
//! 2. [`VaultKey::generate`], then [`KeyFile::seal`] it under the code.
//! 3. Enrol [`RecoveryCode::signing_key`] with the server's invite code, and upload the
//!    key file as the manifest [`RecoveryCode::key_file_name`].
//! 4. Keep the vault key and the signing key in secretsd; forget the code.
//!
//! Restoring onto a fresh card needs only the code and the server's address: sign in
//! with [`RecoveryCode::signing_key`], fetch the key file, [`KeyFile::open`] it.

pub mod keys;
pub mod object;
pub mod recovery;
pub mod request;
pub mod reset;
pub mod sync;

pub use keys::{KdfParams, KeyFile, KeyFileError, VaultKey};
pub use object::{DecryptError, ObjectKind, decrypt, encrypt, encrypted_len, object_name};
pub use recovery::{CodeError, RecoveryCode};
pub use reset::ResetKey;

/// What to tell someone about their recovery code, shown with it at setup.
pub const STORAGE_ADVICE: &str = "\
This recovery code is the only way to get your backups back if this computer is lost \
or its card fails. Nobody else has a copy, not even the backup server: without these \
twelve words your backups can't be read by anyone, including you.

Keep it somewhere safe that isn't this computer:
  • Write it on paper and put it with your important documents, or
  • Save it in a password manager (1Password, Bitwarden, Apple Passwords), as a secure note.

Don't keep it only in a file or a photo on this computer, in an email, or in a chat: \
if this computer is lost, those go with it, and anyone who finds the code can read \
your backups.

You'll need it to set up a new card from your backups, or to change the code.";
