//! The offsite backup server (epic moxonhq/moxon-os#142, step #143).
//!
//! It stores what enrolled devices upload: objects (packs of snapshot pages, and
//! blobs) and snapshot manifests, encrypted on the device, named by the device and
//! never read here, and sealed sync records from the vault's devices (#150). Devices can add and read but never delete or overwrite, so a
//! compromised device can't destroy old backups; pruning takes an admin credential. They
//! can ask for an object to go, which happens 30 days later ([`removals`]).
//! See `docs/backup-server.md` for running it.

mod audit;
pub mod auth;
pub mod registry;
pub mod removals;
pub mod server;
pub mod store;
pub mod sync;
pub mod units;

/// Unix seconds now.
pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}
