//! An installed app's source, for the Inspector's Source tab (`inspect_source`).
//!
//! Apps are installed with their TypeScript files packed in one, `sources.json`
//! (see `app_host::modules`), a blob their `App` document names. It's read here
//! as the app itself (`"as"`): an app may always read its own `App` document and
//! its blobs, so this reaches that app's code and nothing else, whoever asks.
//! Whether they may ask is settled before (`Desktop::inspect_source`).

use std::collections::BTreeMap;

use bus_client::Client;
use protocol::bus::BusError;
use protocol::db::{self, DocsResult};
use protocol::scene::{InspectSourceResult, MAX_SOURCE_FILE_BYTES, NO_SOURCE};
use serde::Deserialize;
use serde_json::json;

/// What `sources.json` holds, as much as this needs.
#[derive(Debug, Deserialize)]
struct Packed {
    entry: String,
    files: BTreeMap<String, String>,
}

fn error(code: &str, message: impl Into<String>) -> BusError {
    BusError { code: code.into(), message: message.into() }
}

/// The files app `app` was installed with, and the text of `file`, if given.
pub async fn read(bus: &Client, app: &str, file: Option<&str>) -> Result<InspectSourceResult, BusError> {
    let failed = |message: String| error("failed", message);
    let query = json!({"type": "App", "where": {"id": app}, "limit": 1, "as": app});
    let found =
        bus.request(db::SERVICE, db::method::QUERY, query).await.map_err(|e| failed(e.to_string()))?;
    let found: DocsResult = serde_json::from_value(found).map_err(|e| failed(e.to_string()))?;
    let Some(doc) = found.docs.into_iter().next() else {
        return Err(error(
            NO_SOURCE,
            format!("{app} isn't installed here, so there's no source of it to show."),
        ));
    };
    let entry = doc.data.get("entry").and_then(|e| e.as_str());
    if entry == Some("app.wasm") {
        return Err(error(
            NO_SOURCE,
            format!("{app} is compiled to WebAssembly, so its source isn't on the device."),
        ));
    }
    if entry != Some("sources.json") {
        return Err(error(
            NO_SOURCE,
            format!(
                "{app} was installed as one JavaScript bundle, without its source files. Build and install it again to see them here."
            ),
        ));
    }
    let hash = doc
        .data
        .get("bundle")
        .and_then(|b| b.get("$blob"))
        .and_then(|h| h.as_str())
        .ok_or_else(|| failed(format!("{app}'s App document names no code")))?;
    let bytes = crate::bus::fetch_blob(bus, hash, Some(app)).await.map_err(failed)?;
    let (app, file) = (app.to_owned(), file.map(str::to_owned));
    // Hundreds of kilobytes of JSON: not on the thread that answers apps.
    tokio::task::spawn_blocking(move || pick(app, &bytes, file.as_deref()))
        .await
        .map_err(|e| failed(e.to_string()))?
}

/// The answer from `sources.json`'s `bytes`.
fn pick(app: String, bytes: &[u8], file: Option<&str>) -> Result<InspectSourceResult, BusError> {
    let mut packed: Packed = serde_json::from_slice(bytes)
        .map_err(|e| error("failed", format!("{app}'s installed sources make no sense: {e}")))?;
    let text = match file {
        None => None,
        Some(file) => {
            let text = (packed.files.get_mut(file).map(std::mem::take))
                .ok_or_else(|| error("not_found", format!("{app} wasn't installed with a file {file}")))?;
            if text.len() > MAX_SOURCE_FILE_BYTES {
                let message =
                    format!("{file} is {} bytes; at most {MAX_SOURCE_FILE_BYTES} can be shown", text.len());
                return Err(error("too_large", message));
            }
            Some(text)
        }
    };
    Ok(InspectSourceResult { app, entry: packed.entry, files: packed.files.into_keys().collect(), text })
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str = "org.example.notes";

    fn packed(big: &str) -> Vec<u8> {
        json!({"entry": "apps/notes/src/main.ts", "imports": {}, "assets": {}, "files": {
            "sdk/src/index.ts": "export {};",
            "apps/notes/src/main.ts": "one\ntwo\n",
            "apps/notes/src/big.ts": big,
        }})
        .to_string()
        .into_bytes()
    }

    #[test]
    fn the_files_are_listed_and_one_is_read() {
        let list = pick(APP.into(), &packed(""), None).unwrap();
        assert_eq!(list.files, ["apps/notes/src/big.ts", "apps/notes/src/main.ts", "sdk/src/index.ts"]);
        assert_eq!((list.entry.as_str(), list.text), ("apps/notes/src/main.ts", None));
        let one = pick(APP.into(), &packed(""), Some("apps/notes/src/main.ts")).unwrap();
        assert_eq!(one.text.as_deref(), Some("one\ntwo\n"));
        assert_eq!(one.files, list.files, "the one read is still listed");
    }

    #[test]
    fn only_a_file_it_was_installed_with_is_read() {
        for file in ["apps/notes/src/gone.ts", "../../etc/passwd", "/etc/passwd", ""] {
            let e = pick(APP.into(), &packed(""), Some(file)).unwrap_err();
            assert_eq!(e.code, "not_found", "{file:?}");
        }
        let e =
            pick(APP.into(), &packed(&"x".repeat(MAX_SOURCE_FILE_BYTES + 1)), Some("apps/notes/src/big.ts"));
        assert_eq!(e.unwrap_err().code, "too_large");
        assert_eq!(pick(APP.into(), b"not json", None).unwrap_err().code, "failed");
    }
}
