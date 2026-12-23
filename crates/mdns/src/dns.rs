//! DNS messages (RFC 1035), as far as Bonjour needs them: asking one question, and
//! reading the records of an answer. Packets are untrusted input: every read is
//! bounds-checked, compressed names may only point back, and there are limits on
//! everything.

use std::net::Ipv4Addr;

pub const TYPE_A: u16 = 1;
pub const TYPE_PTR: u16 = 12;
pub const TYPE_TXT: u16 = 16;
pub const TYPE_SRV: u16 = 33;
const CLASS_IN: u16 = 1;
/// The most records read from one packet.
const MAX_RECORDS: usize = 256;
/// The most `key=value` pairs read from one TXT record. A printer has about 30.
const MAX_PAIRS: usize = 64;

/// What a record says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Data {
    Ptr(String),
    Srv {
        port: u16,
        target: String,
    },
    A(Ipv4Addr),
    /// Keys, lowercase, and their values.
    Txt(Vec<(String, String)>),
    Other,
}

/// One resource record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// Its owner name, lowercase, without the final dot.
    pub name: String,
    /// The owner name as sent (an instance's own spelling, for showing).
    pub shown: String,
    /// How long it may be kept, in seconds; 0 says it's gone.
    pub ttl: u32,
    pub data: Data,
}

/// A DNS query for `name`'s records of `rtype` (class IN), with id `id`.
pub fn query(id: u16, name: &str, rtype: u16) -> Vec<u8> {
    let mut p = Vec::with_capacity(64);
    p.extend_from_slice(&id.to_be_bytes());
    p.extend_from_slice(&[0, 0]); // a standard query
    p.extend_from_slice(&[0, 1, 0, 0, 0, 0, 0, 0]); // one question
    write_name(&mut p, name);
    p.extend_from_slice(&rtype.to_be_bytes());
    p.extend_from_slice(&CLASS_IN.to_be_bytes());
    p
}

/// The questions in a DNS query, as lowercase names and record types, or None if it
/// isn't a well-formed query.
pub fn questions(p: &[u8]) -> Option<Vec<(String, u16)>> {
    if u16_at(p, 2)? & 0xF800 != 0 {
        return None; // a response, or not a standard query
    }
    let mut at = 12;
    let mut out = Vec::new();
    for _ in 0..u16_at(p, 4)?.min(16) {
        let (labels, end) = read_name(p, at)?;
        out.push((labels.join(".").to_ascii_lowercase(), u16_at(p, end)?));
        at = end + 4;
    }
    Some(out)
}

/// `name` as a message holds it, uncompressed.
pub(crate) fn write_name(p: &mut Vec<u8>, name: &str) {
    for label in split_name(name) {
        let bytes = label.as_bytes();
        let bytes = &bytes[..bytes.len().min(63)];
        p.push(bytes.len() as u8);
        p.extend_from_slice(bytes);
    }
    p.push(0);
}

/// `name`'s labels. An instance name's first label may hold dots ("My NAS v1.2
/// ._smb._tcp.local"), so everything before the service type is one label.
fn split_name(name: &str) -> Vec<&str> {
    let lower = name.to_ascii_lowercase();
    let service = ["._tcp.local", "._udp.local"]
        .iter()
        .find_map(|end| lower.strip_suffix(end))
        .and_then(|before| before.rfind("._"))
        .filter(|&at| at > 0);
    let (instance, rest) = service.map_or((None, name), |at| (Some(&name[..at]), &name[at + 1..]));
    instance.into_iter().chain(rest.split('.').filter(|l| !l.is_empty())).collect()
}

/// Read the name at `at` in `p`: its labels and where the name ends (after a
/// pointer, where the pointer ends). Pointers must point back, so a loop can't
/// be made; names are at most 255 bytes.
fn read_name(p: &[u8], mut at: usize) -> Option<(Vec<String>, usize)> {
    let mut labels = Vec::new();
    let mut end = None;
    let mut length = 0;
    let mut start = at;
    loop {
        let len = *p.get(at)? as usize;
        match len {
            0 => {
                return Some((labels, end.unwrap_or(at + 1)));
            }
            l if l & 0xC0 == 0xC0 => {
                let target = ((l & 0x3F) << 8) | *p.get(at + 1)? as usize;
                if target >= start {
                    return None; // not back: a loop, or nonsense
                }
                end.get_or_insert(at + 2);
                start = target;
                at = target;
            }
            l if l <= 63 => {
                let label = p.get(at + 1..at + 1 + l)?;
                length += l + 1;
                if length > 255 {
                    return None;
                }
                labels.push(String::from_utf8_lossy(label).into_owned());
                at += 1 + l;
            }
            _ => return None,
        }
    }
}

fn u16_at(p: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*p.get(at)?, *p.get(at + 1)?]))
}

/// A TXT record's `key=value` strings (RFC 6763 §6): keys in lowercase, the first of
/// each kept, and a key on its own given an empty value.
fn pairs(mut data: &[u8]) -> Option<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = Vec::new();
    while let Some((&len, rest)) = data.split_first() {
        let (one, after) = rest.split_at_checked(len as usize)?;
        data = after;
        let at = one.iter().position(|&b| b == b'=').unwrap_or(one.len());
        let key = String::from_utf8_lossy(&one[..at]).to_ascii_lowercase();
        if key.is_empty() || out.len() >= MAX_PAIRS || out.iter().any(|(k, _)| *k == key) {
            continue;
        }
        let value = one.get(at + 1..).unwrap_or_default();
        out.push((key, String::from_utf8_lossy(value).into_owned()));
    }
    Some(out)
}

/// The records in a DNS message (answers, authority and additional), or None
/// if it isn't a well-formed response.
pub fn records(p: &[u8]) -> Option<Vec<Record>> {
    let flags = u16_at(p, 2)?;
    if flags & 0x8000 == 0 {
        return None; // a query, not a response
    }
    let questions = u16_at(p, 4)? as usize;
    let count = (u16_at(p, 6)? as usize + u16_at(p, 8)? as usize + u16_at(p, 10)? as usize).min(MAX_RECORDS);
    let mut at = 12;
    for _ in 0..questions.min(16) {
        let (_, end) = read_name(p, at)?;
        at = end + 4;
    }
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let (labels, end) = read_name(p, at)?;
        let rtype = u16_at(p, end)?;
        let rdlength = u16_at(p, end + 8)? as usize;
        let rdata = end + 10;
        let rdata_end = rdata + rdlength;
        p.get(rdata..rdata_end)?;
        let ttl = u32::from(u16_at(p, end + 4)?) << 16 | u32::from(u16_at(p, end + 6)?);
        let data = match rtype {
            TYPE_PTR => Data::Ptr(read_name(p, rdata)?.0.join(".")),
            TYPE_SRV if rdlength >= 7 => {
                Data::Srv { port: u16_at(p, rdata + 4)?, target: read_name(p, rdata + 6)?.0.join(".") }
            }
            TYPE_TXT => Data::Txt(pairs(&p[rdata..rdata_end])?),
            TYPE_A if rdlength == 4 => {
                Data::A(Ipv4Addr::new(p[rdata], p[rdata + 1], p[rdata + 2], p[rdata + 3]))
            }
            _ => Data::Other,
        };
        let shown = labels.join(".");
        out.push(Record { name: shown.to_ascii_lowercase(), shown, ttl, data });
        at = rdata_end;
    }
    Some(out)
}

/// Messages written out for tests.
#[cfg(test)]
pub(crate) mod made {
    use super::split_name;

    /// A name, written out uncompressed.
    pub fn name(n: &str) -> Vec<u8> {
        let mut v = Vec::new();
        for l in split_name(n) {
            v.push(l.len() as u8);
            v.extend_from_slice(l.as_bytes());
        }
        v.push(0);
        v
    }

    pub fn record(owner: &[u8], rtype: u16, rdata: &[u8]) -> Vec<u8> {
        let mut v = owner.to_vec();
        v.extend_from_slice(&rtype.to_be_bytes());
        v.extend_from_slice(&[0x80, 0x01]); // IN, cache flush
        v.extend_from_slice(&120u32.to_be_bytes());
        v.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
        v.extend_from_slice(rdata);
        v
    }

    pub fn response(answers: usize, additional: usize, body: &[u8]) -> Vec<u8> {
        let mut p = vec![0, 7, 0x84, 0x00, 0, 0, 0, answers as u8, 0, 0, 0, additional as u8];
        p.extend_from_slice(body);
        p
    }

    /// A TXT record's data.
    pub fn txt(strings: &[&str]) -> Vec<u8> {
        strings.iter().flat_map(|s| [&[s.len() as u8], s.as_bytes()].concat()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::made::{name, record, response, txt};
    use super::*;

    #[test]
    fn a_query_asks_one_question_and_keeps_an_instance_name_one_label() {
        let q = query(9, "_smb._tcp.local", TYPE_PTR);
        assert_eq!(&q[..12], &[0, 9, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(&q[12..], &[b"\x04_smb\x04_tcp\x05local\x00".as_slice(), &[0, 12, 0, 1]].concat()[..]);
        assert_eq!(split_name("My NAS v1.2._smb._tcp.local"), ["My NAS v1.2", "_smb", "_tcp", "local"]);
        assert_eq!(split_name("a._b Printer._IPP._TCP.local"), ["a._b Printer", "_IPP", "_TCP", "local"]);
        assert_eq!(split_name("tv.local."), ["tv", "local"]);
    }

    #[test]
    fn a_txt_record_is_keys_and_values() {
        let read = |data: &[u8]| {
            let p = response(1, 0, &record(&name("p._ipp._tcp.local"), TYPE_TXT, data));
            records(&p).map(|mut r| r.remove(0).data)
        };
        let pair = |k: &str, v: &str| (k.to_owned(), v.to_owned());
        assert_eq!(
            read(&txt(&["txtvers=1", "Color=T", "note=", "TLS", "a=b=c", "COLOR=F", "=x", ""])),
            Some(Data::Txt(vec![
                pair("txtvers", "1"),
                pair("color", "T"),
                pair("note", ""),
                pair("tls", ""),
                pair("a", "b=c"),
            ]))
        );
        assert_eq!(read(&[]), Some(Data::Txt(vec![])));
        // A string that runs past the record, though not past the packet's other bytes.
        assert_eq!(read(&[5, b'a', b'=', b'b']), None);
        // Bytes that aren't UTF-8 are replaced, and only so many strings are kept.
        assert_eq!(read(&[3, b'a', b'=', 0xFF]), Some(Data::Txt(vec![pair("a", "\u{FFFD}")])));
        let many: Vec<String> = (0..500).map(|n| format!("k{n}=v")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert!(matches!(read(&txt(&many)), Some(Data::Txt(t)) if t.len() == MAX_PAIRS));
    }

    #[test]
    fn broken_and_hostile_packets_are_refused() {
        let mut body = record(&name("_ipp._tcp.local"), TYPE_PTR, &name("p._ipp._tcp.local"));
        body.extend(record(&name("p._ipp._tcp.local"), TYPE_TXT, &txt(&["rp=ipp/print", "Color=T"])));
        let good = response(1, 1, &body);
        assert_eq!(records(&good).unwrap().len(), 2);
        // Cut anywhere: no panic, and nothing half-read is used.
        for n in 0..good.len() {
            assert!(records(&good[..n]).is_none(), "cut at {n}");
        }
        // A pointer to itself, or forwards: refused, not followed forever.
        let looped = response(1, 0, &record(&[0xC0, 12], TYPE_PTR, &name("x.local")));
        assert!(records(&looped).is_none());
        // A query (not a response) is ignored.
        let mut q = good.clone();
        q[2] = 0;
        assert!(records(&q).is_none());
        // Random bytes never panic.
        let mut seed: u32 = 7;
        for _ in 0..5000 {
            let len = (seed % 200) as usize;
            let bytes: Vec<u8> = (0..len)
                .map(|_| {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                    (seed >> 16) as u8
                })
                .collect();
            let _ = records(&bytes);
            // And as the data of a TXT record in a packet that's otherwise right.
            let _ = records(&response(1, 0, &record(&name("p.local"), TYPE_TXT, &bytes)));
        }
    }
}
