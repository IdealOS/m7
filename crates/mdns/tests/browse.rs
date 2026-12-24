//! Browsing against a pretend responder on a loopback port, which loses the first
//! question and answers each of the others with only what it asked for.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::Duration;

use mdns::browse::{Browse, IPP, IPPS, browse_at};
use mdns::dns::{TYPE_A, TYPE_PTR, TYPE_SRV, TYPE_TXT};

/// A name whose first label is `first`, and the rest of it.
fn name(first: &str, rest: &str) -> Vec<u8> {
    let labels = std::iter::once(first).chain(rest.split('.')).filter(|l| !l.is_empty());
    let mut v: Vec<u8> = labels.flat_map(|l| [&[l.len() as u8], l.as_bytes()].concat()).collect();
    v.push(0);
    v
}

/// The answer to question `q` from a printer that only offers plain IPP.
fn reply(q: &[u8]) -> Option<Vec<u8>> {
    let (owner, kind) = q[12..].split_at(q.len() - 16);
    let instance = name("Laser v1.2", IPP);
    let host = name("laser", "local");
    let rtype = u16::from_be_bytes([kind[0], kind[1]]);
    let data = match rtype {
        TYPE_PTR if owner == name("", IPP) => instance,
        TYPE_SRV if owner == instance => [vec![0, 0, 0, 0, 2, 0x77], host].concat(),
        TYPE_TXT if owner == instance => b"\x0crp=ipp/print\x07Color=T".to_vec(),
        TYPE_A if owner == host => vec![10, 0, 0, 9],
        _ => return None,
    };
    let mut r = [&q[..2], &[0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0], owner].concat();
    r.extend_from_slice(&rtype.to_be_bytes());
    r.extend_from_slice(&[0x80, 1, 0, 0, 0, 120]);
    r.extend_from_slice(&(data.len() as u16).to_be_bytes());
    r.extend(data);
    Some(r)
}

#[test]
fn a_printer_is_found_though_questions_are_lost_and_answers_are_short() {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let at: SocketAddr = socket.local_addr().unwrap();
    std::thread::spawn(move || {
        let mut buf = [0u8; 1500];
        let mut seen = 0;
        while let Ok((n, from)) = socket.recv_from(&mut buf) {
            seen += 1;
            if seen > 1
                && let Some(r) = reply(&buf[..n])
            {
                socket.send_to(&r, from).unwrap();
            }
        }
    });
    let what = Browse { services: &[IPP, IPPS], txt: true, wait: Duration::from_millis(400) };
    let found = browse_at(what, at).unwrap();
    assert_eq!(found.len(), 1);
    let f = &found[0];
    assert_eq!((f.name.as_str(), f.service.as_str()), ("Laser v1.2", IPP));
    assert_eq!((f.host.as_str(), f.port, f.address), ("laser.local", 631, Some(Ipv4Addr::new(10, 0, 0, 9))));
    assert_eq!((f.txt["rp"].as_str(), f.txt["color"].as_str()), ("ipp/print", "T"));
}
