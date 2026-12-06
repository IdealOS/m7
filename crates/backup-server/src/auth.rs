//! Signed requests.
//!
//! Every request but `GET /v1/status` is signed with the caller's Ed25519 key. The
//! signature covers the method, the path with its query, the time, and the SHA-256 the
//! caller declares for the body (empty for a request without one):
//!
//! ```text
//! idealos-backup-v1\n{METHOD}\n{path?query}\n{unix seconds}\n{body sha256 hex, or empty}
//! ```
//!
//! sent in four headers ([`KEY`], [`TIME`], [`CONTENT_SHA256`], [`SIGNATURE`]), all hex
//! but the time. Signing the declared hash lets the server check who is uploading before
//! it reads a byte of the body, then check the body against the hash as it streams in.
//!
//! The key is the credential: the server keeps only public keys. Replaying a captured
//! request within the time window ([`MAX_SKEW`]) repeats an upload that is already
//! stored (a no-op) or a read of ciphertext, so there is no nonce cache. TLS (the web
//! server in front) keeps requests from being captured in the first place.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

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

/// Check that `proof` is `new_key`'s signature of [`rotation_bytes`].
pub fn verify_rotation(old_key: &str, new_key: &str, proof: &str) -> bool {
    let (Some(key), Some(proof)) = (decode_fixed::<32>(new_key), decode_fixed::<64>(proof)) else {
        return false;
    };
    let Ok(key) = VerifyingKey::from_bytes(&key) else { return false };
    key.verify_strict(&rotation_bytes(old_key, new_key), &Signature::from_bytes(&proof)).is_ok()
}

/// Why a request's signature was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum AuthError {
    Missing(&'static str),
    Malformed(&'static str),
    /// The request's time is more than [`MAX_SKEW`] from the server's.
    Stale,
    BadSignature,
}

impl std::fmt::Display for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AuthError::Missing(header) => write!(f, "missing {header}"),
            AuthError::Malformed(header) => write!(f, "malformed {header}"),
            AuthError::Stale => write!(f, "request time too far from the server's clock"),
            AuthError::BadSignature => write!(f, "bad signature"),
        }
    }
}

/// A request whose signature checked out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signed {
    /// The caller's public key, hex: its credential id.
    pub key: String,
    /// The declared body hash, lowercase hex, or empty.
    pub content_sha256: String,
}

/// Check a request's signature. `header` looks up a header by its lowercase name.
pub fn verify<'a>(
    method: &str,
    path_and_query: &str,
    now: u64,
    header: impl Fn(&str) -> Option<&'a str>,
) -> Result<Signed, AuthError> {
    let key_hex = header(KEY).ok_or(AuthError::Missing(KEY))?;
    let time = header(TIME).ok_or(AuthError::Missing(TIME))?;
    let content_sha256 = header(CONTENT_SHA256).unwrap_or("");
    let signature = header(SIGNATURE).ok_or(AuthError::Missing(SIGNATURE))?;

    let key_bytes: [u8; 32] = decode_fixed(key_hex).ok_or(AuthError::Malformed(KEY))?;
    let key = VerifyingKey::from_bytes(&key_bytes).map_err(|_| AuthError::Malformed(KEY))?;
    let time: u64 = time.parse().map_err(|_| AuthError::Malformed(TIME))?;
    if !content_sha256.is_empty() && !is_sha256_hex(content_sha256) {
        return Err(AuthError::Malformed(CONTENT_SHA256));
    }
    let signature: [u8; 64] = decode_fixed(signature).ok_or(AuthError::Malformed(SIGNATURE))?;

    if now.abs_diff(time) > MAX_SKEW {
        return Err(AuthError::Stale);
    }
    // verify_strict refuses the weak keys and malleable signatures plain verify allows.
    key.verify_strict(
        &signed_bytes(method, path_and_query, time, content_sha256),
        &Signature::from_bytes(&signature),
    )
    .map_err(|_| AuthError::BadSignature)?;
    Ok(Signed { key: hex::encode(key_bytes), content_sha256: content_sha256.to_string() })
}

/// 64 lowercase hex digits: a SHA-256, and the shape of an object's name.
pub fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn decode_fixed<const N: usize>(s: &str) -> Option<[u8; N]> {
    let mut out = [0u8; N];
    hex::decode_to_slice(s, &mut out).ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    fn check(
        headers: &[(&'static str, String)],
        method: &str,
        path: &str,
        now: u64,
    ) -> Result<Signed, AuthError> {
        verify(method, path, now, |name| headers.iter().find(|(n, _)| *n == name).map(|(_, v)| v.as_str()))
    }

    #[test]
    fn a_signed_request_verifies() {
        let hash = protocol::sha256::hex(b"hello");
        let headers = sign(&key(1), "PUT", "/v1/objects/abc", 1000, &hash);
        let signed = check(&headers, "PUT", "/v1/objects/abc", 1000).unwrap();
        assert_eq!(signed.key, hex::encode(key(1).verifying_key().as_bytes()));
        assert_eq!(signed.content_sha256, hash);
    }

    #[test]
    fn changing_anything_signed_breaks_it() {
        let hash = protocol::sha256::hex(b"hello");
        let headers = sign(&key(1), "PUT", "/v1/objects/abc", 1000, &hash);
        assert_eq!(check(&headers, "DELETE", "/v1/objects/abc", 1000), Err(AuthError::BadSignature));
        assert_eq!(check(&headers, "PUT", "/v1/objects/abd", 1000), Err(AuthError::BadSignature));

        let mut other_hash = headers.clone();
        other_hash[2].1 = protocol::sha256::hex(b"other");
        assert_eq!(check(&other_hash, "PUT", "/v1/objects/abc", 1000), Err(AuthError::BadSignature));

        let mut other_time = headers.clone();
        other_time[1].1 = "1001".into();
        assert_eq!(check(&other_time, "PUT", "/v1/objects/abc", 1000), Err(AuthError::BadSignature));

        let mut other_key = headers.clone();
        other_key[0].1 = hex::encode(key(2).verifying_key().as_bytes());
        assert_eq!(check(&other_key, "PUT", "/v1/objects/abc", 1000), Err(AuthError::BadSignature));
    }

    #[test]
    fn stale_requests_are_refused() {
        let headers = sign(&key(1), "GET", "/v1/vault", 1000, "");
        assert!(check(&headers, "GET", "/v1/vault", 1000 + MAX_SKEW).is_ok());
        assert_eq!(check(&headers, "GET", "/v1/vault", 1001 + MAX_SKEW), Err(AuthError::Stale));
        assert_eq!(check(&headers, "GET", "/v1/vault", 999 - MAX_SKEW), Err(AuthError::Stale));
    }

    #[test]
    fn malformed_headers_are_named() {
        let mut headers = sign(&key(1), "GET", "/v1/vault", 1000, "").to_vec();
        headers[3].1 = "zz".into();
        assert_eq!(check(&headers, "GET", "/v1/vault", 1000), Err(AuthError::Malformed(SIGNATURE)));
        headers.remove(0);
        assert_eq!(check(&headers, "GET", "/v1/vault", 1000), Err(AuthError::Missing(KEY)));
    }
}
