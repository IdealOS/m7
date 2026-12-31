//! The zip a file is, and the parts in it. Nothing is unpacked before it's asked
//! for, and never more than [`MAX_UNPACKED`] in all: a zip can say it's small and not be.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{Cursor, Read, Write};

use crate::Error;
use crate::xml::Element;

/// The most files in one.
const MAX_PARTS: usize = 4_000;
/// The most that's unpacked, in bytes, and of one part that's XML.
const MAX_UNPACKED: u64 = 256 * 1024 * 1024;
const MAX_XML: u64 = 32 * 1024 * 1024;
/// How the files older Office made start, and those with a password.
const COMPOUND: &[u8] = &[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1];

pub struct Package<'a> {
    zip: RefCell<zip::ZipArchive<Cursor<&'a [u8]>>>,
    left: Cell<u64>,
}

/// What a part's relationships say, by id.
#[derive(Default)]
pub struct Links(HashMap<String, Link>);

pub struct Link {
    /// The end of its type: `image`.
    pub kind: String,
    /// The part, or outside the file, the address.
    pub target: String,
    pub outside: bool,
}

impl Links {
    pub fn get(&self, id: &str) -> Option<&Link> {
        self.0.get(id)
    }

    pub fn all(&self) -> impl Iterator<Item = (&str, &Link)> {
        self.0.iter().map(|(id, l)| (id.as_str(), l))
    }

    pub fn of(&self, kind: &str) -> Option<&Link> {
        self.0.values().find(|l| l.kind == kind && !l.outside)
    }
}

impl<'a> Package<'a> {
    pub fn open(bytes: &'a [u8]) -> Result<Package<'a>, Error> {
        if bytes.len() > crate::MAX_FILE {
            return Err(Error::TooBig);
        }
        if bytes.starts_with(COMPOUND) {
            let name: Vec<u8> = "EncryptedPackage".encode_utf16().flat_map(u16::to_le_bytes).collect();
            let locked = bytes.windows(name.len()).any(|w| w == name);
            return Err(if locked { Error::Locked } else { Error::Old });
        }
        let zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| Error::Damaged)?;
        if zip.len() > MAX_PARTS {
            return Err(Error::TooBig);
        }
        Ok(Package { zip: RefCell::new(zip), left: Cell::new(MAX_UNPACKED) })
    }

    /// The bytes of part `name`, None if there's none, and an error if it's over `most`.
    pub fn bytes(&self, name: &str, most: u64) -> Result<Option<Vec<u8>>, Error> {
        let mut zip = self.zip.borrow_mut();
        let file = match zip.by_name(name) {
            Ok(f) => f,
            Err(zip::result::ZipError::FileNotFound) => return Ok(None),
            Err(_) => return Err(Error::Damaged),
        };
        // What it says its size is may not be so: it's what comes out that counts.
        let most = most.min(self.left.get());
        let mut out = Vec::new();
        file.take(most + 1).read_to_end(&mut out).map_err(|_| Error::Damaged)?;
        if out.len() as u64 > most {
            return Err(Error::TooBig);
        }
        self.left.set(self.left.get() - out.len() as u64);
        Ok(Some(out))
    }

    /// Part `name`, which is XML.
    pub fn xml(&self, name: &str) -> Result<Option<Element>, Error> {
        self.bytes(name, MAX_XML)?.map(|b| Element::parse(&b)).transpose()
    }

    /// One the document can do without, if it can be read. Being too big is still an error.
    pub fn extra(&self, name: &str) -> Result<Option<Element>, Error> {
        match self.xml(name) {
            Err(Error::Damaged) => Ok(None),
            other => other,
        }
    }

    /// The relationships of part `name` ("" for the file's own).
    pub fn links(&self, name: &str) -> Result<Links, Error> {
        let (folder, file) = name.rsplit_once('/').unwrap_or(("", name));
        let slash = if folder.is_empty() { "" } else { "/" };
        let Some(root) = self.extra(&format!("{folder}{slash}_rels/{file}.rels"))? else {
            return Ok(Links::default());
        };
        let link = |r: &Element| {
            let outside = r.attr("TargetMode") == Some("External");
            let target = r.attr("Target")?;
            let target = if outside { target.to_owned() } else { resolved(folder, target) };
            let kind = r.attr("Type")?.rsplit('/').next()?.to_owned();
            Some((r.attr("Id")?.to_owned(), Link { kind, target, outside }))
        };
        Ok(Links(root.all("Relationship").filter_map(link).collect()))
    }
}

/// A file of `parts`, in this order.
pub fn packed<'p>(parts: impl IntoIterator<Item = (&'p str, &'p [u8])>) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in parts {
        z.start_file(name, zip::write::SimpleFileOptions::default()).expect("a name of our own");
        z.write_all(bytes).expect("memory");
    }
    z.finish().expect("memory").into_inner()
}

/// The name of the part `target` is, said in one in `folder`.
fn resolved(folder: &str, target: &str) -> String {
    let mut at: Vec<&str> = if target.starts_with('/') { vec![] } else { folder.split('/').collect() };
    for step in target.split('/') {
        match step {
            "" | "." => {}
            ".." => {
                at.pop();
            }
            s => at.push(s),
        }
    }
    at.retain(|s| !s.is_empty());
    at.join("/")
}

#[cfg(test)]
mod tests {
    use super::resolved;

    #[test]
    fn targets_are_names_of_parts() {
        assert_eq!(resolved("word", "media/a.png"), "word/media/a.png");
        assert_eq!(resolved("word", "/word/media/a.png"), "word/media/a.png");
        assert_eq!(resolved("word", "../../../etc/passwd"), "etc/passwd");
        assert_eq!(resolved("", "word/document.xml"), "word/document.xml");
    }
}
