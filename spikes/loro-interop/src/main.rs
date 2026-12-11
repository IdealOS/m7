//! Rust half of the interop check with loro-crdt and @noble/ciphers (see README.md).
//!
//! `write DIR`: a Todo-shaped Loro doc as dbd stores it (root map `data`), its
//! snapshot, the version vector after it, an update after that, and an
//! XChaCha20-Poly1305 ciphertext. `merge DIR`: imports what the JS half wrote (a
//! concurrent edit from another peer, and a ciphertext) and prints the merge.
use chacha20poly1305::aead::{AeadInOut, KeyInit};
use chacha20poly1305::{Tag, XChaCha20Poly1305, XNonce};
use loro::{ExportMode, LoroDoc, LoroList, LoroMap};
use std::fs;

fn main() {
    let out = std::env::args().nth(1).unwrap();
    let step = std::env::args().nth(2).unwrap();
    if step == "write" {
        // A Todo shaped as dbd stores it: root map "data".
        let doc = LoroDoc::new();
        doc.set_peer_id(1).unwrap();
        let data = doc.get_map("data");
        data.insert("title", "Buy milk").unwrap();
        data.insert("start", "inbox").unwrap();
        data.insert("order", 1i64).unwrap();
        let tags = data.insert_container("tags", LoroList::new()).unwrap();
        tags.push("errand").unwrap();
        let cl = data.insert_container("checklist", LoroList::new()).unwrap();
        let item = cl.push_container(LoroMap::new()).unwrap();
        item.insert("id", "a").unwrap();
        item.insert("text", "oat").unwrap();
        item.insert("done", false).unwrap();
        doc.commit();
        fs::write(format!("{out}/rs-snapshot.bin"), doc.export(ExportMode::Snapshot).unwrap()).unwrap();
        let v1 = doc.oplog_vv();
        fs::write(format!("{out}/rs-vv1.bin"), v1.encode()).unwrap();
        data.insert("when", "2026-12-11").unwrap();
        doc.commit();
        fs::write(format!("{out}/rs-update.bin"), doc.export(ExportMode::updates(&v1)).unwrap()).unwrap();
        // An XChaCha20-Poly1305 vector, as backup-crypto seals a chunk.
        let key = [7u8; 32];
        let nonce = [9u8; 24];
        let aad = b"todo-sync";
        let mut buf = b"loro update bytes".to_vec();
        let tag = XChaCha20Poly1305::new(&key.into())
            .encrypt_inout_detached(&XNonce::from(nonce), aad, buf.as_mut_slice().into())
            .unwrap();
        buf.extend_from_slice(&tag);
        fs::write(format!("{out}/rs-sealed.hex"), hex::encode(&buf)).unwrap();
        println!("rust wrote snapshot, update, sealed");
    } else {
        // Merge what JS wrote into the Rust doc: concurrent edits from peer 2.
        let doc = LoroDoc::new();
        doc.set_peer_id(1).unwrap();
        doc.import(&fs::read(format!("{out}/rs-snapshot.bin")).unwrap()).unwrap();
        doc.import(&fs::read(format!("{out}/rs-update.bin")).unwrap()).unwrap();
        doc.import(&fs::read(format!("{out}/js-update.bin")).unwrap()).unwrap();
        let sealed = hex::decode(fs::read_to_string(format!("{out}/js-sealed.hex")).unwrap()).unwrap();
        let (ct, tag) = sealed.split_at(sealed.len() - 16);
        let mut buf = ct.to_vec();
        XChaCha20Poly1305::new(&[7u8; 32].into())
            .decrypt_inout_detached(
                &XNonce::from([9u8; 24]),
                b"todo-sync",
                buf.as_mut_slice().into(),
                &Tag::try_from(tag).unwrap(),
            )
            .expect("JS ciphertext opens in Rust");
        println!("rust opened js ciphertext: {}", String::from_utf8(buf).unwrap());
        let v = format!("{:?}", doc.get_deep_value());
        println!("rust merged: {v}");
    }
}
