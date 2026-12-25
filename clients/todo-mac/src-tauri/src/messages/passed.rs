//! What each device has been passed, to tell what's new to it, and whether it holds
//! anything that must be taken back.

use std::collections::{BTreeMap, BTreeSet};

use computer_link::messages::Change;
use serde::{Deserialize, Serialize};

/// Fingerprints, by id.
type Prints = BTreeMap<String, u64>;

/// What one device has. No message can be read from it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Passed {
    /// The device's name, to speak of it.
    pub name: String,
    /// It may hold conversations. Said before the first is sent, and until the device has
    /// answered that it keeps none.
    pub holds: bool,
    /// Which database there the rest is about.
    store: String,
    conversations: Prints,
    /// By conversation.
    messages: BTreeMap<String, Prints>,
    /// People's photos, by conversation, then by their addresses.
    photos: BTreeMap<String, Prints>,
}

/// Everything shared, as it is now.
pub struct Now {
    /// The conversations, then their messages.
    changes: Vec<Change>,
    shared: BTreeSet<String>,
    prints: Passed,
}

impl Now {
    pub fn new(shared: BTreeSet<String>, mut changes: Vec<Change>) -> Now {
        let mut prints = Passed::default();
        for change in &mut changes {
            change.bound();
            let print = fingerprint(change);
            match change {
                Change::Conversation(c) => _ = prints.conversations.insert(c.id.clone(), print),
                Change::Message(m) => {
                    prints.messages.entry(m.conversation.clone()).or_default().insert(m.id.clone(), print);
                }
                Change::Photo { conversation, address, .. } => {
                    prints.photos.entry(conversation.clone()).or_default().insert(address.clone(), print);
                }
                Change::Gone { .. } => {}
            }
        }
        Now { changes, shared, prints }
    }
}

impl Passed {
    /// Speak of the database `store` from here on: another has nothing yet.
    pub fn at(&mut self, store: &str) {
        if self.store != store {
            *self = Passed { name: std::mem::take(&mut self.name), holds: self.holds, ..Passed::default() };
            store.clone_into(&mut self.store);
        }
    }

    /// What the device lacks. What's no longer shared isn't mentioned: the list of what's
    /// shared says it.
    pub fn lacks(&self, now: &Now) -> Vec<Change> {
        let new = now.changes.iter().filter(|c| match c {
            Change::Conversation(c) => self.conversations.get(&c.id) != now.prints.conversations.get(&c.id),
            Change::Message(m) => {
                self.print(&m.conversation, &m.id) != now.prints.print(&m.conversation, &m.id)
            }
            Change::Photo { conversation, address, .. } => {
                self.photo(conversation, address) != now.prints.photo(conversation, address)
            }
            Change::Gone { .. } => false,
        });
        let gone = self.messages.iter().filter(|(id, _)| now.shared.contains(*id)).map(|(id, had)| {
            let gone = had.keys().filter(|m| now.prints.print(id, m).is_none());
            (id.clone(), gone.cloned().collect::<Vec<_>>())
        });
        let gone = gone.filter(|(_, messages)| !messages.is_empty());
        let gone = gone.map(|(conversation, messages)| Change::Gone { conversation, messages });
        let bare = self.photos.iter().filter(|(id, _)| now.shared.contains(*id)).flat_map(|(id, had)| {
            let gone = had.keys().filter(|a| now.prints.photo(id, a).is_none());
            gone.map(|a| Change::Photo { conversation: id.clone(), address: a.clone(), jpeg: None })
        });
        new.cloned().chain(gone).chain(bare).collect()
    }

    /// The device doesn't take photos, so it has none.
    pub fn without_photos(&mut self) {
        self.photos.clear();
    }

    fn photo(&self, conversation: &str, address: &str) -> Option<u64> {
        self.photos.get(conversation)?.get(address).copied()
    }

    fn print(&self, conversation: &str, message: &str) -> Option<u64> {
        self.messages.get(conversation)?.get(message).copied()
    }

    /// The device has these `changes`, some of what it [lacked](Self::lacks).
    pub fn stored(&mut self, changes: &[Change], now: &Now) {
        for change in changes {
            match change {
                Change::Conversation(c) => {
                    if let Some(print) = now.prints.conversations.get(&c.id) {
                        self.conversations.insert(c.id.clone(), *print);
                    }
                }
                Change::Message(m) => {
                    if let Some(print) = now.prints.print(&m.conversation, &m.id) {
                        self.messages.entry(m.conversation.clone()).or_default().insert(m.id.clone(), print);
                    }
                }
                Change::Gone { conversation, messages } => {
                    if let Some(had) = self.messages.get_mut(conversation) {
                        had.retain(|id, _| !messages.contains(id));
                    }
                }
                Change::Photo { conversation, address, .. } => {
                    let had = self.photos.entry(conversation.clone()).or_default();
                    match now.prints.photo(conversation, address) {
                        Some(print) => _ = had.insert(address.clone(), print),
                        None => _ = had.remove(address),
                    }
                }
            }
        }
    }

    /// The device has forgotten all but `shared`.
    pub fn only(&mut self, shared: &BTreeSet<String>) {
        self.conversations.retain(|id, _| shared.contains(id));
        self.messages.retain(|id, _| shared.contains(id));
        self.photos.retain(|id, _| shared.contains(id));
        self.holds = !shared.is_empty();
    }
}

/// FNV-1a: the same in every build, as what's kept outlives them.
fn fingerprint(change: &Change) -> u64 {
    let json = serde_json::to_vec(change).expect("a change is JSON");
    json.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3))
}

#[cfg(test)]
mod tests {
    use super::*;
    use computer_link::messages::{Conversation, MAX_TEXT, Message, batches};

    fn now(all: &[(&str, &[(&str, &str)])]) -> Now {
        let mut changes = Vec::new();
        for (id, _) in all {
            changes.push(Change::Conversation(Conversation { id: (*id).into(), ..Default::default() }));
        }
        for (id, messages) in all {
            changes.extend(messages.iter().map(|(m, text)| {
                let (id, conversation, text) = ((*m).into(), (*id).into(), (*text).into());
                Change::Message(Message { id, conversation, text, ..Default::default() })
            }));
        }
        Now::new(all.iter().map(|(id, _)| (*id).to_owned()).collect(), changes)
    }

    /// What's sent, briefly, with the batches answered as the device would.
    fn round(passed: &mut Passed, now: &Now) -> String {
        let lacks = passed.lacks(now);
        let said: Vec<String> = lacks
            .iter()
            .map(|c| match c {
                Change::Conversation(c) => c.id.clone(),
                Change::Message(m) => format!("{}/{}", m.conversation, m.id),
                Change::Gone { conversation, messages } => format!("-{conversation}/{}", messages.join("+")),
                Change::Photo { conversation, address, jpeg } => {
                    format!("{conversation}@{address}={}", jpeg.as_deref().unwrap_or("none"))
                }
            })
            .collect();
        passed.only(&now.shared);
        for batch in batches(lacks) {
            passed.stored(&batch, now);
        }
        let kept = serde_json::to_string(passed).unwrap();
        *passed = serde_json::from_str(&kept).unwrap();
        assert!(passed.lacks(now).is_empty(), "it's all there now");
        said.join(" ")
    }

    #[test]
    fn a_device_is_told_what_it_lacks_and_once() {
        let mut passed = Passed::default();
        passed.at("one");
        let first = now(&[("a", &[("1", "hi"), ("2", "there")]), ("b", &[("3", "yes")])]);
        assert_eq!(round(&mut passed, &first), "a b a/1 a/2 b/3");
        assert!(passed.holds);
        assert_eq!(round(&mut passed, &now(&[("a", &[("2", "edited"), ("4", "new")])])), "a/2 a/4 -a/1");
        // It has forgotten b, so it needs all of it again.
        assert_eq!(round(&mut passed, &now(&[("a", &[]), ("b", &[("3", "yes")])])), "b b/3 -a/2+4");
        passed.at("one");
        assert_eq!(round(&mut passed, &now(&[("a", &[]), ("b", &[("3", "yes")])])), "");
        passed.at("two");
        assert!(passed.holds, "until it says otherwise");
        assert_eq!(round(&mut passed, &now(&[("b", &[("3", "yes")])])), "b b/3");
        assert_eq!(round(&mut passed, &now(&[])), "");
        assert!(!passed.holds);
    }

    #[test]
    fn a_photo_is_sent_once_until_it_changes_or_goes() {
        let mut passed = Passed::default();
        let now = |jpeg: Option<&str>| {
            let mut now = now(&[("a", &[]), ("b", &[])]).changes;
            now.extend(jpeg.map(|j| Change::Photo {
                conversation: "a".into(),
                address: "ada".into(),
                jpeg: Some(j.into()),
            }));
            Now::new(["a", "b"].map(String::from).into(), now)
        };
        assert_eq!(round(&mut passed, &now(Some("one"))), "a b a@ada=one");
        assert_eq!(round(&mut passed, &now(Some("one"))), "");
        assert_eq!(round(&mut passed, &now(Some("two"))), "a@ada=two");
        assert_eq!(round(&mut passed, &now(None)), "a@ada=none");
        assert_eq!(round(&mut passed, &now(None)), "");
        round(&mut passed, &now(Some("one")));
        passed.without_photos();
        assert_eq!(round(&mut passed, &now(None)), "", "one that takes none isn't told to drop any");
    }

    #[test]
    fn what_had_to_be_cut_isnt_sent_again() {
        let mut passed = Passed::default();
        let long = "\0".repeat(MAX_TEXT * 2);
        assert_eq!(round(&mut passed, &now(&[("a", &[("1", &long)])])), "a a/1");
    }
}
