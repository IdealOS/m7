//! Looking up a `.local` name against a pretend responder on a loopback port,
//! as macOS answers a one-shot query: straight back to the asking port, with
//! the question repeated and the name compressed.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::Duration;

/// An answer to `q` saying `name` is `ip`, for `ttl` seconds, after a record for
/// another name.
fn reply(q: &[u8], ip: [u8; 4], ttl: u32) -> Vec<u8> {
    let question = &q[12..];
    let mut r = Vec::new();
    r.extend_from_slice(&q[..2]);
    r.extend_from_slice(&[0x84, 0, 0, 1, 0, 2, 0, 0, 0, 0]);
    r.extend_from_slice(question);
    // Another host's address first: not the one asked for.
    r.extend_from_slice(&[5, b'o', b't', b'h', b'e', b'r', 0xc0, 12 + question.len() as u8 - 5 - 6]);
    r.extend_from_slice(&[0, 1, 0x80, 1, 0, 0, 0, 60, 0, 4, 10, 0, 0, 9]);
    // Then the name asked for, as a pointer to the question.
    r.extend_from_slice(&[0xc0, 12, 0, 1, 0x80, 1]);
    r.extend_from_slice(&ttl.to_be_bytes());
    r.extend_from_slice(&[0, 4]);
    r.extend_from_slice(&ip);
    r
}

/// A responder that answers every question with `ip`, after ignoring the first
/// `drop` of them.
fn responder(ip: [u8; 4], drop: usize) -> SocketAddr {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let at = socket.local_addr().unwrap();
    std::thread::spawn(move || {
        let mut buf = [0u8; 1500];
        let mut seen = 0;
        while let Ok((n, from)) = socket.recv_from(&mut buf) {
            seen += 1;
            if seen > drop {
                socket.send_to(&reply(&buf[..n], ip, 120), from).unwrap();
            }
        }
    });
    at
}

#[test]
fn a_local_name_is_found() {
    let at = responder([192, 168, 86, 20], 0);
    let found = mdns::lookup_at("Obama.local", at, Duration::from_secs(2)).unwrap();
    assert_eq!(found, Some((Ipv4Addr::new(192, 168, 86, 20), Duration::from_secs(120))));
}

#[test]
fn a_lost_question_is_asked_again() {
    let at = responder([10, 1, 2, 3], 1);
    let found = mdns::lookup_at("tv.local", at, Duration::from_secs(2)).unwrap();
    assert_eq!(found.map(|f| f.0), Some(Ipv4Addr::new(10, 1, 2, 3)));
}

#[test]
fn nobody_answering_finds_nothing() {
    let quiet = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let found = mdns::lookup_at("tv.local", quiet.local_addr().unwrap(), Duration::from_millis(300)).unwrap();
    assert_eq!(found, None);
}

#[test]
fn only_local_names_are_looked_up_this_way() {
    assert!(mdns::is_local("obama.local"));
    assert!(mdns::is_local("Obama.LOCAL."));
    assert!(!mdns::is_local("local"));
    assert!(!mdns::is_local(".local"));
    assert!(!mdns::is_local("media.example.com"));
    assert!(!mdns::is_local("192.168.1.2"));
}

#[test]
fn the_query_asks_for_an_ipv4_address() {
    let q = mdns::dns::query(7, "tv.local", mdns::dns::TYPE_A);
    assert_eq!(
        q,
        [0, 7, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 2, b't', b'v', 5, b'l', b'o', b'c', b'a', b'l', 0, 0, 1, 0, 1]
    );
}
