//! Sealing a key so that only the recovery code opens it, without having the code.
//!
//! The password vault's key (#790) is sealed this way, so a forgotten passphrase can be
//! reset with the code. The device forgets the code after setup, and must not be able
//! to open what it seals: that would make the vault's lock pointless. So the code also
//! gives an X25519 key pair, and the device keeps only its public half.
//!
//! [`seal`] makes a fresh key pair each time and agrees on a key with the public half;
//! HKDF over both public keys turns that into the XChaCha20-Poly1305 key.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use curve25519_dalek::montgomery::MontgomeryPoint;
use zeroize::Zeroizing;

use crate::RecoveryCode;
use crate::keys::hkdf32;

/// The public half of a recovery code's reset key. Not secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResetKey([u8; 32]);

/// Something sealed to a [`ResetKey`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sealed {
    /// The public half of the key pair made for this.
    pub ephemeral: [u8; 32],
    pub nonce: [u8; 24],
    pub sealed: Vec<u8>,
}

impl ResetKey {
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    pub fn from_hex(text: &str) -> Option<ResetKey> {
        let mut key = [0u8; 32];
        hex::decode_to_slice(text, &mut key).ok()?;
        Some(ResetKey(key))
    }
}

impl RecoveryCode {
    fn reset_secret(&self) -> Zeroizing<[u8; 32]> {
        hkdf32(&self.secret()[..], b"reset key")
    }

    /// What to seal to, for this code to open.
    pub fn reset_key(&self) -> ResetKey {
        ResetKey(MontgomeryPoint::mul_base_clamped(*self.reset_secret()).to_bytes())
    }

    /// Open something sealed to this code's [`RecoveryCode::reset_key`], with the same
    /// `aad`. `None` if it was sealed to another, or changed.
    pub fn open_sealed(&self, sealed: &Sealed, aad: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        let key = agree(self.reset_secret(), &sealed.ephemeral, &sealed.ephemeral, &self.reset_key())?;
        let cipher = XChaCha20Poly1305::new_from_slice(&key[..]).expect("a 32-byte key");
        let nonce = XNonce::from(sealed.nonce);
        cipher.decrypt(&nonce, Payload { msg: &sealed.sealed, aad }).ok().map(Zeroizing::new)
    }
}

/// Seal `plain` so that only the code `to` came from opens it. `None` if `to` isn't a
/// usable key.
pub fn seal(to: &ResetKey, plain: &[u8], aad: &[u8]) -> Option<Sealed> {
    let mut secret = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut secret[..]).expect("the system's random source");
    let mut nonce = [0u8; 24];
    getrandom::fill(&mut nonce).expect("the system's random source");
    let ephemeral = MontgomeryPoint::mul_base_clamped(*secret).to_bytes();
    let key = agree(secret, &to.0, &ephemeral, to)?;
    let cipher = XChaCha20Poly1305::new_from_slice(&key[..]).expect("a 32-byte key");
    let sealed = cipher.encrypt(&XNonce::from(nonce), Payload { msg: plain, aad }).ok()?;
    Some(Sealed { ephemeral, nonce, sealed })
}

/// The key two halves agree on: `secret` with the other side's public key `with`, bound
/// to both public keys. `None` for a public key that gives the same for any secret.
fn agree(
    secret: Zeroizing<[u8; 32]>,
    with: &[u8; 32],
    ephemeral: &[u8; 32],
    to: &ResetKey,
) -> Option<Zeroizing<[u8; 32]>> {
    let shared = Zeroizing::new(MontgomeryPoint(*with).mul_clamped(*secret).to_bytes());
    if shared.iter().fold(0, |a, b| a | b) == 0 {
        return None;
    }
    let mut label = b"sealed to reset key v1".to_vec();
    label.extend_from_slice(ephemeral);
    label.extend_from_slice(&to.0);
    Some(hkdf32(&shared[..], &label))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_code_opens_what_is_sealed_to_its_key() {
        let code = RecoveryCode::generate();
        let key = ResetKey::from_hex(&code.reset_key().to_hex()).unwrap();
        let sealed = seal(&key, b"vault key", b"for").unwrap();
        assert_eq!(code.open_sealed(&sealed, b"for").unwrap()[..], b"vault key"[..]);
        assert!(code.open_sealed(&sealed, b"other").is_none());
        assert!(RecoveryCode::generate().open_sealed(&sealed, b"for").is_none());
        let mut changed = sealed.clone();
        changed.sealed[0] ^= 1;
        assert!(code.open_sealed(&changed, b"for").is_none());
        assert_ne!(seal(&key, b"vault key", b"for").unwrap(), sealed, "a fresh key pair each time");
    }

    #[test]
    fn useless_keys_are_refused() {
        assert!(seal(&ResetKey([0; 32]), b"x", b"").is_none());
        assert!(ResetKey::from_hex("ab").is_none());
    }

    #[test]
    fn x25519_matches_rfc_7748() {
        // Section 6.1: Bob's private and public keys.
        let mut secret = [0u8; 32];
        hex::decode_to_slice("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb", &mut secret)
            .unwrap();
        let public = MontgomeryPoint::mul_base_clamped(secret).to_bytes();
        assert_eq!(hex::encode(public), "de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f");
    }
}
