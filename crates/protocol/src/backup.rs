//! Backups: `backupd` copies the database and its blobs to a USB drive, and
//! restores them, onto this device or a new one.
//!
//! backupd claims `backup`, and apps reach it with the `service:backup` grant
//! (Settings has it). A drive is a backup drive once it holds a `moxon-backup`
//! folder (`setup` makes one), or the `idealos-backup` one of a drive set up earlier. When one is plugged in, backupd backs up if the
//! newest backup on it is over an hour old, and again daily while it stays in. It
//! mounts the drive only while it reads or writes, so a drive is safe to unplug
//! whenever nothing is in progress.
//!
//! On the drive:
//!
//! ```text
//! moxon-backup/
//!   blobs/ab/cdef…                  every backed-up blob, named by its SHA-256
//!   <device>/backup-<ms>-<cs>.docs  the documents: when, and the newest change set
//! ```
//!
//! `<device>` is the database's peer id in hex, so several devices can share a
//! drive (and its blobs). A backup holds what a restore point does (dbd's
//! `restore_points`): every document but mail, which Gmail holds. Blobs already on the
//! drive aren't copied again. Each device keeps a day's backups, then the last of each
//! day for a month and of each week for a year; blobs no kept backup needs are
//! deleted. Saved passwords are in it as passwordsd keeps them, sealed under their
//! passphrase. Secrets, Wi-Fi passwords and settings outside the database aren't, and
//! the rest of it isn't encrypted. Older drives have whole databases too (`.db`), which still
//! restore, without their mail.
//!
//! Restoring a backup of this device puts its documents back as they were, leaving
//! ones made since. A backup of another device replaces every document but mail and the
//! settings that belong to one device's hardware ([`of_one_device`]), which stay as they are.
//! Either way it's one change, which `undo_go_back` undoes.
//!
//! **Offsite** (`offsite_*`, #144): backupd also backs up to a backup server
//! (`docs/backup-server.md`), encrypted on the device under keys from a recovery code
//! (`docs/backup-encryption.md`). `offsite_setup` enrols this device with the server's
//! invite code and returns the code, once. Then it backs up daily, and on
//! `offsite_back_up`: only what changed goes up, document by document, with the blobs
//! they refer to. Mail is left out unless `offsite_settings` says otherwise: Gmail
//! still holds it. Uploads are held to a rate (`limit`).

use serde::{Deserialize, Serialize};

/// Whether the setting with this key belongs to one device's hardware: its screen, its
/// pointer, its battery or where its sound comes out. Such a setting would be wrong on
/// another device, so restoring another's backup leaves it out.
///
/// Everything under `display.` is, so that one added later is too, but for Night Shift,
/// which is about the person. How heavy text is drawn makes up for a screen.
pub fn of_one_device(key: &str) -> bool {
    match key {
        "display.night_shift" => false,
        "appearance.text_weight"
        | "appearance.font_weight"
        | "audio.output"
        | "audio.input"
        | "input.pointer_speed"
        | "input.pointer_acceleration"
        | "input.scroll_speed"
        | "input.reverse_scroll"
        | "input.tap_to_click" => true,
        _ => ["display.", "power.", "input.devices/"].iter().any(|p| key.starts_with(p)),
    }
}

/// The name backupd claims.
pub const SERVICE: &str = "backup";

/// The folder on a drive that makes it a backup drive.
pub const FOLDER: &str = "moxon-backup";
/// The folder on one set up before the rename to Moxon. It goes on being used, under
/// that name, so a system from before then still finds its backups (#1598).
pub const OLD_FOLDER: &str = "idealos-backup";

/// backupd's methods.
///
/// | method    | params             | result |
/// |-----------|--------------------|--------|
/// | `status`  | none               | [`BackupStatus`] |
/// | `watch`   | none               | streamed [`BackupStatus`]es: now, then each change |
/// | `setup`   | [`DriveParams`]    | null: the drive is now a backup drive |
/// | `back_up` | [`DriveParams`]    | [`BackedUp`], once done |
/// | `backups` | [`DriveParams`]    | [`BackupsResult`] |
/// | `restore` | [`RestoreBackupParams`]  | [`WentBack`], once done |
/// | `go_back` | [`GoBackToParams`] | [`WentBack`], once done |
/// | `undo_go_back` | none | null: what the last `go_back` did is undone |
/// | `forget_drives` | none | null: no more reminders about USB drives, until one is used again |
/// | `offsite_setup` | [`OffsiteSetupParams`] | [`OffsiteSetUp`]: the recovery code, shown once |
/// | `offsite_back_up` | none | [`OffsiteBackedUp`], once done |
/// | `offsite_test` | [`OffsiteTestParams`] | [`OffsiteTested`], once done |
/// | `offsite_settings` | [`OffsiteSettingsParams`] | [`OffsiteStatus`] |
/// | `offsite_check_code` | [`OffsiteCheckCodeParams`] | null: it's this vault's recovery code, and can reset the password vault's passphrase |
/// | `sync_settings` | [`SyncSettingsParams`] | [`SyncStatus`] |
/// | `sync_now` | none | [`SyncRun`], once done |
/// | `computers_key` | none | [`ComputersKey`], for the `computers` service alone |
pub mod method {
    pub const STATUS: &str = "status";
    pub const WATCH: &str = "watch";
    pub const SETUP: &str = "setup";
    pub const BACK_UP: &str = "back_up";
    pub const BACKUPS: &str = "backups";
    pub const RESTORE: &str = "restore";
    pub const GO_BACK: &str = "go_back";
    pub const UNDO_GO_BACK: &str = "undo_go_back";
    pub const FORGET_DRIVES: &str = "forget_drives";
    pub const OFFSITE_SETUP: &str = "offsite_setup";
    pub const OFFSITE_BACK_UP: &str = "offsite_back_up";
    pub const OFFSITE_TEST: &str = "offsite_test";
    pub const OFFSITE_SETTINGS: &str = "offsite_settings";
    pub const OFFSITE_CHECK_CODE: &str = "offsite_check_code";
    pub const SYNC_SETTINGS: &str = "sync_settings";
    pub const SYNC_NOW: &str = "sync_now";
    pub const COMPUTERS_KEY: &str = "computers_key";
}

/// Error codes backupd sends, besides the broker's.
pub mod code {
    /// No such drive is plugged in, or no such backup is on it.
    pub const NOT_FOUND: &str = "not_found";
    /// Another backup or restore is in progress.
    pub const BUSY: &str = "busy";
    /// The drive isn't a backup drive yet (see `setup`), or offsite backup isn't set
    /// up (see `offsite_setup`).
    pub const NOT_SET_UP: &str = "not_set_up";
    /// Offsite backup is set up already.
    pub const SET_UP: &str = "set_up";
    /// The backup server couldn't be reached.
    pub const UNREACHABLE: &str = "unreachable";
    /// The backup server refused this device's key or the invite code.
    pub const REFUSED: &str = "refused";
    /// The offsite vault's quota is used up.
    pub const FULL: &str = "full";
    /// Reading or writing failed: the drive is full or was unplugged, or a file on
    /// it is damaged.
    pub const FAILED: &str = "failed";
}

/// Everything backupd knows: the drives, and what it's doing.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BackupStatus {
    pub drives: Vec<Drive>,
    /// What's in progress, if anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub busy: Option<Busy>,
    /// Why the last backup or restore failed, until the next one succeeds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Offsite backup.
    #[serde(default)]
    pub offsite: OffsiteStatus,
    /// Sync with the vault's other devices.
    #[serde(default)]
    pub sync: SyncStatus,
    /// The last `go_back` or `restore`, while `undo_go_back` can undo it: until it has, or backupd
    /// restarts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub went_back: Option<WentBack>,
    /// The places backups go that are in use, and how the backups there are.
    #[serde(default)]
    pub places: Vec<BackupPlace>,
}

/// One kind of place backups go, and how the backups there are.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BackupPlace {
    pub place: Place,
    /// When the newest good backup there was taken (ms since the Unix epoch). Some of
    /// each backup is read back before it counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub good: Option<i64>,
    /// When one was last restored as a test, and came back whole: from the server,
    /// weekly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored: Option<i64>,
    /// What the person should look at: it's overdue, or a test found problems.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// USB drives, whichever was used last.
    Drive,
    /// The backup server.
    Server,
}

/// A drive backupd can use: a plugged-in exFAT drive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Drive {
    /// How methods name it: its block device (`sda1`).
    pub id: String,
    /// Its size, in bytes.
    pub bytes: u64,
    /// Free space, in bytes, when last looked at.
    pub free: u64,
    /// Whether it's a backup drive (it holds a `moxon-backup` folder, or an older drive's `idealos-backup`).
    pub set_up: bool,
    /// This device's newest backup on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<BackupInfo>,
}

/// A backup or restore in progress.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Busy {
    pub drive: String,
    pub doing: Doing,
    /// Bytes copied so far, of `total`.
    pub done: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Doing {
    BackingUp,
    Restoring,
}

/// One backup on a drive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BackupInfo {
    /// How `restore` names it: `<device>/backup-<ms>-<change set>.db`.
    pub name: String,
    /// The device it's of (its database's peer id, in hex).
    pub device: String,
    /// Whether that's this device.
    pub this_device: bool,
    /// When it was taken, in milliseconds since the Unix epoch.
    pub taken: i64,
    /// The newest change set it holds.
    pub change_set: i64,
    /// The size of its documents; its blobs are shared and not counted.
    pub bytes: u64,
}

/// Params naming a drive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DriveParams {
    pub drive: String,
}

/// Result of `back_up`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BackedUp {
    pub backup: BackupInfo,
    /// Blobs copied this time; the rest were on the drive already.
    pub blobs_copied: u64,
    /// Bytes copied this time, the documents included.
    pub bytes_copied: u64,
    /// Old backups deleted, as they thin out with age.
    pub pruned: u64,
}

/// Result of `backups`: every backup on the drive, newest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BackupsResult {
    pub backups: Vec<BackupInfo>,
}

/// Params of `restore`: put documents back as they were in backup `name` from `drive`,
/// bringing its blobs back too. A backup of another device replaces every document
/// but mail with its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RestoreBackupParams {
    pub drive: String,
    pub name: String,
}

/// Params of `go_back`: put every document but mail back as it was in a restore point
/// (dbd's `restore_points`). Documents made since stay.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GoBackToParams {
    /// The restore point's `taken`.
    pub taken: i64,
}

/// What a `go_back` or `restore` did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WentBack {
    /// The restore point's or backup's `taken`.
    pub taken: i64,
    /// Documents whose data was put back.
    pub changed: u64,
    /// Deleted documents brought back, and ones this device never had.
    pub brought_back: u64,
    /// Documents deleted, as another device's backup replaced them.
    pub deleted: u64,
    /// The saved passwords, if a backup had them (restore points don't).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passwords: Option<PasswordsBack>,
}

/// What restoring a backup did with the saved passwords in it. `undo_go_back` leaves
/// them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PasswordsBack {
    /// Logins brought back. The ones already here stay, unless the backup's is newer.
    pub brought_back: u64,
    /// Why the backup's weren't brought back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// Offsite backup: whether it's set up, its settings, and how it's going.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OffsiteStatus {
    pub set_up: bool,
    /// The backup server's address, once set up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// Whether mail is left out (it is unless asked for).
    pub leave_out_mail: bool,
    /// The most bytes a second it uploads; 0 for no limit.
    pub limit: u64,
    /// The newest finished offsite backup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<OffsiteBackedUp>,
    /// A backup in progress: bytes handled so far, of `total` (none while
    /// it's still looking for what changed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub busy: Option<crate::progress::Progress>,
    /// A test of the newest backup in progress (`offsite_test`), and how the last one
    /// that finished went.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub testing: Option<crate::progress::Progress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_test: Option<OffsiteTested>,
    /// Why the last offsite backup failed, until one succeeds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Whether the recovery code can reset the password vault's passphrase. Codes made
    /// before it could need checking once (`offsite_check_code`).
    #[serde(default)]
    pub resets_passwords: bool,
}

/// Params of `offsite_check_code`: the twelve words, as typed.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OffsiteCheckCodeParams {
    pub recovery_code: String,
}

impl std::fmt::Debug for OffsiteCheckCodeParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OffsiteCheckCodeParams(..)")
    }
}

/// Params of `offsite_setup`: the backup server's address (`https://…`) and an invite
/// code made on it; `name` is what the server calls this device (its hostname if
/// not given).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OffsiteSetupParams {
    pub server: String,
    pub invite: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// To join a vault another device set up (so the two can sync): the recovery
    /// code it showed. The invite must be for that vault. Without it, a new vault key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_code: Option<String>,
}

/// Result of `offsite_setup`: the recovery code, shown this once, and what to tell
/// the person about keeping it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OffsiteSetUp {
    /// Twelve words, numbered.
    pub recovery_code: String,
    pub advice: String,
}

/// Params of `offsite_test`, which restores this device's newest offsite backup into a
/// scratch directory and compares it with the live data, changing none of it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OffsiteTestParams {
    /// Keep what was restored (`restore-test` in backupd's directory), to look at.
    #[serde(default)]
    pub keep: bool,
}

/// What a test of the newest offsite backup found. The backup is good if
/// `problem_count` is 0.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OffsiteTested {
    /// The backup's name, when it was taken and when it was tested (ms since the
    /// Unix epoch).
    pub name: String,
    pub taken: i64,
    pub tested: i64,
    /// Documents and blobs it holds. Every blob was checked against its SHA-256.
    pub docs: u64,
    pub blobs: u64,
    pub bytes_downloaded: u64,
    /// Documents that came back exactly as they are on the device, and those edited,
    /// made or deleted on the device since the backup.
    pub same: u64,
    pub changed_since: u64,
    pub added_since: u64,
    pub deleted_since: u64,
    /// Documents that didn't come back as they should have, and the first of them.
    pub problem_count: u64,
    pub problems: Vec<String>,
}

/// Params of `offsite_settings`: what to change; the rest stays.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OffsiteSettingsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leave_out_mail: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
}

/// Sync between the offsite vault's devices (`docs/sync-protocol.md`): every
/// minute while `on`, once offsite backup is set up.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SyncStatus {
    pub on: bool,
    /// The document types that sync (`Todo`, ...).
    pub types: Vec<String>,
    /// The newest round that finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<SyncRun>,
    /// A round in progress.
    #[serde(default)]
    pub busy: bool,
    /// Why the last round failed, until one succeeds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Result of `computers_key`: what the vault's computers know each other by when one
/// connects to another ([`crate::computers`]). Nothing in the vault can be read with it.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ComputersKey {
    /// 32 bytes, in hex.
    pub key: String,
}

/// Params of `sync_settings`: what to change.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SyncSettingsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub types: Option<Vec<String>>,
}

/// What one sync round did.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SyncRun {
    /// When it finished (ms).
    pub at: i64,
    /// Documents whose changes went up.
    pub sent: u32,
    /// Records taken in from the vault, and how many changed something here.
    pub received: u32,
    pub changed: u32,
    /// Records that didn't open or merge (see backupd's log).
    pub skipped: u32,
}

/// What one offsite backup did. Sizes: `bytes_total` is everything the backup holds
/// (plaintext), `bytes_uploaded` what this one sent (encrypted).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OffsiteBackedUp {
    /// Its manifest's name on the server: `snapshot-<device>-<taken>`.
    pub name: String,
    /// When it was taken, in milliseconds since the Unix epoch.
    pub taken: i64,
    /// Documents and blobs it holds.
    pub docs: u64,
    pub blobs: u64,
    /// Live documents left out (mail), and their stored bytes.
    pub left_out_docs: u64,
    pub left_out_bytes: u64,
    /// Pieces (document snapshots and edits, blobs and blob parts) sent this time, in
    /// how many new objects (packs and parts), and the bytes uploaded.
    pub pieces_uploaded: u64,
    pub objects_uploaded: u64,
    pub bytes_uploaded: u64,
    pub bytes_total: u64,
}
