//! What has been passed on, to tell what's new.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::Message;

/// The messages passed on so far: by conversation and id, a fingerprint of each. It's for
/// keeping, and nothing can be read from it but how many there are.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen(BTreeMap<String, BTreeMap<String, u64>>);

/// A message that was passed on and isn't among the recent ones any more: it was deleted, it
/// grew old, or its conversation is no longer chosen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Gone {
    pub conversation: String,
    pub id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Changes {
    /// New, or not as they were.
    pub changed: Vec<Message>,
    pub gone: Vec<Gone>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.gone.is_empty()
    }
}

impl Seen {
    /// What's to pass on, now that the recent messages are `now`.
    pub fn changes(&self, now: &[Message]) -> Changes {
        let mut left = self.0.clone();
        let mut changed = Vec::new();
        for m in now {
            let was = left.get_mut(&m.conversation).and_then(|c| c.remove(&m.id));
            if was != Some(fingerprint(m)) {
                changed.push(m.clone());
            }
        }
        let gone = left.into_iter().flat_map(|(conversation, ids)| {
            ids.into_keys().map(move |id| Gone { conversation: conversation.clone(), id })
        });
        Changes { changed, gone: gone.collect() }
    }

    /// `changes`, or some of them, have been passed on.
    pub fn passed_on(&mut self, changes: &Changes) {
        for m in &changes.changed {
            self.0.entry(m.conversation.clone()).or_default().insert(m.id.clone(), fingerprint(m));
        }
        for g in &changes.gone {
            if let Some(ids) = self.0.get_mut(&g.conversation) {
                ids.remove(&g.id);
            }
        }
        self.0.retain(|_, ids| !ids.is_empty());
    }
}

/// FNV-1a: the same in every build, as [`Seen`] outlives them.
fn fingerprint(m: &Message) -> u64 {
    let json = serde_json::to_vec(m).expect("a message is JSON");
    json.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3))
}
