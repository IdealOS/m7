//! Just enough XML, by local names: a Word file's prefixes are its writer's to choose.

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::Error;

/// The most elements in one part, and how deep they go: each takes memory, however short
/// it is in the file.
const MAX_ELEMENTS: usize = 500_000;
const MAX_DEPTH: usize = 256;

#[derive(Debug, Default)]
pub struct Element {
    pub name: Box<str>,
    attrs: Box<[(Box<str>, Box<str>)]>,
    pub children: Vec<Element>,
    /// The text right in it.
    pub text: String,
}

impl Element {
    pub fn parse(bytes: &[u8]) -> Result<Element, Error> {
        let text = decoded(bytes).ok_or(Error::NotWord)?;
        let mut reader = Reader::from_str(&text);
        let mut open: Vec<Element> = vec![Element::default()];
        let mut count = 0;
        loop {
            match reader.read_event().map_err(|_| Error::NotWord)? {
                Event::Start(e) => {
                    count += 1;
                    if count > MAX_ELEMENTS || open.len() > MAX_DEPTH {
                        return Err(Error::TooBig);
                    }
                    open.push(started(&e, &reader)?);
                }
                Event::Empty(e) => {
                    count += 1;
                    if count > MAX_ELEMENTS {
                        return Err(Error::TooBig);
                    }
                    let e = started(&e, &reader)?;
                    open.last_mut().ok_or(Error::NotWord)?.children.push(e);
                }
                Event::End(_) => {
                    let done = open.pop().ok_or(Error::NotWord)?;
                    open.last_mut().ok_or(Error::NotWord)?.children.push(done);
                }
                Event::Text(t) => {
                    open.last_mut().ok_or(Error::NotWord)?.text += &t.decode().map_err(|_| Error::NotWord)?;
                }
                Event::CData(t) => {
                    open.last_mut().ok_or(Error::NotWord)?.text += &t.decode().map_err(|_| Error::NotWord)?;
                }
                Event::GeneralRef(r) => {
                    let c = match r.resolve_char_ref() {
                        Ok(Some(c)) => c,
                        Ok(None) => named(&r.into_inner()).ok_or(Error::NotWord)?,
                        Err(_) => return Err(Error::NotWord),
                    };
                    open.last_mut().ok_or(Error::NotWord)?.text.push(c);
                }
                // Word files have none, and one could name entities.
                Event::DocType(_) => return Err(Error::NotWord),
                Event::Eof => break,
                _ => {}
            }
        }
        let mut root = open.pop().filter(|_| open.is_empty()).ok_or(Error::NotWord)?;
        root.children.pop().ok_or(Error::NotWord)
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| &**k == name).map(|(_, v)| &**v)
    }

    pub fn number(&self, name: &str) -> Option<f32> {
        self.attr(name)?.trim().parse().ok().filter(|n: &f32| n.is_finite())
    }

    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| &*c.name == name)
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> {
        self.children.iter().filter(move |c| &*c.name == name)
    }

    /// The `val` of the child `name`.
    pub fn val(&self, name: &str) -> Option<&str> {
        self.child(name)?.attr("val")
    }

    /// The first `name` anywhere in it.
    pub fn find(&self, name: &str) -> Option<&Element> {
        self.children.iter().find_map(|c| if &*c.name == name { Some(c) } else { c.find(name) })
    }

    /// Whether the child `name` turns something on; None without one.
    pub fn flag(&self, name: &str) -> Option<bool> {
        self.child(name).map(|c| !matches!(c.attr("val"), Some("0" | "false" | "off" | "none")))
    }
}

fn started(e: &BytesStart, reader: &Reader<&[u8]>) -> Result<Element, Error> {
    let name = |b: &[u8]| -> Box<str> { String::from_utf8_lossy(b).into() };
    let mut attrs = Vec::new();
    for a in e.attributes() {
        let a = a.map_err(|_| Error::NotWord)?;
        let v = a.decoded_and_normalized_value(quick_xml::XmlVersion::default(), reader.decoder());
        attrs.push((name(a.key.local_name().as_ref()), v.map_err(|_| Error::NotWord)?.into()));
    }
    Ok(Element { name: name(e.local_name().as_ref()), attrs: attrs.into(), ..Element::default() })
}

fn named(name: &[u8]) -> Option<char> {
    Some(match name {
        b"amp" => '&',
        b"lt" => '<',
        b"gt" => '>',
        b"quot" => '"',
        b"apos" => '\'',
        _ => return None,
    })
}

/// It as text: UTF-8, or UTF-16 if it starts by saying so.
fn decoded(bytes: &[u8]) -> Option<String> {
    let wide = |of: fn([u8; 2]) -> u16| {
        let all: Vec<u16> = bytes[2..].as_chunks::<2>().0.iter().map(|&c| of(c)).collect();
        String::from_utf16(&all).ok()
    };
    match bytes {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8(rest.to_vec()).ok(),
        _ => String::from_utf8(bytes.to_vec()).ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reads_names_attributes_and_text() {
        let e = Element::parse(b"<w:a x:v='1 &amp; 2'><w:b>x &lt;&#233;</w:b><c/></w:a>").unwrap();
        assert_eq!((&*e.name, e.attr("v")), ("a", Some("1 & 2")));
        assert_eq!(e.child("b").unwrap().text, "x <\u{e9}");
        assert_eq!(e.children.len(), 2);
    }

    #[test]
    fn what_isnt_whole_or_is_a_trick_is_refused() {
        for bad in ["", "<a>", "<a></b>", "</a>", "<!DOCTYPE a [<!ENTITY x 'y'>]><a>&x;</a>", "<a>&x;</a>"] {
            assert_eq!(Element::parse(bad.as_bytes()).err(), Some(Error::NotWord), "{bad}");
        }
        assert_eq!(Element::parse("<a>".repeat(10_000).as_bytes()).err(), Some(Error::TooBig));
        let wide = format!("<a>{}</a>", "<b/>".repeat(MAX_ELEMENTS));
        assert_eq!(Element::parse(wide.as_bytes()).err(), Some(Error::TooBig));
    }
}
