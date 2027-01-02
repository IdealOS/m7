//! Having the server's copy removed of files the user erased from every device.
//!
//! The server lets no device delete ([`backup_server`'s docs](../../../../docs/backup-server.md)),
//! only ask for an object to go 30 days later. Each device does so for the files it erased, as
//! the user asked it or another device ([`remove`]):
//!
//! 1. **Ask:** a big file's parts are objects of their own, which are to be deleted. A small
//!    one is in a pack, with documents and other files: the pack is to be replaced by
//!    the same pack with the file's bytes blanked out, so that everything else in it stays
//!    where backups say it is. A pack left with nothing else in it is deleted.
//! 2. **Tell** the vault, in its sync records, under the type [`TYPE`].
//! 3. **Forget** where the file was ([`State::take_in`]), here and on every device that
//!    hears. A device that still needs it (the same picture in another document) then
//!    finds it isn't uploaded, and uploads it again, which calls the removal off.
//!
//! In that order, so a device that needs the file hears only once the server has been
//! asked. Cut short, it's all done again with the next round, which changes nothing twice.

use std::collections::{BTreeMap, HashSet};

use backup_crypto::sync::{Payload, SyncKeys};
use backup_crypto::{ObjectKind, VaultKey};
use serde::{Deserialize, Serialize};

use super::client::{Asked, Client};
use super::files::Told;
use super::format::pack_index;
use super::run::{Source, seal};
use super::state::{Located, State};
use super::{Error, Result};

/// The type of the records saying which files are to go, and the id of their log.
pub const TYPE: &str = "$erased";
/// Files told of in one record.
const PER_RECORD: usize = 1000;
/// Times a pack is blanked again because another device blanked some of it first.
const TRIES: usize = 5;

/// A file the server is to let go of, and the objects its parts were in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gone {
    pub hash: String,
    pub parts: Vec<GonePart>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GonePart {
    pub sha256: String,
    pub object: String,
}

/// Ask the server to remove its copies of the files `source`'s database has erased since
/// the last time. Returns how many files that was: none from a server that can't,
/// which is asked again next time.
pub fn remove(source: &Source, vault: &VaultKey, client: &Client, state: &mut State) -> Result<usize> {
    let erased = db::export::Reader::open(source.db)
        .and_then(|mut r| r.read(|r| r.erased_blobs()))
        .map_err(|e| Error::Local(format!("reading the database: {e}")))?;
    let (mut going, mut seen) = (Vec::new(), Vec::new());
    for (hash, at, unwanted) in erased {
        if state.saw_erased(&hash, at)? {
            continue;
        }
        if unwanted {
            let parts = state.parts(&hash)?;
            if !parts.is_empty() {
                going.push((hash.clone(), parts));
            }
        }
        seen.push((hash, at));
    }
    if !going.is_empty() && !client.removes()? {
        return Ok(0);
    }
    for going in going.chunks(PER_RECORD) {
        // Packs are blanked once each, whatever number of files go from them.
        let mut packs: BTreeMap<&str, Vec<&Located>> = BTreeMap::new();
        let mut alone: HashSet<&str> = HashSet::new();
        for part in going.iter().flat_map(|(_, parts)| parts) {
            if part.at.packed {
                packs.entry(&part.at.object).or_default().push(&part.at);
            } else {
                alone.insert(&part.at.object);
            }
        }
        for object in alone {
            client.ask_removal(object, None)?;
        }
        for (pack, parts) in packs {
            match blank(vault, client, pack, &parts) {
                // Nobody can read it, so there's nothing in it to remove.
                Err(Error::Damaged { why, .. }) => log::warn!("removing erased files: {why}"),
                other => other?,
            }
        }
        let gone: Vec<Gone> = going
            .iter()
            .map(|(hash, parts)| Gone {
                hash: hash.clone(),
                parts: parts
                    .iter()
                    .map(|p| GonePart { sha256: p.sha256.clone(), object: p.at.object.clone() })
                    .collect(),
            })
            .collect();
        let bytes = serde_json::to_vec(&gone).expect("files serialize");
        let payload = Payload { id: TYPE.into(), doc_type: TYPE.into(), created: 0, updated: None, bytes };
        let (log, record) = SyncKeys::new(vault).seal(&payload);
        client.sync_append(&log, &record)?;
        state.take_in(&[Told::Erased(gone)])?;
    }
    state.forget_gone()?;
    state.set_saw_erased(&seen)?;
    Ok(going.len())
}

/// Have `pack` replaced by itself without `parts`.
fn blank(vault: &VaultKey, client: &Client, pack: &str, parts: &[&Located]) -> Result<()> {
    for _ in 0..TRIES {
        // What's blanked already stays so: build on the newest replacement waiting.
        let waiting = client.replacement(pack)?;
        let over = waiting.as_deref().map(protocol::sha256::hex).unwrap_or_default();
        let plain = match waiting {
            Some(sealed) => super::restore::open(vault, ObjectKind::Pack, pack, &sealed)?,
            None => match client.get("objects", pack, super::restore::MOST)? {
                Some(sealed) => super::restore::open(vault, ObjectKind::Pack, pack, &sealed)?,
                None => return Ok(()),
            },
        };
        let Some(blanked) =
            without(&plain, parts).map_err(|why| Error::Damaged { object: pack.to_owned(), why })?
        else {
            return Ok(());
        };
        let asked = match blanked {
            Some(plain) => {
                let sealed = seal(vault, ObjectKind::Pack, pack, &plain)?;
                client.ask_removal(pack, Some((&sealed, &over)))?
            }
            None => client.ask_removal(pack, None)?,
        };
        match asked {
            Asked::Stale => continue,
            Asked::Done => return Ok(()),
        }
    }
    Err(Error::Server(format!("other devices keep changing {pack}")))
}

/// `pack` with `parts` blanked out; none if they all are already. Within, none if nothing
/// whole is left in it.
#[allow(clippy::type_complexity)]
fn without(pack: &[u8], parts: &[&Located]) -> std::result::Result<Option<Option<Vec<u8>>>, String> {
    let items = pack_index(pack)?;
    let mut plain = pack.to_vec();
    for part in parts {
        // Only what the index lists, so nothing else in the pack can be hit.
        if let Some(i) = items.iter().find(|i| i.offset == part.offset && i.len == part.len) {
            plain[i.offset as usize..(i.offset + i.len) as usize].fill(0);
        }
    }
    if plain == pack {
        return Ok(None);
    }
    let whole = items
        .iter()
        .any(|i| protocol::sha256::hex(&plain[i.offset as usize..(i.offset + i.len) as usize]) == i.sha256);
    Ok(Some(whole.then_some(plain)))
}

/// The files a record of type [`TYPE`] tells of.
pub(super) fn read(record: &[u8]) -> std::result::Result<Vec<Gone>, String> {
    serde_json::from_slice(record).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::format::PackBuilder;
    use super::*;

    #[test]
    fn blanking_part_of_a_pack_leaves_the_rest_where_it_was() {
        let mut pack = PackBuilder::default();
        for piece in [&b"document"[..], b"picture", b"another"] {
            pack.add(&protocol::sha256::hex(piece), piece);
        }
        let (plain, items) = pack.finish();
        let at = |i: usize| Located {
            object: "p".into(),
            offset: items[i].offset,
            len: items[i].len,
            packed: true,
        };
        let (doc, picture, another) = (at(0), at(1), at(2));
        let once = without(&plain, &[&picture]).unwrap().unwrap().unwrap();
        assert_eq!(&once[..22], b"document\0\0\0\0\0\0\0another");
        assert_eq!((once.len(), pack_index(&once).unwrap()), (plain.len(), items));
        assert_eq!(without(&once, &[&picture]).unwrap(), None, "done already");
        let off = Located { offset: 1, ..doc.clone() };
        assert_eq!(without(&plain, &[&off]).unwrap(), None, "not a piece of it");
        assert_eq!(without(&once, &[&doc, &another]).unwrap(), Some(None), "nothing left");
    }
}
