//! Passwords: the vault of website logins, kept by `passwordsd`.
//!
//! passwordsd claims `passwords`. Each login is sealed under a random vault key,
//! which is kept wrapped under a key from the person's passphrase (Argon2id) and
//! held only in passwordsd's memory while the vault is unlocked. Locked, it
//! answers only `status`, `lock`, `setup` and `unlock`.
//!
//! Who may do what is decided by passwordsd from the sender the broker stamped:
//!
//! - **The Passwords app** ([`APP`]) may do everything but type the passphrase.
//! - **Web** (the `web` service, browser-host) may ask for the logins of an
//!   origin it names itself (`matches`), read one of them (`get` with that
//!   `origin`), and save one for that origin (`put` with `origin`). A login for
//!   another address of the same site it may read only by saying so (`related`),
//!   once the person has agreed.
//! - **The compositor and tools** (`osctl`) may `setup`, `unlock` and
//!   `change_passphrase`, since that's where the passphrase is typed, and `list`
//!   (no passwords). Nothing outside the Passwords app and Web sees a password.
//! - **backupd** may give back a vault from a backup (`restore`), still sealed, and say
//!   which recovery code can reset the passphrase (`set_reset_key`).
//! - **Anyone** may ask for the `status` and `lock` the vault.
//!
//! Apps other than the Passwords app are refused even if granted the service.

use serde::{Deserialize, Serialize};

/// The name passwordsd claims.
pub const SERVICE: &str = "passwords";

/// The one app that may manage the vault.
pub const APP: &str = "org.moxon-os.passwords";

/// The service that fills and saves passwords in web pages (browser-host).
pub const WEB: &str = "web";

/// Shortest passphrase, in characters.
pub const MIN_PASSPHRASE_CHARS: usize = 8;
/// Longest passphrase, in bytes.
pub const MAX_PASSPHRASE_BYTES: usize = 1024;
/// Most logins in the vault.
pub const MAX_ENTRIES: usize = 10_000;
/// Most origins one login is for.
pub const MAX_ORIGINS: usize = 32;
/// Longest title, username, password, origin or one-time-code setup, in bytes.
pub const MAX_FIELD_BYTES: usize = 4096;
/// Longest notes, in bytes.
pub const MAX_NOTES_BYTES: usize = 32 * 1024;

/// passwordsd's methods.
///
/// | method              | params                   | result | who |
/// |---------------------|--------------------------|--------|-----|
/// | `status`            | none                     | [`VaultStatus`] | anyone |
/// | `lock`              | none                     | null | anyone |
/// | `setup`             | [`SetupParams`]          | null; the vault is unlocked | compositor, tools |
/// | `unlock`            | [`UnlockParams`]         | null | compositor, tools |
/// | `change_passphrase` | [`ChangePassphraseParams`] | null | compositor, tools |
/// | `reset_passphrase`  | [`ResetPassphraseParams`] | null; the vault is unlocked | compositor, tools |
/// | `set_reset_key`     | [`SetResetKeyParams`]    | null | backupd |
/// | `list`              | none                     | [`SavedLoginsResult`] | Passwords app, compositor, tools |
/// | `matches`           | [`OriginParams`]         | [`SavedLoginsResult`] | Passwords app, Web |
/// | `get`               | [`GetLoginParams`]            | [`SavedLogin`] | Passwords app; Web with `origin` |
/// | `put`               | [`PutLoginParams`]            | [`PutLoginResult`] | Passwords app; Web with `origin` |
/// | `delete`            | [`LoginIdParams`]             | null | Passwords app |
/// | `import`            | [`ImportLoginsParams`]        | [`ImportedLogins`] | Passwords app |
/// | `restore`           | [`RestoreVaultParams`]        | [`RestoredVault`] | backupd |
pub mod method {
    pub const STATUS: &str = "status";
    pub const LOCK: &str = "lock";
    pub const SETUP: &str = "setup";
    pub const UNLOCK: &str = "unlock";
    pub const CHANGE_PASSPHRASE: &str = "change_passphrase";
    pub const RESET_PASSPHRASE: &str = "reset_passphrase";
    pub const SET_RESET_KEY: &str = "set_reset_key";
    pub const LIST: &str = "list";
    pub const MATCHES: &str = "matches";
    pub const GET: &str = "get";
    pub const PUT: &str = "put";
    pub const DELETE: &str = "delete";
    pub const IMPORT: &str = "import";
    pub const RESTORE: &str = "restore";
}

/// passwordsd's own error codes, beside the bus's.
pub mod code {
    /// The vault has no passphrase yet: `setup` first.
    pub const NOT_SET_UP: &str = "not_set_up";
    /// `setup` on a vault that already has a passphrase.
    pub const ALREADY_SET_UP: &str = "already_set_up";
    /// The vault is locked: `unlock` first.
    pub const LOCKED: &str = "locked";
    /// The passphrase didn't open the vault.
    pub const WRONG_PASSPHRASE: &str = "wrong_passphrase";
    /// Too many wrong passphrases: wait before trying again (the message says how long).
    pub const TRY_LATER: &str = "try_later";
    /// The recovery code isn't one, or isn't the one that can reset this vault.
    pub const WRONG_CODE: &str = "wrong_code";
    /// No recovery code can reset this vault: it was last unlocked before one was set up.
    pub const NO_CODE: &str = "no_code";
    /// No login has that id (or, for Web, none for that origin).
    pub const NOT_FOUND: &str = "not_found";
}

/// Result of `status`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct VaultStatus {
    /// Whether the vault has a passphrase.
    pub set_up: bool,
    pub locked: bool,
    /// Whether the backup recovery code can reset a forgotten passphrase
    /// (`reset_passphrase`), or will once the vault is set up.
    #[serde(default)]
    pub can_reset: bool,
}

/// Params of `reset_passphrase`: the backup recovery code's twelve words, as typed, and
/// the new passphrase.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ResetPassphraseParams {
    pub recovery_code: String,
    pub new: String,
}

/// Params of `set_reset_key`: the public half of the recovery code's reset key, in hex
/// (`backup_crypto::reset`). It counts from when the vault is next unlocked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SetResetKeyParams {
    pub key: String,
}

/// Params of `setup`: the vault's first passphrase.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SetupParams {
    pub passphrase: String,
}

/// Params of `unlock`.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UnlockParams {
    pub passphrase: String,
}

/// Params of `change_passphrase`.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ChangePassphraseParams {
    pub old: String,
    pub new: String,
}

// Never print a passphrase, even in a debug log.
macro_rules! redacted_debug {
    ($($t:ident),+) => {$(
        impl std::fmt::Debug for $t {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(concat!(stringify!($t), "(..)"))
            }
        }
    )+};
}
redacted_debug!(SetupParams, UnlockParams, ChangePassphraseParams, ResetPassphraseParams);

/// Params of `matches`: a page's origin, such as `https://bsky.app`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OriginParams {
    pub origin: String,
}

/// Params of `get`. Web must name the page's `origin`, and gets the login only if
/// it's for that origin (or, with `related`, for another address of its site).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GetLoginParams {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// Web only: the person agreed to use a login saved for another address of the
    /// same site (one of `matches`' `related`) on this page.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub related: bool,
}

/// Params of `delete`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LoginIdParams {
    pub id: String,
}

/// Params of `restore`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RestoreVaultParams {
    /// A backed-up vault's file (`restore-…`), which backupd left in passwordsd's own
    /// directory.
    pub file: String,
}

/// Result of `restore`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RestoredVault {
    /// Logins added, or put back as the backup has them, being newer there.
    pub brought_back: u64,
    /// The device has logins in another vault, so nothing was changed.
    pub other_vault: bool,
}

/// A login without its password, as `list` and `matches` give them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LoginSummary {
    pub id: String,
    pub title: String,
    /// Origins such as `https://accounts.google.com`.
    pub origins: Vec<String>,
    pub username: String,
    /// Milliseconds since 1970.
    pub modified: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used: Option<i64>,
}

/// Result of `list` and `matches`, sorted by title (case ignored).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SavedLoginsResult {
    pub entries: Vec<LoginSummary>,
    /// From `matches`: logins saved for another address of the same site
    /// (`google.com` for `accounts.google.com`), to fill in only once the person
    /// agrees, each with only its addresses of that site. Empty for a page that isn't
    /// https.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related: Vec<LoginSummary>,
}

/// A whole login, as `get` gives it and as it's sealed in the vault.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SavedLogin {
    pub id: String,
    pub title: String,
    pub origins: Vec<String>,
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub notes: String,
    /// A one-time-code setup (`otpauth://…`), kept from imports; nothing shows it yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub otp: Option<String>,
    pub created: i64,
    pub modified: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used: Option<i64>,
}

impl std::fmt::Debug for SavedLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SavedLogin")
            .field("id", &self.id)
            .field("origins", &self.origins)
            .finish_non_exhaustive()
    }
}

/// Params of `put`: a new login (no `id`), or a change to one (its `id`).
///
/// From Web, `origin` is the page's origin: a new login is for that origin only,
/// and a change may only touch a login already for it.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PutLoginParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub origins: Vec<String>,
    #[serde(default)]
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub otp: Option<String>,
    /// Web only: the page the login was typed into.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

impl std::fmt::Debug for PutLoginParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PutLoginParams")
            .field("id", &self.id)
            .field("origins", &self.origins)
            .finish_non_exhaustive()
    }
}

/// A login from another password manager's export.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LoginToImport {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub origins: Vec<String>,
    #[serde(default)]
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub otp: Option<String>,
    /// When its password was last changed (ms since 1970), if the export says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<i64>,
}

impl std::fmt::Debug for LoginToImport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginToImport").field("origins", &self.origins).finish_non_exhaustive()
    }
}

/// Params of `import`: logins to add to the vault, all at once or not at all.
///
/// One the vault has already (the same username for one of the same origins, or
/// with no origins the same title) isn't added again. If its password differs, the
/// one changed last stays. An export that doesn't say when leaves the vault's,
/// unless `replace`. Either way the vault's login gains the origins, notes and
/// one-time-code setup it lacked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ImportLoginsParams {
    pub logins: Vec<LoginToImport>,
    /// Take the export's password where it can't be told which is newer.
    #[serde(default)]
    pub replace: bool,
    /// Change nothing, only say what would happen.
    #[serde(default)]
    pub preview: bool,
}

/// Result of `import`: every login given is counted in one of these.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ImportedLogins {
    pub added: u32,
    /// In the vault already, and given a newer password or details it lacked.
    pub updated: u32,
    /// In the vault already, and left as they were.
    pub same: u32,
    /// The titles of those with another password in the vault that was changed
    /// later, so it stayed.
    pub older: Vec<String>,
    /// The titles of those with another password in the vault, where the export
    /// doesn't say when: the vault's stayed, or with `replace` the export's was taken.
    pub unsure: Vec<String>,
    pub refused: Vec<RefusedLogin>,
}

/// A login `import` couldn't take.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RefusedLogin {
    pub title: String,
    pub why: String,
}

/// Result of `put`: the login's id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PutLoginResult {
    pub id: String,
}

/// `typed` as an origin (`scheme://host[:port]`, lower case, no default port), or
/// None if it isn't an `http` or `https` address. A path, query or fragment is
/// dropped, so a page's whole URL may be given.
pub fn origin(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let (scheme, rest) = typed.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "https" => "443",
        "http" => "80",
        _ => return None,
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    // No user:password@ in an origin.
    if authority.contains('@') || authority.is_empty() {
        return None;
    }
    let (host, port) = match authority.rsplit_once(':') {
        // An IPv6 literal's colons are inside its brackets.
        Some((h, p)) if !p.contains(']') => (h, Some(p)),
        _ => (authority, None),
    };
    let host = host.to_ascii_lowercase();
    let host = host.strip_suffix('.').unwrap_or(&host);
    let ok_host = !host.is_empty()
        && host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '[' | ']' | ':'));
    if !ok_host {
        return None;
    }
    match port {
        None => Some(format!("{scheme}://{host}")),
        Some(p) if p.is_empty() || p == default_port => Some(format!("{scheme}://{host}")),
        Some(p) => {
            let n: u16 = p.parse().ok()?;
            Some(format!("{scheme}://{host}:{n}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_are_normalised() {
        assert_eq!(
            origin("https://Accounts.Google.com/signin?x=1").as_deref(),
            Some("https://accounts.google.com")
        );
        assert_eq!(origin("https://bsky.app:443").as_deref(), Some("https://bsky.app"));
        assert_eq!(origin("http://192.168.86.51:8080/").as_deref(), Some("http://192.168.86.51:8080"));
        assert_eq!(origin("https://example.com.").as_deref(), Some("https://example.com"));
        assert_eq!(origin("http://[::1]:8766/cb").as_deref(), Some("http://[::1]:8766"));
        assert_eq!(origin("http://[::1]/").as_deref(), Some("http://[::1]"));
        assert_eq!(origin("ftp://example.com"), None);
        assert_eq!(origin("example.com"), None);
        assert_eq!(origin("https://user:pw@example.com"), None);
        assert_eq!(origin("https://exa mple.com"), None);
        assert_eq!(origin("https://example.com:99999"), None);
    }

    #[test]
    fn passphrases_and_passwords_stay_out_of_debug() {
        let p = UnlockParams { passphrase: "hunter22".into() };
        assert!(!format!("{p:?}").contains("hunter22"));
        let put = PutLoginParams {
            id: None,
            title: String::new(),
            origins: vec![],
            username: "josh".into(),
            password: "hunter22".into(),
            notes: String::new(),
            otp: None,
            origin: None,
        };
        assert!(!format!("{put:?}").contains("hunter22"));
    }
}
