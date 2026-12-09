//! How each feed's fetching is going, kept in feedd's own file rather than on
//! the Feed (apps have no use for an ETag, and a fetch that changed nothing
//! then changes no document).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// One feed's fetching.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedState {
    /// The URL these are for: a Feed whose `url` changes starts afresh.
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
    /// When it was last fetched, in ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched: Option<i64>,
    /// When to fetch it next, in ms.
    #[serde(default)]
    pub next: i64,
    #[serde(default)]
    pub failures: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The web page this feed was found on, when the user gave a page's
    /// address: a feed found that way that is a page too isn't followed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub found_from: Option<String>,
    /// The [`crate::engine::PARSER_VERSION`] that last read it. One from an
    /// older feedd is fetched in full (no ETag) and its items' HTML rebuilt,
    /// so what a newer parser finds (an enclosure's picture) reaches items
    /// already kept.
    #[serde(default)]
    pub parser: u32,
}

/// Every feed's, by Feed id, and where they're saved.
#[derive(Debug, Default)]
pub struct State {
    pub feeds: BTreeMap<String, FeedState>,
    path: Option<PathBuf>,
}

impl State {
    /// In memory only (tests).
    pub fn in_memory() -> State {
        State::default()
    }

    /// Read from `path`, or empty if there's none or it's unreadable (a feed
    /// fetched again in full costs little).
    pub fn load(path: &Path) -> State {
        let feeds =
            std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        State { feeds, path: Some(path.to_owned()) }
    }

    /// Write it out, replacing the file whole.
    pub fn save(&self) {
        let Some(path) = &self.path else { return };
        let tmp = path.with_extension("tmp");
        let r = serde_json::to_vec_pretty(&self.feeds)
            .map_err(std::io::Error::from)
            .and_then(|json| std::fs::write(&tmp, json))
            .and_then(|()| std::fs::rename(&tmp, path));
        if let Err(e) = r {
            log::warn!("feedd: couldn't save {}: {e}", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("feedd-state-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let mut s = State::load(&path);
        assert!(s.feeds.is_empty());
        s.feeds.insert(
            "f1".into(),
            FeedState {
                url: "https://a.example/".into(),
                etag: Some("e".into()),
                next: 5,
                ..FeedState::default()
            },
        );
        s.save();
        assert_eq!(State::load(&path).feeds, s.feeds);
        std::fs::write(&path, "garbage").unwrap();
        assert!(State::load(&path).feeds.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
