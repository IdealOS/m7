//! Installing apps: what `osctl app install` and `app-host --install` share.
//!
//! An installed app is an `App` document (see `schemas/App.json`) whose `bundle`
//! is the blob holding its JavaScript. Installing stores the bundle with
//! `put_blob`, then creates the document or updates the one with the same app id;
//! session's `launch` then starts it, or restarts it if it was running.

use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};

use bus_client::{CallError, Client};
use protocol::db::{self, Doc, DocsResult};
use protocol::perm::{self, Grant, GrantsResult, Rule};
use protocol::session;
use serde::Deserialize;
use serde_json::{Value, json};

/// What an app says about itself: `manifest.json` beside a built bundle, or the
/// `idealos` section of the app's `package.json`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Manifest {
    /// Reverse-DNS app id, such as `org.idealos.notes`.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
    /// Started by `app-host --install` at boot.
    #[serde(default)]
    pub autostart: bool,
    /// What the app needs, granted when it's installed (see [`grant`]).
    #[serde(default)]
    pub permissions: Vec<Rule>,
    /// The document types it shows: session's `open` opens a document of one
    /// of these in it, granting it read access to that document alone.
    #[serde(default)]
    pub opens: Vec<String>,
}

impl Manifest {
    /// Read `manifest.json`, or the `idealos` section of a `package.json`.
    pub fn read(path: &Path) -> Result<Manifest, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let json: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        let section = json.get("idealos").cloned().unwrap_or(json.clone());
        let mut m: Manifest = serde_json::from_value(section)
            .map_err(|e| format!("{}: not an app manifest: {e}", path.display()))?;
        if m.version.is_none() {
            m.version = json.get("version").and_then(Value::as_str).map(str::to_owned);
        }
        if !valid_app_id(&m.id) {
            return Err(format!("{}: {:?} is not a reverse-DNS app id", path.display(), m.id));
        }
        if let Some(bad) = m.opens.iter().find(|t| !protocol::db::valid_type(t)) {
            return Err(format!("{}: opens {bad:?}, which is not a document type", path.display()));
        }
        Ok(m)
    }
}

/// App ids are reverse-DNS names: two or more dot-separated segments of letters,
/// digits and `-` (as the broker checks).
pub fn valid_app_id(id: &str) -> bool {
    id.split('.').count() >= 2
        && id.split('.').all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

/// Whether `name` can be an app's folder: letters, digits, `-` and `_`, not
/// starting with `-`. A dot rules a folder out, so a backup copy such as
/// `inspector.pre-memory` isn't taken for an app.
pub fn plain_folder_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The apps `app-host --install DIR` would install, and what it skipped.
#[derive(Debug, Default)]
pub struct Scan {
    /// Each app's folder and manifest, in folder-name order, one per app id.
    pub apps: Vec<(PathBuf, Manifest)>,
    /// Why folders were left out, one message each, for the log.
    pub skipped: Vec<String>,
}

/// Find the apps under `dir`: each folder with a `manifest.json` and an
/// `app.js`. Folders whose names aren't plain (see [`plain_folder_name`]) and
/// unreadable manifests are skipped. When two folders give the same app id,
/// the first by name wins and the other is skipped, since installing both
/// would leave whichever came last in the database.
pub fn scan(dir: &Path) -> Result<Scan, String> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join("manifest.json").is_file() && p.join("app.js").is_file())
        .collect();
    entries.sort();
    let mut scan = Scan::default();
    for app in entries {
        let name = app.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if !plain_folder_name(name) {
            scan.skipped.push(format!("skipping {}: not a plain app folder name", app.display()));
            continue;
        }
        let manifest = match Manifest::read(&app.join("manifest.json")) {
            Ok(m) => m,
            Err(e) => {
                scan.skipped.push(e);
                continue;
            }
        };
        if let Some((first, _)) = scan.apps.iter().find(|(_, m)| m.id == manifest.id) {
            scan.skipped.push(format!(
                "skipping {}: it is also app {}, which {} already gives (that one wins)",
                app.display(),
                manifest.id,
                first.display()
            ));
            continue;
        }
        scan.apps.push((app, manifest));
    }
    Ok(scan)
}

/// What installing did.
#[derive(Debug, Clone, PartialEq)]
pub struct Installed {
    /// The App document's id.
    pub doc: String,
    /// The bundle's blob hash.
    pub hash: String,
    /// Whether the bundle or manifest differed from what was installed.
    pub changed: bool,
}

/// Install the bundle at `bundle` as the app `manifest` describes.
pub async fn install(bus: &Client, manifest: &Manifest, bundle: &Path) -> Result<Installed, CallError> {
    let file = std::fs::File::open(bundle).map_err(|e| local(format!("{}: {e}", bundle.display())))?;
    let reply = bus
        .request_with(db::SERVICE, db::method::PUT_BLOB, Value::Null, vec![OwnedFd::from(file)], None)
        .await?;
    let hash = reply.result["hash"].as_str().ok_or_else(|| local("put_blob gave no hash".into()))?.to_owned();
    let data = json!({
        "id": manifest.id,
        "name": manifest.name,
        "version": manifest.version,
        "entry": "app.js",
        "bundle": {"$blob": hash},
        "autostart": manifest.autostart,
        "permissions": manifest.permissions,
        "opens": manifest.opens,
    });
    match find(bus, &manifest.id).await? {
        Some(doc) => {
            let changed = doc.data.iter().any(|(k, v)| data.get(k) != Some(v))
                || data.as_object().is_some_and(|d| d.keys().any(|k| !doc.data.contains_key(k)));
            if changed {
                bus.request(db::SERVICE, db::method::UPDATE, json!({"id": doc.id, "patch": data})).await?;
            }
            Ok(Installed { doc: doc.id, hash, changed })
        }
        None => {
            let created =
                bus.request(db::SERVICE, db::method::CREATE, json!({"type": "App", "data": data})).await?;
            let doc = created["id"].as_str().unwrap_or_default().to_owned();
            Ok(Installed { doc, hash, changed: true })
        }
    }
}

/// Grant app `manifest` the permissions it lists, through permd, returning what
/// was newly granted. Installing from the system image or with `osctl` (both
/// trusted) grants them without a prompt.
pub async fn grant(bus: &Client, manifest: &Manifest) -> Result<Vec<Grant>, CallError> {
    if manifest.permissions.is_empty() {
        return Ok(Vec::new());
    }
    let params = json!({"app": manifest.id, "rules": manifest.permissions});
    let made = bus.request(perm::SERVICE, perm::method::GRANT, params).await?;
    let made: GrantsResult = serde_json::from_value(made).map_err(|e| local(e.to_string()))?;
    Ok(made.grants)
}

/// The installed `App` document for app `id`, if there is one.
pub async fn find(bus: &Client, id: &str) -> Result<Option<Doc>, CallError> {
    let found = bus
        .request(db::SERVICE, db::method::QUERY, json!({"type": "App", "where": {"id": id}, "limit": 1}))
        .await?;
    let docs: DocsResult = serde_json::from_value(found).map_err(|e| local(e.to_string()))?;
    Ok(docs.docs.into_iter().next())
}

/// Every installed app's document.
pub async fn installed(bus: &Client) -> Result<Vec<Doc>, CallError> {
    let found = bus.request(db::SERVICE, db::method::QUERY, json!({"type": "App", "limit": 1000})).await?;
    let docs: DocsResult = serde_json::from_value(found).map_err(|e| local(e.to_string()))?;
    Ok(docs.docs)
}

/// The JavaScript of installed app `id`.
pub async fn fetch_bundle(bus: &Client, id: &str) -> Result<String, CallError> {
    let doc = find(bus, id).await?.ok_or_else(|| local(format!("no app {id} is installed")))?;
    let hash = doc.data.get("bundle").and_then(|b| b.get("$blob")).and_then(Value::as_str);
    let hash = hash.ok_or_else(|| local(format!("app {id} has no bundle")))?;
    let reply =
        bus.request_with(db::SERVICE, db::method::GET_BLOB, json!({"hash": hash}), Vec::new(), None).await?;
    let fd = reply.fds.into_iter().next().ok_or_else(|| local("get_blob sent no descriptor".into()))?;
    let mut text = String::new();
    std::io::Read::read_to_string(&mut std::fs::File::from(fd), &mut text)
        .map_err(|e| local(format!("reading app {id}'s bundle: {e}")))?;
    Ok(text)
}

/// Ask session to start app `id` (or restart it).
pub async fn launch(bus: &Client, id: &str) -> Result<(), CallError> {
    bus.request(session::SERVICE, session::method::LAUNCH, json!({"app": id})).await.map(drop)
}

fn local(message: String) -> CallError {
    CallError::Bus(protocol::BusError { code: "app_host".into(), message })
}
