//! Signing requests to a backup server (`crates/backup-server`, `docs/backup-server.md`).
//!
//! Every request but `GET /v1/status` is signed with the caller's Ed25519 key, the one
//! [`crate::RecoveryCode::signing_key`] gives. The signature covers the method, the path
//! with its query, the time, and the SHA-256 the caller declares for the body (empty for
//! a request without one):
//!
//! ```text
//! idealos-backup-v1\n{METHOD}\n{path?query}\n{unix seconds}\n{body sha256 hex, or empty}
//! ```
//!
//! sent in four headers ([`KEY`], [`TIME`], [`CONTENT_SHA256`], [`SIGNATURE`]), all hex
//! but the time. The server checks them (`backup_server::auth::verify`); clients
//! (backupd) and the server's tests make them here.

use ed25519_dalek::{Signer, SigningKey, VerifyingKey};

pub const KEY: &str = "x-backup-key";
pub const TIME: &str = "x-backup-time";
pub const CONTENT_SHA256: &str = "x-backup-content-sha256";
pub const SIGNATURE: &str = "x-backup-signature";

/// How far a request's time may be from the server's, either way, in seconds.
pub const MAX_SKEW: u64 = 300;

/// The bytes a request's signature covers.
pub fn signed_bytes(method: &str, path_and_query: &str, time: u64, content_sha256: &str) -> Vec<u8> {
    format!("idealos-backup-v1\n{method}\n{path_and_query}\n{time}\n{content_sha256}").into_bytes()
}

/// The four headers that sign a request, as (name, value) pairs. For clients and tests.
pub fn sign(
    key: &SigningKey,
    method: &str,
    path_and_query: &str,
    time: u64,
    content_sha256: &str,
) -> [(&'static str, String); 4] {
    let signature = key.sign(&signed_bytes(method, path_and_query, time, content_sha256));
    [
        (KEY, hex::encode(key.verifying_key().as_bytes())),
        (TIME, time.to_string()),
        (CONTENT_SHA256, content_sha256.to_string()),
        (SIGNATURE, hex::encode(signature.to_bytes())),
    ]
}

/// The bytes a new key signs to show it's held by the device rotating to it
/// (`POST /v1/rotate`): the old key and the new, hex.
pub fn rotation_bytes(old_key: &str, new_key: &str) -> Vec<u8> {
    format!("idealos-backup-rotate-v1\n{old_key}\n{new_key}").into_bytes()
}

/// The `POST /v1/rotate` body that moves the credential of `old` to `new`.
pub fn rotation_body(old: &VerifyingKey, new: &SigningKey) -> Vec<u8> {
    let (old, new_hex) = (hex::encode(old.as_bytes()), hex::encode(new.verifying_key().as_bytes()));
    let proof = new.sign(&rotation_bytes(&old, &new_hex));
    serde_json::json!({"new_key": new_hex, "proof": hex::encode(proof.to_bytes())}).to_string().into_bytes()
}
