//! Listing the shares a computer offers, over SMB 2: what Files shows after you
//! sign in to a computer found on the network.
//!
//! The kernel's CIFS client mounts a share by name but can't say which shares
//! there are, so this speaks just enough SMB itself: negotiate SMB 2.0.2 or 2.1,
//! sign in with NTLMv2 (wrapped in SPNEGO), sign every message after that with
//! HMAC-SHA256, connect to the `IPC$` share, open the `srvsvc` pipe, and make one
//! DCE/RPC call, `NetrShareEnum` at level 1 (names, types, comments).
//!
//! It runs in `import-reader`'s sandbox, on a TCP connection importd opens and
//! passes it, since everything the computer sends is untrusted: every length
//! and offset is checked before use, messages are capped at [`MAX_MESSAGE`],
//! and the list at [`MAX_SHARES`]. importd checks the names again.
//!
//! Not supported: SMB 3 (its signing needs AES-CMAC; every SMB 3 server also
//! speaks 2.1 unless an administrator turned that off), Kerberos, and checking
//! the signatures of what the computer sends (a forged list could only show
//! wrong names, which then fail to mount).

use std::io::{self, Read, Write};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// A folder a computer shares, as the computer describes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareInfo {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub comment: String,
}

/// The largest SMB message read from the computer.
pub const MAX_MESSAGE: usize = 1 << 20;
/// The most shares read from a list.
pub const MAX_SHARES: usize = 1024;
/// The longest share name or comment read, in UTF-16 units.
const MAX_STRING: u32 = 1024;

/// Sign in to the computer at the other end of `stream` (whose name or address
/// is `host`) as `user`, and list its shares: folders only, not its hidden or
/// administrative ones (`IPC$`, `C$`, names ending in `$`).
pub fn list_shares<S: Read + Write>(
    stream: S,
    host: &str,
    user: &str,
    password: &str,
) -> Result<Vec<ShareInfo>, String> {
    let mut c = Conn::new(stream);
    c.negotiate()?;
    c.sign_in(user, "", password)?;
    c.tree_connect(&format!("\\\\{host}\\IPC$"))?;
    let pipe = c.open_pipe("srvsvc")?;
    let mut rpc = Rpc { conn: &mut c, pipe, call_id: 1 };
    rpc.bind(&SRVSVC, 3)?;
    let reply = rpc.call(OP_NETR_SHARE_ENUM, &share_enum_request())?;
    let all = parse_share_enum(&reply)?;
    Ok(all
        .into_iter()
        .filter(|s| is_folder(s.kind, &s.name))
        .map(|s| ShareInfo { name: s.name, comment: s.comment })
        .collect())
}

/// Whether a share of type `kind` named `name` is a folder people use: a disk
/// share, not marked special, not hidden with a `$`.
fn is_folder(kind: u32, name: &str) -> bool {
    const STYPE_MASK: u32 = 0x0FFF_FFFF;
    const STYPE_SPECIAL: u32 = 0x8000_0000;
    kind & STYPE_MASK == 0 && kind & STYPE_SPECIAL == 0 && !name.ends_with('$') && !name.is_empty()
}

// --- Hashes ---------------------------------------------------------------

/// MD4 (RFC 1320), which NTLM hashes passwords with. Nothing else should use it.
pub fn md4(input: &[u8]) -> [u8; 16] {
    let mut msg = input.to_vec();
    let bits = (input.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bits.to_le_bytes());
    let (mut a, mut b, mut c, mut d) = (0x6745_2301u32, 0xefcd_ab89u32, 0x98ba_dcfeu32, 0x1032_5476u32);
    let f = |x: u32, y: u32, z: u32| (x & y) | (!x & z);
    let g = |x: u32, y: u32, z: u32| (x & y) | (x & z) | (y & z);
    let h = |x: u32, y: u32, z: u32| x ^ y ^ z;
    for block in msg.as_chunks::<64>().0 {
        let mut x = [0u32; 16];
        for (i, w) in block.as_chunks::<4>().0.iter().enumerate() {
            x[i] = u32::from_le_bytes(*w);
        }
        let (aa, bb, cc, dd) = (a, b, c, d);
        for i in [0, 4, 8, 12] {
            a = a.wrapping_add(f(b, c, d)).wrapping_add(x[i]).rotate_left(3);
            d = d.wrapping_add(f(a, b, c)).wrapping_add(x[i + 1]).rotate_left(7);
            c = c.wrapping_add(f(d, a, b)).wrapping_add(x[i + 2]).rotate_left(11);
            b = b.wrapping_add(f(c, d, a)).wrapping_add(x[i + 3]).rotate_left(19);
        }
        const K2: u32 = 0x5a82_7999;
        for i in 0..4 {
            a = a.wrapping_add(g(b, c, d)).wrapping_add(x[i]).wrapping_add(K2).rotate_left(3);
            d = d.wrapping_add(g(a, b, c)).wrapping_add(x[i + 4]).wrapping_add(K2).rotate_left(5);
            c = c.wrapping_add(g(d, a, b)).wrapping_add(x[i + 8]).wrapping_add(K2).rotate_left(9);
            b = b.wrapping_add(g(c, d, a)).wrapping_add(x[i + 12]).wrapping_add(K2).rotate_left(13);
        }
        const K3: u32 = 0x6ed9_eba1;
        for i in [0, 2, 1, 3] {
            a = a.wrapping_add(h(b, c, d)).wrapping_add(x[i]).wrapping_add(K3).rotate_left(3);
            d = d.wrapping_add(h(a, b, c)).wrapping_add(x[i + 8]).wrapping_add(K3).rotate_left(9);
            c = c.wrapping_add(h(d, a, b)).wrapping_add(x[i + 4]).wrapping_add(K3).rotate_left(11);
            b = b.wrapping_add(h(c, d, a)).wrapping_add(x[i + 12]).wrapping_add(K3).rotate_left(15);
        }
        a = a.wrapping_add(aa);
        b = b.wrapping_add(bb);
        c = c.wrapping_add(cc);
        d = d.wrapping_add(dd);
    }
    let mut out = [0u8; 16];
    for (i, v) in [a, b, c, d].iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    out
}

/// HMAC-MD5 (RFC 2104) with a key of at most 64 bytes, as NTLMv2 uses it.
fn hmac_md5(key: &[u8], data: &[u8]) -> [u8; 16] {
    let mut k = [0u8; 64];
    k[..key.len().min(64)].copy_from_slice(&key[..key.len().min(64)]);
    let mut inner = md5::Context::new();
    inner.consume(k.map(|b| b ^ 0x36));
    inner.consume(data);
    let mut outer = md5::Context::new();
    outer.consume(k.map(|b| b ^ 0x5c));
    outer.consume(inner.compute().0);
    outer.compute().0
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let tag = ring::hmac::sign(&ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key), data);
    let mut out = [0u8; 32];
    out.copy_from_slice(tag.as_ref());
    out
}

fn random<const N: usize>() -> [u8; N] {
    use ring::rand::SecureRandom;
    let mut out = [0u8; N];
    // The system's random source failing leaves zeros: a weaker client
    // challenge, not a broken sign-in.
    let _ = ring::rand::SystemRandom::new().fill(&mut out);
    out
}

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

// --- NTLM (MS-NLMP) -------------------------------------------------------

const NTLM_UNICODE: u32 = 0x0000_0001;
const NTLM_REQUEST_TARGET: u32 = 0x0000_0004;
const NTLM_NTLM: u32 = 0x0000_0200;
const NTLM_ALWAYS_SIGN: u32 = 0x0000_8000;
const NTLM_EXTENDED_SESSION_SECURITY: u32 = 0x0008_0000;
const NTLM_TARGET_INFO: u32 = 0x0080_0000;
const NTLM_128: u32 = 0x2000_0000;
const NTLM_56: u32 = 0x8000_0000;
/// What we ask for. Not key exchange: then the session key, which signs
/// messages, is NTLMv2's own session base key.
const NTLM_FLAGS: u32 = NTLM_UNICODE
    | NTLM_REQUEST_TARGET
    | NTLM_NTLM
    | NTLM_ALWAYS_SIGN
    | NTLM_EXTENDED_SESSION_SECURITY
    | NTLM_TARGET_INFO
    | NTLM_128
    | NTLM_56;
const NTLMSSP: &[u8; 8] = b"NTLMSSP\0";

fn ntlm_negotiate() -> Vec<u8> {
    let mut m = NTLMSSP.to_vec();
    m.extend_from_slice(&1u32.to_le_bytes());
    m.extend_from_slice(&NTLM_FLAGS.to_le_bytes());
    m.extend_from_slice(&[0; 16]); // no domain or workstation
    m
}

/// What the computer's challenge says.
#[derive(Debug, PartialEq)]
struct Challenge {
    flags: u32,
    server_challenge: [u8; 8],
    target_info: Vec<u8>,
}

fn parse_challenge(m: &[u8]) -> Option<Challenge> {
    if m.len() < 48 || &m[..8] != NTLMSSP || le32(m, 8)? != 2 {
        return None;
    }
    let len = le16(m, 40)? as usize;
    let at = le32(m, 44)? as usize;
    let target_info = if len == 0 { Vec::new() } else { m.get(at..at.checked_add(len)?)?.to_vec() };
    Some(Challenge { flags: le32(m, 20)?, server_challenge: m[24..32].try_into().ok()?, target_info })
}

/// The time the computer put in its challenge (MsvAvTimestamp), if it did.
fn challenge_time(target_info: &[u8]) -> Option<[u8; 8]> {
    let mut at = 0;
    while at + 4 <= target_info.len() {
        let (id, len) = (le16(target_info, at)?, le16(target_info, at + 2)? as usize);
        let value = target_info.get(at + 4..at + 4 + len)?;
        match id {
            0 => return None,
            7 if len == 8 => return value.try_into().ok(),
            _ => at += 4 + len,
        }
    }
    None
}

/// Now, as Windows counts time: 100 ns steps since 1601.
fn filetime_now() -> [u8; 8] {
    let unix = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let ticks = (unix.as_secs() + 11_644_473_600) * 10_000_000 + u64::from(unix.subsec_nanos() / 100);
    ticks.to_le_bytes()
}

/// An NTLMv2 answer to a challenge, and the session key it makes.
struct Proof {
    nt_response: Vec<u8>,
    session_key: [u8; 16],
}

fn ntlmv2(user: &str, domain: &str, password: &str, c: &Challenge, client: [u8; 8], time: [u8; 8]) -> Proof {
    let nt_hash = md4(&utf16(password));
    let key = hmac_md5(&nt_hash, &utf16(&(user.to_uppercase() + domain)));
    let mut temp = vec![1, 1, 0, 0, 0, 0, 0, 0];
    temp.extend_from_slice(&time);
    temp.extend_from_slice(&client);
    temp.extend_from_slice(&[0; 4]);
    temp.extend_from_slice(&c.target_info);
    temp.extend_from_slice(&[0; 4]);
    let proof = hmac_md5(&key, &[&c.server_challenge[..], &temp].concat());
    Proof { session_key: hmac_md5(&key, &proof), nt_response: [&proof[..], &temp].concat() }
}

fn ntlm_authenticate(user: &str, domain: &str, nt_response: &[u8], flags: u32) -> Vec<u8> {
    let fields: [Vec<u8>; 5] = [vec![0; 24], nt_response.to_vec(), utf16(domain), utf16(user), Vec::new()];
    // Header: signature, type, then LM, NT, domain, user, workstation, session
    // key (each length, length, offset), then flags: 64 bytes.
    let mut payload = Vec::new();
    let mut header = NTLMSSP.to_vec();
    header.extend_from_slice(&3u32.to_le_bytes());
    let mut field = |header: &mut Vec<u8>, bytes: &[u8]| {
        let at = 64 + payload.len();
        header.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
        header.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
        header.extend_from_slice(&(at as u32).to_le_bytes());
        payload.extend_from_slice(bytes);
    };
    for f in &fields {
        field(&mut header, f);
    }
    field(&mut header, &[]); // no encrypted session key
    header.extend_from_slice(&flags.to_le_bytes());
    header.extend_from_slice(&payload);
    header
}

// --- SPNEGO (RFC 4178), just the two tokens a client sends ------------------

const SPNEGO_OID: &[u8] = &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x02];
const NTLMSSP_OID: &[u8] = &[0x2b, 0x06, 0x01, 0x04, 0x01, 0x82, 0x37, 0x02, 0x02, 0x0a];

fn der(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    match content.len() {
        n if n < 0x80 => out.push(n as u8),
        n if n < 0x100 => out.extend_from_slice(&[0x81, n as u8]),
        n => out.extend_from_slice(&[0x82, (n >> 8) as u8, n as u8]),
    }
    out.extend_from_slice(content);
    out
}

fn spnego_init(token: &[u8]) -> Vec<u8> {
    let mechs = der(0xa0, &der(0x30, &der(0x06, NTLMSSP_OID)));
    let body = der(0xa0, &der(0x30, &[mechs, der(0xa2, &der(0x04, token))].concat()));
    der(0x60, &[der(0x06, SPNEGO_OID), body].concat())
}

fn spnego_response(token: &[u8]) -> Vec<u8> {
    der(0xa1, &der(0x30, &der(0xa2, &der(0x04, token))))
}

/// The NTLM message inside the computer's SPNEGO token (or the token itself, if
/// it sent NTLM bare).
fn ntlm_in(token: &[u8]) -> Option<&[u8]> {
    let at = token.windows(8).position(|w| w == NTLMSSP)?;
    Some(&token[at..])
}

// --- SMB 2 (MS-SMB2) ------------------------------------------------------

const NEGOTIATE: u16 = 0;
const SESSION_SETUP: u16 = 1;
const TREE_CONNECT: u16 = 3;
const CREATE: u16 = 5;
const READ: u16 = 8;
const WRITE: u16 = 9;

const STATUS_SUCCESS: u32 = 0;
const STATUS_PENDING: u32 = 0x0000_0103;
const STATUS_BUFFER_OVERFLOW: u32 = 0x8000_0005;
const STATUS_MORE_PROCESSING_REQUIRED: u32 = 0xC000_0016;

const FLAG_ASYNC: u32 = 0x2;
const FLAG_SIGNED: u32 = 0x8;
const SESSION_GUEST_OR_NULL: u16 = 0x3;

/// What a status the computer answered with means for the user.
fn status_text(status: u32) -> String {
    match status {
        // Logon failure, wrong password, no such user, password expired, account
        // disabled, locked out, restricted.
        0xC000_006D | 0xC000_006A | 0xC000_0064 | 0xC000_0071 | 0xC000_0072 | 0xC000_0234 | 0xC000_006E => {
            "the user name or password was refused".into()
        }
        0xC000_0022 => "that account may not list this computer's shares".into(),
        0xC000_00BB => "this computer doesn't offer what's needed to list its shares".into(),
        s => format!("the computer answered 0x{s:08x}"),
    }
}

fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}
fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn le64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

fn short(what: &str) -> String {
    format!("the computer sent a broken {what}")
}

/// One answer from the computer: the whole message, header included, since
/// offsets in a body count from the header's start.
struct Answer {
    status: u32,
    msg: Vec<u8>,
}

impl Answer {
    fn body(&self, at: usize, len: usize) -> Option<&[u8]> {
        self.msg.get(64 + at..64 + at + len)
    }
    /// A buffer the body points to with a 16-bit offset (from the header) and length.
    fn buffer(&self, offset: u16, len: u32) -> Option<&[u8]> {
        let at = offset as usize;
        self.msg.get(at..at.checked_add(len as usize)?)
    }
}

struct Conn<S> {
    s: S,
    message_id: u64,
    session_id: u64,
    tree_id: u32,
    signing_key: Option<[u8; 16]>,
    max_read: u32,
}

impl<S: Read + Write> Conn<S> {
    fn new(s: S) -> Conn<S> {
        Conn { s, message_id: 0, session_id: 0, tree_id: 0, signing_key: None, max_read: 65_536 }
    }

    /// Send command `cmd` with `body`; its answer, skipping interim ones.
    fn exchange(&mut self, cmd: u16, body: &[u8]) -> Result<Answer, String> {
        let id = self.message_id;
        self.message_id += 1;
        let mut m = Vec::with_capacity(64 + body.len());
        m.extend_from_slice(b"\xfeSMB");
        m.extend_from_slice(&64u16.to_le_bytes());
        m.extend_from_slice(&0u16.to_le_bytes()); // credit charge
        m.extend_from_slice(&0u32.to_le_bytes()); // status
        m.extend_from_slice(&cmd.to_le_bytes());
        m.extend_from_slice(&32u16.to_le_bytes()); // credits asked for
        let flags = if self.signing_key.is_some() { FLAG_SIGNED } else { 0 };
        m.extend_from_slice(&flags.to_le_bytes());
        m.extend_from_slice(&0u32.to_le_bytes()); // next command
        m.extend_from_slice(&id.to_le_bytes());
        m.extend_from_slice(&0xfeffu32.to_le_bytes()); // process id
        m.extend_from_slice(&self.tree_id.to_le_bytes());
        m.extend_from_slice(&self.session_id.to_le_bytes());
        m.extend_from_slice(&[0; 16]);
        m.extend_from_slice(body);
        if let Some(key) = self.signing_key {
            let sig = hmac_sha256(&key, &m);
            m[48..64].copy_from_slice(&sig[..16]);
        }
        let len = m.len() as u32;
        let frame = [&[0, (len >> 16) as u8, (len >> 8) as u8, len as u8][..], &m].concat();
        self.s.write_all(&frame).map_err(|e| format!("sending to the computer: {e}"))?;
        loop {
            let a = self.receive()?;
            let (got, flags) = (le64(&a.msg, 24).unwrap_or(0), le32(&a.msg, 16).unwrap_or(0));
            if got != id || (a.status == STATUS_PENDING && flags & FLAG_ASYNC != 0) {
                continue; // an interim answer, or one to nothing we asked
            }
            if le16(&a.msg, 12) != Some(cmd) {
                return Err(short("answer"));
            }
            return Ok(a);
        }
    }

    fn receive(&mut self) -> Result<Answer, String> {
        let read = |e: io::Error| format!("reading from the computer: {e}");
        let mut head = [0u8; 4];
        self.s.read_exact(&mut head).map_err(read)?;
        let len = u32::from_be_bytes([0, head[1], head[2], head[3]]) as usize;
        if head[0] != 0 || !(64..=MAX_MESSAGE).contains(&len) {
            return Err(short("message"));
        }
        let mut msg = vec![0u8; len];
        self.s.read_exact(&mut msg).map_err(read)?;
        if &msg[..4] != b"\xfeSMB" {
            return Err("the computer didn't answer in SMB 2".into());
        }
        Ok(Answer { status: le32(&msg, 8).unwrap_or(u32::MAX), msg })
    }

    fn negotiate(&mut self) -> Result<(), String> {
        let mut b = Vec::new();
        b.extend_from_slice(&36u16.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes()); // two dialects
        b.extend_from_slice(&1u16.to_le_bytes()); // signing enabled
        b.extend_from_slice(&[0; 2]);
        b.extend_from_slice(&0u32.to_le_bytes()); // capabilities
        b.extend_from_slice(&random::<16>()); // client GUID
        b.extend_from_slice(&[0; 8]);
        b.extend_from_slice(&0x0202u16.to_le_bytes());
        b.extend_from_slice(&0x0210u16.to_le_bytes());
        let a = self.exchange(NEGOTIATE, &b)?;
        if a.status != STATUS_SUCCESS {
            return Err(format!("the computer refused SMB 2.0 and 2.1 ({})", status_text(a.status)));
        }
        let fixed = a.body(0, 64).ok_or_else(|| short("negotiation"))?;
        let dialect = le16(fixed, 4).unwrap_or(0);
        if dialect != 0x0202 && dialect != 0x0210 {
            return Err(format!("the computer chose SMB dialect 0x{dialect:04x}"));
        }
        let max_read = le32(fixed, 32).unwrap_or(0);
        self.max_read = max_read.clamp(4096, 65_536);
        Ok(())
    }

    fn session_setup(&mut self, token: &[u8]) -> Result<Answer, String> {
        let mut b = Vec::new();
        b.extend_from_slice(&25u16.to_le_bytes());
        b.push(0); // flags
        b.push(1); // signing enabled
        b.extend_from_slice(&0u32.to_le_bytes()); // capabilities
        b.extend_from_slice(&0u32.to_le_bytes()); // channel
        b.extend_from_slice(&(64u16 + 24).to_le_bytes());
        b.extend_from_slice(&(token.len() as u16).to_le_bytes());
        b.extend_from_slice(&0u64.to_le_bytes()); // previous session
        b.extend_from_slice(token);
        self.exchange(SESSION_SETUP, &b)
    }

    fn sign_in(&mut self, user: &str, domain: &str, password: &str) -> Result<(), String> {
        let a = self.session_setup(&spnego_init(&ntlm_negotiate()))?;
        if a.status != STATUS_MORE_PROCESSING_REQUIRED {
            return Err(status_text(a.status));
        }
        self.session_id = le64(&a.msg, 40).unwrap_or(0);
        let fixed = a.body(0, 8).ok_or_else(|| short("challenge"))?;
        let token = a
            .buffer(le16(fixed, 4).unwrap_or(0), u32::from(le16(fixed, 6).unwrap_or(0)))
            .ok_or_else(|| short("challenge"))?;
        let challenge = ntlm_in(token).and_then(parse_challenge).ok_or_else(|| short("challenge"))?;
        let time = challenge_time(&challenge.target_info).unwrap_or_else(filetime_now);
        let proof = ntlmv2(user, domain, password, &challenge, random::<8>(), time);
        let flags = NTLM_FLAGS & challenge.flags;
        let a = self.session_setup(&spnego_response(&ntlm_authenticate(
            user,
            domain,
            &proof.nt_response,
            flags,
        )))?;
        if a.status != STATUS_SUCCESS {
            return Err(status_text(a.status));
        }
        let session_flags = a.body(2, 2).and_then(|b| le16(b, 0)).unwrap_or(0);
        if session_flags & SESSION_GUEST_OR_NULL == 0 {
            self.signing_key = Some(proof.session_key);
        }
        Ok(())
    }

    fn tree_connect(&mut self, path: &str) -> Result<(), String> {
        let path = utf16(path);
        let mut b = Vec::new();
        b.extend_from_slice(&9u16.to_le_bytes());
        b.extend_from_slice(&[0; 2]);
        b.extend_from_slice(&(64u16 + 8).to_le_bytes());
        b.extend_from_slice(&(path.len() as u16).to_le_bytes());
        b.extend_from_slice(&path);
        let a = self.exchange(TREE_CONNECT, &b)?;
        if a.status != STATUS_SUCCESS {
            return Err(format!("connecting to IPC$: {}", status_text(a.status)));
        }
        self.tree_id = le32(&a.msg, 36).unwrap_or(0);
        Ok(())
    }

    /// Open named pipe `name` on IPC$; its file id.
    fn open_pipe(&mut self, name: &str) -> Result<[u8; 16], String> {
        let name = utf16(name);
        let mut b = Vec::new();
        b.extend_from_slice(&57u16.to_le_bytes());
        b.push(0); // security flags
        b.push(0); // no oplock
        b.extend_from_slice(&2u32.to_le_bytes()); // impersonation
        b.extend_from_slice(&[0; 16]); // create flags, reserved
        b.extend_from_slice(&0x0012_019fu32.to_le_bytes()); // read and write
        b.extend_from_slice(&0u32.to_le_bytes()); // attributes
        b.extend_from_slice(&3u32.to_le_bytes()); // share read and write
        b.extend_from_slice(&1u32.to_le_bytes()); // open an existing one
        b.extend_from_slice(&0x40u32.to_le_bytes()); // not a directory
        b.extend_from_slice(&(64u16 + 56).to_le_bytes());
        b.extend_from_slice(&(name.len() as u16).to_le_bytes());
        b.extend_from_slice(&[0; 8]); // no create contexts
        b.extend_from_slice(&name);
        let a = self.exchange(CREATE, &b)?;
        if a.status != STATUS_SUCCESS {
            return Err(format!("opening the share list service: {}", status_text(a.status)));
        }
        a.body(64, 16).and_then(|f| f.try_into().ok()).ok_or_else(|| short("file id"))
    }

    fn write(&mut self, file: &[u8; 16], data: &[u8]) -> Result<(), String> {
        let mut b = Vec::new();
        b.extend_from_slice(&49u16.to_le_bytes());
        b.extend_from_slice(&(64u16 + 48).to_le_bytes());
        b.extend_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend_from_slice(&0u64.to_le_bytes());
        b.extend_from_slice(file);
        b.extend_from_slice(&[0; 16]); // channel, remaining, channel info, flags
        b.extend_from_slice(data);
        let a = self.exchange(WRITE, &b)?;
        if a.status != STATUS_SUCCESS {
            return Err(format!("asking for the share list: {}", status_text(a.status)));
        }
        Ok(())
    }

    /// Read what the pipe has; whether there's more of the same message.
    fn read(&mut self, file: &[u8; 16], into: &mut Vec<u8>) -> Result<bool, String> {
        let mut b = Vec::new();
        b.extend_from_slice(&49u16.to_le_bytes());
        b.push(0x50); // padding: data right after the header
        b.push(0);
        b.extend_from_slice(&self.max_read.to_le_bytes());
        b.extend_from_slice(&0u64.to_le_bytes());
        b.extend_from_slice(file);
        b.extend_from_slice(&[0; 16]); // minimum, channel, remaining, channel info
        b.push(0);
        let a = self.exchange(READ, &b)?;
        if a.status != STATUS_SUCCESS && a.status != STATUS_BUFFER_OVERFLOW {
            return Err(format!("reading the share list: {}", status_text(a.status)));
        }
        let fixed = a.body(0, 16).ok_or_else(|| short("read"))?;
        let data = a.buffer(u16::from(fixed[2]), le32(fixed, 4).unwrap_or(0)).ok_or_else(|| short("read"))?;
        into.extend_from_slice(data);
        Ok(a.status == STATUS_BUFFER_OVERFLOW)
    }
}

// --- DCE/RPC over the pipe (C706, MS-RPCE) -----------------------------------

/// An interface's UUID, as it goes on the wire, and its major version.
type Syntax = [u8; 16];
/// srvsvc, 4b324fc8-1670-01d3-1278-5a47bf6ee188.
const SRVSVC: Syntax =
    [0xc8, 0x4f, 0x32, 0x4b, 0x70, 0x16, 0xd3, 0x01, 0x12, 0x78, 0x5a, 0x47, 0xbf, 0x6e, 0xe1, 0x88];
/// NDR's transfer syntax, 8a885d04-1ceb-11c9-9fe8-08002b104860, version 2.
const NDR: Syntax =
    [0x04, 0x5d, 0x88, 0x8a, 0xeb, 0x1c, 0xc9, 0x11, 0x9f, 0xe8, 0x08, 0x00, 0x2b, 0x10, 0x48, 0x60];
const OP_NETR_SHARE_ENUM: u16 = 15;
/// The most bytes of answer an RPC call reads.
const MAX_STUB: usize = 4 << 20;

const PDU_REQUEST: u8 = 0;
const PDU_RESPONSE: u8 = 2;
const PDU_FAULT: u8 = 3;
const PDU_BIND: u8 = 11;
const PDU_BIND_ACK: u8 = 12;
const PDU_BIND_NAK: u8 = 13;
const PFC_FIRST: u8 = 1;
const PFC_LAST: u8 = 2;

fn pdu(kind: u8, call_id: u32, body: &[u8]) -> Vec<u8> {
    let mut p = vec![5, 0, kind, PFC_FIRST | PFC_LAST, 0x10, 0, 0, 0];
    p.extend_from_slice(&((16 + body.len()) as u16).to_le_bytes());
    p.extend_from_slice(&0u16.to_le_bytes()); // no authentication
    p.extend_from_slice(&call_id.to_le_bytes());
    p.extend_from_slice(body);
    p
}

/// A fragment the computer sent: its type, flags and body (after the 16-byte header).
struct Fragment<'a> {
    kind: u8,
    flags: u8,
    body: &'a [u8],
}

/// The first whole fragment in `buf`, and its length; None if more is needed.
fn fragment(buf: &[u8]) -> Result<Option<(Fragment<'_>, usize)>, String> {
    if buf.len() < 16 {
        return Ok(None);
    }
    if buf[0] != 5 || buf[4] & 0xf0 != 0x10 {
        return Err(short("RPC fragment"));
    }
    let len = le16(buf, 8).unwrap_or(0) as usize;
    let auth = le16(buf, 10).unwrap_or(0);
    if len < 16 || auth != 0 {
        return Err(short("RPC fragment"));
    }
    match buf.get(16..len) {
        Some(body) => Ok(Some((Fragment { kind: buf[2], flags: buf[3], body }, len))),
        None => Ok(None),
    }
}

struct Rpc<'c, S> {
    conn: &'c mut Conn<S>,
    pipe: [u8; 16],
    call_id: u32,
}

impl<S: Read + Write> Rpc<'_, S> {
    /// Read whole fragments until one says it's the last; `each` gets every one.
    fn receive(&mut self, mut each: impl FnMut(&Fragment) -> Result<(), String>) -> Result<(), String> {
        let mut buf = Vec::new();
        loop {
            while let Some((f, len)) = fragment(&buf)? {
                each(&f)?;
                let last = f.flags & PFC_LAST != 0;
                buf.drain(..len);
                if last {
                    return Ok(());
                }
            }
            if buf.len() > MAX_STUB {
                return Err("the share list is too long".into());
            }
            let before = buf.len();
            let more = self.conn.read(&self.pipe, &mut buf)?;
            if buf.len() == before && !more {
                return Err(short("RPC answer"));
            }
        }
    }

    fn bind(&mut self, interface: &Syntax, major: u16) -> Result<(), String> {
        let mut b = Vec::new();
        b.extend_from_slice(&4280u16.to_le_bytes()); // largest fragment sent
        b.extend_from_slice(&4280u16.to_le_bytes()); // and received
        b.extend_from_slice(&0u32.to_le_bytes()); // new association
        b.extend_from_slice(&[1, 0, 0, 0]); // one context
        b.extend_from_slice(&0u16.to_le_bytes()); // context 0
        b.extend_from_slice(&[1, 0]); // one transfer syntax
        b.extend_from_slice(interface);
        b.extend_from_slice(&major.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(&NDR);
        b.extend_from_slice(&2u32.to_le_bytes());
        let call_id = self.next_call();
        self.conn.write(&self.pipe, &pdu(PDU_BIND, call_id, &b))?;
        let mut accepted = false;
        self.receive(|f| {
            accepted = match f.kind {
                PDU_BIND_ACK => bind_accepted(f.body).ok_or_else(|| short("RPC bind answer"))?,
                PDU_BIND_NAK => false,
                _ => return Err(short("RPC bind answer")),
            };
            Ok(())
        })?;
        if accepted { Ok(()) } else { Err("the computer refused the share list service".into()) }
    }

    /// Call operation `opnum` with `stub`; the answer's stub.
    fn call(&mut self, opnum: u16, stub: &[u8]) -> Result<Vec<u8>, String> {
        let mut b = Vec::new();
        b.extend_from_slice(&(stub.len() as u32).to_le_bytes()); // allocation hint
        b.extend_from_slice(&0u16.to_le_bytes()); // context 0
        b.extend_from_slice(&opnum.to_le_bytes());
        b.extend_from_slice(stub);
        let call_id = self.next_call();
        self.conn.write(&self.pipe, &pdu(PDU_REQUEST, call_id, &b))?;
        let mut out = Vec::new();
        self.receive(|f| match f.kind {
            PDU_RESPONSE if f.body.len() >= 8 => {
                out.extend_from_slice(&f.body[8..]);
                if out.len() > MAX_STUB { Err("the share list is too long".into()) } else { Ok(()) }
            }
            PDU_FAULT => {
                Err(format!("the share list service failed (0x{:08x})", le32(f.body, 8).unwrap_or(0)))
            }
            _ => Err(short("RPC answer")),
        })?;
        Ok(out)
    }

    fn next_call(&mut self) -> u32 {
        self.call_id += 1;
        self.call_id
    }
}

/// Whether a bind acknowledgement's first result accepts our context.
fn bind_accepted(body: &[u8]) -> Option<bool> {
    // max xmit, max recv, association group, then the secondary address
    // (length-prefixed), padded so what follows sits at a multiple of 4 from the
    // fragment's start (16 bytes before the body).
    let addr_len = le16(body, 8)? as usize;
    let mut at = 10 + addr_len;
    at += (4 - (16 + at) % 4) % 4;
    let results = *body.get(at)?;
    if results == 0 {
        return Some(false);
    }
    Some(le16(body, at + 4)? == 0)
}

// --- NDR for NetrShareEnum (MS-SRVS 3.1.4.8) ----------------------------------

/// NetrShareEnum's request for level 1: no server name, an empty container,
/// as much as the computer will send, from the start.
fn share_enum_request() -> Vec<u8> {
    let mut s = Vec::new();
    for v in [
        0u32,        // ServerName: null
        1,           // InfoStruct.Level
        1,           // its union's tag
        0x0002_0000, // the container pointer
        0,           // EntriesRead
        0,           // Buffer: null
        0xffff_ffff, // PreferedMaximumLength
        0x0002_0004, // ResumeHandle pointer
        0,           // and its value
    ] {
        s.extend_from_slice(&v.to_le_bytes());
    }
    s
}

/// A share as listed, before filtering.
#[derive(Debug, PartialEq)]
struct Listed {
    name: String,
    kind: u32,
    comment: String,
}

struct Ndr<'a> {
    b: &'a [u8],
    at: usize,
}

impl Ndr<'_> {
    fn u32(&mut self) -> Result<u32, String> {
        self.at = self.at.next_multiple_of(4);
        let v = le32(self.b, self.at).ok_or_else(|| short("share list"))?;
        self.at += 4;
        Ok(v)
    }

    /// A conformant, varying UTF-16 string (without its closing NUL).
    fn string(&mut self) -> Result<String, String> {
        let (max, offset, actual) = (self.u32()?, self.u32()?, self.u32()?);
        if offset != 0 || actual > max || actual > MAX_STRING {
            return Err(short("share list"));
        }
        let bytes = self.b.get(self.at..self.at + actual as usize * 2).ok_or_else(|| short("share list"))?;
        self.at += bytes.len();
        let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        let s = String::from_utf16_lossy(&units);
        Ok(s.trim_end_matches('\0').to_owned())
    }
}

fn parse_share_enum(stub: &[u8]) -> Result<Vec<Listed>, String> {
    let mut r = Ndr { b: stub, at: 0 };
    let (level, tag, container) = (r.u32()?, r.u32()?, r.u32()?);
    if level != 1 || tag != 1 || container == 0 {
        return Err(short("share list"));
    }
    let count = r.u32()? as usize;
    let buffer = r.u32()?;
    let mut shares = Vec::new();
    if buffer != 0 {
        let max = r.u32()? as usize;
        if max != count || count > MAX_SHARES {
            return Err(short("share list"));
        }
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            entries.push((r.u32()?, r.u32()?, r.u32()?));
        }
        for (name, kind, comment) in entries {
            let name = if name != 0 { r.string()? } else { String::new() };
            let comment = if comment != 0 { r.string()? } else { String::new() };
            shares.push(Listed { name, kind, comment });
        }
    }
    let _total = r.u32()?;
    if r.u32()? != 0 {
        r.u32()?; // the resume handle
    }
    match r.u32()? {
        0 => Ok(shares),
        // ERROR_MORE_DATA: the first part is still a list worth showing.
        234 => Ok(shares),
        e => Err(format!("the share list service failed (error {e})")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn md4_matches_rfc_1320() {
        assert_eq!(hex(&md4(b"")), "31d6cfe0d16ae931b73c59d7e0c089c0");
        assert_eq!(hex(&md4(b"abc")), "a448017aaf21d8525fc10ae87aa6729d");
        assert_eq!(hex(&md4(b"message digest")), "d9130a8164549fe818874806e1c7014b");
        let long = b"12345678901234567890123456789012345678901234567890123456789012345678901234567890";
        assert_eq!(hex(&md4(long)), "e33b4ddc9c38f2199c3e7b164fcc0536");
        // NTLM's password hash of "Password" (MS-NLMP 4.2.2.1.2).
        assert_eq!(hex(&md4(&utf16("Password"))), "a4f49c406510bdcab6824ee7c30fd852");
    }

    #[test]
    fn hmac_md5_matches_rfc_2104() {
        let key = [0x0b; 16];
        assert_eq!(hex(&hmac_md5(&key, b"Hi There")), "9294727a3638bb1c13f48ef8158bfc9d");
        assert_eq!(
            hex(&hmac_md5(b"Jefe", b"what do ya want for nothing?")),
            "750c783e6ab0b503eaa86e310a5db738"
        );
    }

    /// MS-NLMP 4.2.4: NTLMv2 for "User" in "Domain" with password "Password".
    #[test]
    fn ntlmv2_matches_the_specification() {
        let target_info = [
            &[0x02, 0x00, 0x0c, 0x00][..],
            &utf16("Domain"),
            &[0x01, 0x00, 0x0c, 0x00],
            &utf16("Server"),
            &[0, 0, 0, 0],
        ]
        .concat();
        let c = Challenge {
            flags: 0,
            server_challenge: [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef],
            target_info,
        };
        let p = ntlmv2("User", "Domain", "Password", &c, [0xaa; 8], [0; 8]);
        assert_eq!(hex(&p.nt_response[..16]), "68cd0ab851e51c96aabc927bebef6a1c");
        assert_eq!(hex(&p.session_key), "8de40ccadbc14a82f15cb0ad0de95ca3");
    }

    #[test]
    fn a_challenge_is_read_from_inside_spnego() {
        let info = [&[0x07, 0x00, 0x08, 0x00][..], &[1, 2, 3, 4, 5, 6, 7, 8], &[0, 0, 0, 0]].concat();
        let mut m = NTLMSSP.to_vec();
        m.extend_from_slice(&2u32.to_le_bytes());
        m.extend_from_slice(&[0; 8]); // target name
        m.extend_from_slice(&0x00e2_8215u32.to_le_bytes());
        m.extend_from_slice(&[9; 8]);
        m.extend_from_slice(&[0; 8]);
        m.extend_from_slice(&(info.len() as u16).to_le_bytes());
        m.extend_from_slice(&(info.len() as u16).to_le_bytes());
        m.extend_from_slice(&48u32.to_le_bytes());
        m.extend_from_slice(&info);
        let token = spnego_response(&m);
        let c = ntlm_in(&token).and_then(parse_challenge).unwrap();
        assert_eq!(c.server_challenge, [9; 8]);
        assert_eq!(c.flags, 0x00e2_8215);
        assert_eq!(challenge_time(&c.target_info), Some([1, 2, 3, 4, 5, 6, 7, 8]));
        // Cut anywhere, it's refused rather than read past its end.
        for n in 0..m.len() {
            let cut = parse_challenge(&m[..n]);
            assert!(cut.is_none() || n >= 48 + info.len(), "{n}");
        }
    }

    #[test]
    fn the_authenticate_message_points_at_its_fields() {
        let m = ntlm_authenticate("josh", "", &[7; 40], NTLM_FLAGS);
        assert_eq!(&m[..8], NTLMSSP);
        let field = |i: usize| {
            let (len, at) = (le16(&m, 12 + i * 8).unwrap() as usize, le32(&m, 16 + i * 8).unwrap() as usize);
            m[at..at + len].to_vec()
        };
        assert_eq!(field(0), vec![0; 24]);
        assert_eq!(field(1), vec![7; 40]);
        assert_eq!(field(3), utf16("josh"));
        assert_eq!(le32(&m, 60), Some(NTLM_FLAGS));
    }

    #[test]
    fn spnego_lengths_are_der() {
        let t = spnego_init(&[0; 300]);
        assert_eq!(t[0], 0x60);
        assert_eq!(t[1], 0x82);
        assert_eq!(u16::from_be_bytes([t[2], t[3]]) as usize, t.len() - 4);
        assert_eq!(ntlm_in(&spnego_init(&ntlm_negotiate())).map(<[u8]>::len), Some(32));
    }

    /// NDR the way a computer writes NetrShareEnum's answer.
    fn share_enum_answer(shares: &[(&str, u32, &str)], error: u32) -> Vec<u8> {
        let mut s = Vec::new();
        let put = |s: &mut Vec<u8>, v: u32| s.extend_from_slice(&v.to_le_bytes());
        let string = |s: &mut Vec<u8>, text: &str| {
            let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
            for v in [units.len() as u32, 0, units.len() as u32] {
                s.extend_from_slice(&v.to_le_bytes());
            }
            s.extend(units.iter().flat_map(|u| u.to_le_bytes()));
            while !s.len().is_multiple_of(4) {
                s.push(0);
            }
        };
        for v in [1, 1, 0x20000, shares.len() as u32, 0x20004, shares.len() as u32] {
            put(&mut s, v);
        }
        for (i, (_, kind, _)) in shares.iter().enumerate() {
            put(&mut s, 0x20008 + i as u32 * 8);
            put(&mut s, *kind);
            put(&mut s, 0x2000c + i as u32 * 8);
        }
        for (name, _, comment) in shares {
            string(&mut s, name);
            string(&mut s, comment);
        }
        for v in [shares.len() as u32, 0x20100, 0, error] {
            put(&mut s, v);
        }
        s
    }

    #[test]
    fn a_share_list_is_read_and_only_folders_kept() {
        let stub = share_enum_answer(
            &[
                ("Music", 0, "Everything I own"),
                ("IPC$", 0x8000_0003, "IPC Service"),
                ("Photos", 0, ""),
                ("hidden$", 0, ""),
                ("Printer", 1, ""),
            ],
            0,
        );
        let listed = parse_share_enum(&stub).unwrap();
        assert_eq!(listed.len(), 5);
        assert_eq!(listed[0], Listed { name: "Music".into(), kind: 0, comment: "Everything I own".into() });
        let folders: Vec<&str> =
            listed.iter().filter(|s| is_folder(s.kind, &s.name)).map(|s| s.name.as_str()).collect();
        assert_eq!(folders, ["Music", "Photos"]);
        assert!(parse_share_enum(&share_enum_answer(&[], 5)).unwrap_err().contains("error 5"));
    }

    #[test]
    fn broken_share_lists_are_refused() {
        let stub = share_enum_answer(&[("Music", 0, "x"), ("Photos", 0, "")], 0);
        for n in 0..stub.len() {
            assert!(parse_share_enum(&stub[..n]).is_err(), "cut at {n}");
        }
        // A count far bigger than what follows.
        let mut huge = stub.clone();
        huge[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        huge[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_share_enum(&huge).is_err());
        // A string claiming more than its room.
        let mut long = stub.clone();
        let at = 24 + 2 * 12;
        long[at..at + 4].copy_from_slice(&5000u32.to_le_bytes());
        long[at + 8..at + 12].copy_from_slice(&5000u32.to_le_bytes());
        assert!(parse_share_enum(&long).is_err());
        let mut seed = 7u64;
        for _ in 0..5000 {
            let len = (seed % 200) as usize;
            let junk: Vec<u8> = (0..len)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    seed as u8
                })
                .collect();
            let _ = parse_share_enum(&junk);
            let _ = fragment(&junk);
            let _ = bind_accepted(&junk);
            let _ = parse_challenge(&junk);
            let _ = challenge_time(&junk);
        }
    }

    #[test]
    fn rpc_fragments_and_bind_answers_are_read() {
        let p = pdu(PDU_RESPONSE, 2, &[1, 2, 3, 4, 5, 6, 7, 8, 9]);
        let (f, len) = fragment(&p).unwrap().unwrap();
        assert_eq!((f.kind, f.flags, len), (PDU_RESPONSE, PFC_FIRST | PFC_LAST, p.len()));
        assert!(fragment(&p[..p.len() - 1]).unwrap().is_none(), "waits for the rest");
        // A bind ack with secondary address "\PIPE\srvsvc" and one accepted result.
        let mut body = vec![0xb8, 0x10, 0xb8, 0x10, 1, 0, 0, 0];
        let addr = b"\\PIPE\\srvsvc\0";
        body.extend_from_slice(&(addr.len() as u16).to_le_bytes());
        body.extend_from_slice(addr);
        while (16 + body.len()) % 4 != 0 {
            body.push(0);
        }
        body.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 0]);
        body.extend_from_slice(&NDR);
        body.extend_from_slice(&2u32.to_le_bytes());
        assert_eq!(bind_accepted(&body), Some(true));
        let at = body.len() - 20 - 4;
        body[at] = 2; // provider rejection
        assert_eq!(bind_accepted(&body), Some(false));
    }

    #[test]
    fn a_request_asks_for_level_one() {
        let r = share_enum_request();
        assert_eq!(r.len(), 36);
        assert_eq!(le32(&r, 4), Some(1));
    }
}
