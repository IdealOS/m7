//! The connection between two of the user's computers: one lends its mouse and
//! keyboard, the other is controlled (#1284). `computersd` is the controlled end;
//! the Companion app is the other, through [`client`].
//!
//! ```text
//! TCP, the controlled computer listening on [`PORT`], then
//! frames: length (2 bytes, big-endian) | Noise message, at most 65535 bytes
//! handshake: Noise_XXpsk0_25519_ChaChaPoly_SHA256, three frames, then
//! each frame: one [`Request`] or [`Reply`], as JSON, sealed
//! ```
//!
//! Two things say who's there. The handshake's shared key comes from the vault the
//! user's computers sync through (`VaultKey::computers_key` in backup-crypto), so
//! whoever can't read the vault gets no further than the first frame, and nobody types
//! a pairing code. And each computer has a key of its own, which the other end learns
//! in the handshake, sealed: the user allows and removes computers by it. The keys
//! are fresh for each connection, so reading one later takes more than the vault's key.
//!
//! [`Handshake`] and [`Link`] turn messages into frames and back and touch no
//! socket, so each end does its own waiting.

pub mod client;
pub mod messages;
pub mod relay;

use protocol::scene::{ControlEvent, ControlState};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use snow::{Builder, HandshakeState, TransportState};
use zeroize::Zeroizing;

/// Where a computer that may be controlled listens.
pub const PORT: u16 = 7381;
/// Its service type, for finding it on the home network, then the one it had before the
/// rename to Moxon. A computer answers to both and looks for both, so whichever of two is
/// updated first still finds the other (#1598).
pub const MDNS_SERVICES: [&str; 2] = ["_moxon-control._tcp.local", "_idealos-control._tcp.local"];
/// The biggest frame.
pub const MAX_FRAME: usize = 65535;
/// What sealing adds.
const TAG: usize = 16;
/// The longest computer name kept, in characters.
pub const MAX_NAME: usize = 64;
/// How long a computer in control may say nothing before it's taken for gone. It sends
/// [`Request::Ping`] when it has nothing else to say, every [`PING_EVERY`].
pub const SILENCE: std::time::Duration = std::time::Duration::from_secs(4);
pub const PING_EVERY: std::time::Duration = std::time::Duration::from_secs(1);

const NOISE: &str = "Noise_XXpsk0_25519_ChaChaPoly_SHA256";
/// Both ends must say the same, so this kept the old name (#1598). Nobody sees it.
const PROLOGUE: &[u8] = b"idealos-computers-v1";

/// A computer's own key pair.
pub struct Identity {
    private: Zeroizing<Vec<u8>>,
    public: Vec<u8>,
}

impl Identity {
    pub fn generate() -> Identity {
        let pair = Builder::new(noise()).generate_keypair().expect("the system's random source");
        Identity { private: Zeroizing::new(pair.private), public: pair.public }
    }

    /// What [`Identity::to_hex`] gave.
    pub fn from_hex(kept: &str) -> Option<Identity> {
        let bytes = Zeroizing::new(unhex(kept)?);
        let (private, public) = bytes.split_at_checked(32).filter(|(_, p)| p.len() == 32)?;
        Some(Identity { private: Zeroizing::new(private.to_vec()), public: public.to_vec() })
    }

    /// Both halves, to keep somewhere secret.
    pub fn to_hex(&self) -> Zeroizing<String> {
        Zeroizing::new(hex(&self.private) + &hex(&self.public))
    }

    /// The public half, which others know this computer by.
    pub fn key(&self) -> String {
        hex(&self.public)
    }
}

/// What the lending computer says.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Request {
    /// Take control. Answered by [`Reply::Waiting`] while the user hasn't allowed this
    /// computer, then [`Reply::Started`].
    Start,
    /// What the mouse and keyboard did. Answered by [`Reply::State`].
    Input { events: Vec<ControlEvent> },
    /// Give control back; the connection stays open.
    Stop,
    /// Still here.
    Ping,
    /// This connection is to show the computer's messages here, not for its mouse. It
    /// must come first, and from there on both ends speak [`messages`].
    Messages {
        version: u32,
        /// The user of the Mac lets this device send messages through it. An older Mac doesn't
        /// say, and an older device doesn't ask it to.
        #[serde(default)]
        sends: bool,
    },
}

/// What the controlled computer says.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Reply {
    /// The user must allow this computer first, in Settings there.
    Waiting,
    /// In control from here on.
    Started { state: ControlState },
    /// Where an [`Request::Input`] left things.
    State { state: ControlState },
    /// No longer in control: it stopped, the user there ended it, or it couldn't start.
    Ended { reason: String },
    /// To [`Request::Ping`].
    Pong,
}

/// Why a frame was no good.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// It doesn't open: another vault's computer, or a damaged frame.
    Sealed,
    /// It opens, but says nothing that makes sense.
    Nonsense(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Sealed => f.write_str("it isn't one of this vault's computers"),
            Error::Nonsense(why) => write!(f, "it sent something odd: {why}"),
        }
    }
}

impl std::error::Error for Error {}

fn noise() -> snow::params::NoiseParams {
    NOISE.parse().expect("a known pattern")
}

/// Who's at the other end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    /// Its public key, in hex.
    pub key: String,
    /// What it calls itself.
    pub name: String,
}

/// A handshake under way. The lending computer writes the first frame; then each reads
/// and writes in turn until [`Handshake::done`].
pub struct Handshake {
    state: HandshakeState,
    name: String,
    peer: String,
}

impl Handshake {
    /// The lending computer's side. `shared` is the vault's `computers_key`.
    pub fn lend(me: &Identity, shared: &[u8; 32], name: &str) -> Handshake {
        Handshake::new(me, shared, name, true)
    }

    /// The controlled computer's side.
    pub fn accept(me: &Identity, shared: &[u8; 32], name: &str) -> Handshake {
        Handshake::new(me, shared, name, false)
    }

    fn new(me: &Identity, shared: &[u8; 32], name: &str, lending: bool) -> Handshake {
        let builder = Builder::new(noise())
            .prologue(PROLOGUE)
            .and_then(|b| b.local_private_key(&me.private))
            .and_then(|b| b.psk(0, shared))
            .expect("keys of the right length");
        let state = if lending { builder.build_initiator() } else { builder.build_responder() }
            .expect("everything the pattern needs");
        Handshake { state, name: plain_name(name), peer: String::new() }
    }

    /// The next frame to send.
    pub fn write(&mut self) -> Result<Vec<u8>, Error> {
        // The first frame goes out before the other end has shown it knows the shared
        // key, so it says nothing.
        let first = self.state.is_initiator() && self.state.get_remote_static().is_none();
        let name = if first { "" } else { &self.name };
        let mut out = vec![0; 1024];
        let n = self.state.write_message(name.as_bytes(), &mut out).map_err(|_| Error::Sealed)?;
        out.truncate(n);
        Ok(out)
    }

    /// Read the other end's frame.
    pub fn read(&mut self, frame: &[u8]) -> Result<(), Error> {
        let mut out = vec![0; frame.len()];
        let n = self.state.read_message(frame, &mut out).map_err(|_| Error::Sealed)?;
        if n > 0 {
            self.peer = plain_name(&String::from_utf8_lossy(&out[..n]));
        }
        Ok(())
    }

    pub fn done(&self) -> bool {
        self.state.is_handshake_finished()
    }

    /// Once [`Handshake::done`]: the link, and who's at the other end.
    pub fn finish(self) -> Result<(Link, Peer), Error> {
        let key = hex(self.state.get_remote_static().ok_or(Error::Sealed)?);
        let name = if self.peer.is_empty() { "A computer".into() } else { self.peer };
        let state = self.state.into_transport_mode().map_err(|_| Error::Sealed)?;
        Ok((Link { state }, Peer { key, name }))
    }
}

/// An open connection's sealing. Frames must be opened in the order they were sealed.
pub struct Link {
    state: TransportState,
}

impl Link {
    pub fn seal(&mut self, message: &impl Serialize) -> Result<Vec<u8>, Error> {
        let plain = serde_json::to_vec(message).map_err(|e| Error::Nonsense(e.to_string()))?;
        if plain.len() + TAG > MAX_FRAME {
            return Err(Error::Nonsense("too long a message".into()));
        }
        let mut out = vec![0; plain.len() + TAG];
        let n = self.state.write_message(&plain, &mut out).map_err(|_| Error::Sealed)?;
        out.truncate(n);
        Ok(out)
    }

    pub fn open<T: DeserializeOwned>(&mut self, frame: &[u8]) -> Result<T, Error> {
        let mut out = vec![0; frame.len()];
        let n = self.state.read_message(frame, &mut out).map_err(|_| Error::Sealed)?;
        serde_json::from_slice(&out[..n]).map_err(|e| Error::Nonsense(e.to_string()))
    }
}

/// `name` on one line, without control characters, and not too long.
fn plain_name(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).take(MAX_NAME).collect();
    name.trim().to_owned()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.is_ascii() || !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shake(a: &mut Handshake, b: &mut Handshake) -> Result<(), Error> {
        b.read(&a.write()?)?;
        a.read(&b.write()?)?;
        b.read(&a.write()?)
    }

    #[test]
    fn two_computers_of_a_vault_meet_and_know_each_other() {
        let (mac, pi) = (Identity::generate(), Identity::generate());
        let mut a = Handshake::lend(&mac, &[7; 32], "Josh's\nMac");
        let mut b = Handshake::accept(&pi, &[7; 32], "idealos");
        shake(&mut a, &mut b).unwrap();
        assert!(a.done() && b.done());
        let (mut a, to_pi) = a.finish().unwrap();
        let (mut b, to_mac) = b.finish().unwrap();
        assert_eq!(to_pi, Peer { key: pi.key(), name: "idealos".into() });
        assert_eq!(to_mac, Peer { key: mac.key(), name: "Josh'sMac".into() });

        let say = Request::Input { events: vec![ControlEvent::Key { key: "q".into(), pressed: true }] };
        let frame = a.seal(&say).unwrap();
        assert!(!frame.windows(3).any(|w| w == b"key"), "sealed");
        assert_eq!(b.open::<Request>(&frame).unwrap(), say);
        assert_eq!(b.open::<Request>(&frame), Err(Error::Sealed), "not twice");
        let mut bad = a.seal(&Request::Ping).unwrap();
        bad[0] ^= 1;
        assert_eq!(b.open::<Request>(&bad), Err(Error::Sealed));
    }

    #[test]
    fn another_vaults_computer_gets_no_answer() {
        let mut a = Handshake::lend(&Identity::generate(), &[1; 32], "Mac");
        let mut b = Handshake::accept(&Identity::generate(), &[2; 32], "idealos");
        assert_eq!(b.read(&a.write().unwrap()), Err(Error::Sealed));
        assert!(!b.done());
    }

    #[test]
    fn an_identity_is_the_same_once_kept() {
        let me = Identity::generate();
        let again = Identity::from_hex(&me.to_hex()).unwrap();
        assert_eq!((again.key(), again.to_hex()), (me.key(), me.to_hex()));
        for bad in ["", "abc", "zz", "00", "é"] {
            assert!(Identity::from_hex(bad).is_none(), "{bad}");
        }
    }
}
