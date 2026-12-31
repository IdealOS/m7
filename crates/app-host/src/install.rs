//! Installing apps: what `osctl app install` and `app-host --install` share.
//!
//! An installed app is an `App` document (see `schemas/App.json`) whose `bundle`
//! is the blob holding its code, and whose `entry` says which kind of code that
//! is: `sources.json`, the app's TypeScript sources as `tools/build-app.ts` packs
//! them (see [`crate::modules`]), `app.wasm`, a WebAssembly component (see
//! `sdk/wit/app.wit`), or `app.js`, one JavaScript bundle. Installing stores the bundle with
//! `put_blob`, then creates the document or updates the one with the same app id;
//! session's `launch` then starts it, or restarts it if it was running.
//!
//! Files in an `assets` folder beside the bundle (the images an app ships with)
//! are stored as blobs too, and listed by name in the document's `assets`. An app
//! may read its own App document, so it may read those blobs: `image` nodes show
//! them by hash, which `tools/build-app.ts` builds into the bundle.

use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};

use bus_client::{CallError, Client};
use protocol::db::{self, Doc, DocsResult};
use protocol::keymap::Bindings;
use protocol::perm::{self, Grant, GrantsResult, Rule};
use protocol::{renamed, session};
use serde::Deserialize;
use serde_json::{Value, json};

/// What an app says about itself: `manifest.json` beside a built bundle, or the
/// `moxon` section of the app's `package.json`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Manifest {
    /// Reverse-DNS app id, such as `org.moxon-os.notes`.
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
    /// The URL schemes it shows (`https`, `http`, `mailto`; `settings` for Settings
    /// alone): session's `open_url` opens an address with one of these in it.
    #[serde(default)]
    pub schemes: Vec<String>,
    /// The Apps menu's submenu it's listed in, such as `Games`; at the top level
    /// without one.
    #[serde(default)]
    pub category: Option<String>,
    /// The keys its actions have to begin with (its package's `keymap.json`).
    /// The compositor reads them; the app never sees a key.
    #[serde(default)]
    pub keymap: Option<Bindings>,
    /// The desktop widgets it offers, listed in the Apps menu's Widgets submenu.
    #[serde(default)]
    pub widgets: Vec<WidgetKind>,
}

/// A desktop widget an app offers (`widgets` in its manifest): `id` is the
/// `kind` of the `Widget` documents placed, `name` what the menu calls it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WidgetKind {
    pub id: String,
    pub name: String,
}

/// Settings: the one app that may show `settings:` addresses.
const SETTINGS_ID: &str = "org.moxon-os.settings";

impl Manifest {
    /// Read `manifest.json`, or the `moxon` section of a `package.json`.
    pub fn read(path: &Path) -> Result<Manifest, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let json: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        // Named `idealos` until SDK 0.2.
        let section = json.get("moxon").or_else(|| json.get("idealos")).unwrap_or(&json).clone();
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
        // `settings:` (help pages' links to Settings sections) is Settings'
        // alone, as tools/build-app.ts says too.
        let allowed =
            |s: &str| matches!(s, "https" | "http" | "mailto") || (s == "settings" && m.id == SETTINGS_ID);
        if let Some(bad) = m.schemes.iter().find(|s| !allowed(s)) {
            return Err(format!(
                "{}: schemes {bad:?}: only \"https\", \"http\" and \"mailto\" can be opened (\"settings\" by Settings)",
                path.display()
            ));
        }
        if let Some(keys) = &m.keymap {
            keys.check_app(&m.id).map_err(|e| format!("{}: keymap: {e}", path.display()))?;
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

/// The packed sources an app's built folder holds.
pub const SOURCES_FILE: &str = "sources.json";
/// The bundle an app's built folder may hold instead (an app bundled with
/// esbuild, as every app was before they ran from their sources).
pub const BUNDLE_FILE: &str = "app.js";
/// The WebAssembly component a compiled app's built folder holds.
pub const WASM_FILE: &str = "app.wasm";

/// The app's code in built folder `dir`: its `sources.json`, or else its
/// `app.wasm`, or else its `app.js`.
pub fn code_file(dir: &Path) -> Option<PathBuf> {
    [SOURCES_FILE, WASM_FILE, BUNDLE_FILE].iter().map(|f| dir.join(f)).find(|p| p.is_file())
}

/// Find the apps under `dir`: each folder with a `manifest.json` and its code
/// (see [`code_file`]). Folders whose names aren't plain (see [`plain_folder_name`]) and
/// unreadable manifests are skipped. When two folders give the same app id,
/// the first by name wins and the other is skipped, since installing both
/// would leave whichever came last in the database.
pub fn scan(dir: &Path) -> Result<Scan, String> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join("manifest.json").is_file() && code_file(p).is_some())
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

/// Install the code at `bundle` (see [`code_file`]) as the app `manifest` describes.
pub async fn install(bus: &Client, manifest: &Manifest, bundle: &Path) -> Result<Installed, CallError> {
    install_as(bus, manifest, bundle, false).await
}

/// [`install`], for an app that comes with the system (`app-host --install` at
/// every start): its document says so (`system`), and it can't be uninstalled,
/// since the next start would install it again.
pub async fn install_from_system(
    bus: &Client,
    manifest: &Manifest,
    bundle: &Path,
) -> Result<Installed, CallError> {
    install_as(bus, manifest, bundle, true).await
}

async fn install_as(
    bus: &Client,
    manifest: &Manifest,
    bundle: &Path,
    system: bool,
) -> Result<Installed, CallError> {
    // The permissions the system's apps had under their old ids are still there, for
    // the system before this one: no app may come and take them.
    if let Some(new) = renamed::app(&manifest.id) {
        return Err(local(format!("{} is what {new} was called before: no app may use it", manifest.id)));
    }
    let mut style = None;
    let entry = match bundle.file_name().and_then(|n| n.to_str()) {
        Some(SOURCES_FILE) => {
            // Refused here, not when the app starts.
            let text =
                std::fs::read_to_string(bundle).map_err(|e| local(format!("{}: {e}", bundle.display())))?;
            let sources = crate::modules::Sources::parse(&text)
                .map_err(|e| local(format!("{}: {e}", bundle.display())))?;
            style = sources.style().map(str::to_owned);
            SOURCES_FILE
        }
        Some(WASM_FILE) => {
            check_wasm(bundle).map_err(|e| local(format!("{}: {e}", bundle.display())))?;
            WASM_FILE
        }
        _ => BUNDLE_FILE,
    };
    let hash = put_blob(bus, bundle).await?;
    let mut assets = serde_json::Map::new();
    if let Some(dir) = bundle.parent() {
        for (name, path) in asset_files(&dir.join("assets")).map_err(local)? {
            assets.insert(name, json!({"$blob": put_blob(bus, &path).await?}));
        }
    }
    let mut data = json!({
        "id": manifest.id,
        "name": manifest.name,
        "version": manifest.version,
        "entry": entry,
        "bundle": {"$blob": hash},
        "autostart": manifest.autostart,
        "permissions": manifest.permissions,
        "opens": manifest.opens,
    });
    // Only apps that open addresses have the field, so others' documents don't change.
    if !manifest.schemes.is_empty() {
        data["schemes"] = json!(manifest.schemes);
    }
    // Only apps with a category have the field, so others' documents don't change.
    if let Some(c) = &manifest.category {
        data["category"] = json!(c);
    }
    // Likewise the widgets of apps that offer some.
    if !manifest.widgets.is_empty() {
        data["widgets"] = json!(manifest.widgets);
    }
    // Likewise the keys of apps that have some.
    if let Some(keys) = &manifest.keymap {
        data["keymap"] = json!(keys);
    }
    // Likewise the sheet of apps that came with one, for the Style Editor.
    if let Some(css) = style {
        data["style"] = json!(css);
    }
    // Only the system's own apps have the field.
    if system {
        data["system"] = json!(true);
    }
    // Only apps with assets have the field, so others' documents don't change.
    if !assets.is_empty() {
        data["assets"] = Value::Object(assets);
    }
    match find(bus, &manifest.id).await? {
        Some(doc) => {
            // Installed by hand, the system's own app is still the system's own.
            if let Some(system) = doc.data.get("system").filter(|_| !system) {
                data["system"] = system.clone();
            }
            let changed = doc.data.iter().any(|(k, v)| data.get(k) != Some(v))
                || data.as_object().is_some_and(|d| d.keys().any(|k| !doc.data.contains_key(k)));
            if changed {
                drop_old_keys(&mut data, doc.data.get("keymap"));
                // A sheet it no longer comes with goes too.
                if data.get("style").is_none() && doc.data.contains_key("style") {
                    data["style"] = Value::Null;
                }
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

/// Have the patch `data` take out the keys in `old` that it no longer has: an
/// object in a patch merges into the one there.
fn drop_old_keys(data: &mut Value, old: Option<&Value>) {
    let Some(old) = old.and_then(Value::as_object) else { return };
    match data.get_mut("keymap").and_then(Value::as_object_mut) {
        Some(new) => old.keys().for_each(|k| {
            new.entry(k).or_insert(Value::Null);
        }),
        None => data["keymap"] = Value::Null,
    }
}

/// Refuse an `app.wasm` that isn't WebAssembly. A compiled one most of all: it would
/// be machine code from who knows where.
fn check_wasm(path: &Path) -> std::io::Result<()> {
    let mut magic = [0; crate::wasm::MAGIC.len()];
    std::io::Read::read_exact(&mut std::fs::File::open(path)?, &mut magic)?;
    if magic != crate::wasm::MAGIC {
        return Err(std::io::Error::other("not a WebAssembly file"));
    }
    Ok(())
}

/// Store the file at `path` as a blob, giving its hash.
async fn put_blob(bus: &Client, path: &Path) -> Result<String, CallError> {
    let file = std::fs::File::open(path).map_err(|e| local(format!("{}: {e}", path.display())))?;
    let reply = bus
        .request_with(db::SERVICE, db::method::PUT_BLOB, Value::Null, vec![OwnedFd::from(file)], None)
        .await?;
    reply.result["hash"].as_str().map(str::to_owned).ok_or_else(|| local("put_blob gave no hash".into()))
}

/// The files in an app's assets folder `dir`, by name, in name order: none if
/// there's no such folder. Only plain files with plain names count (letters,
/// digits, `.`, `-` and `_`, not starting with `.`), so hidden files and folders
/// are left out; there are at most [`MAX_ASSETS`].
pub fn asset_files(dir: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    let mut files: Vec<(String, PathBuf)> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path())))
        .filter(|(name, _)| plain_asset_name(name))
        .collect();
    files.sort();
    if files.len() > MAX_ASSETS {
        return Err(format!(
            "{}: {} files, more than the {MAX_ASSETS} an app may ship",
            dir.display(),
            files.len()
        ));
    }
    Ok(files)
}

/// Most asset files an app installs.
pub const MAX_ASSETS: usize = 1000;

fn plain_asset_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name.len() <= 128
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// Grant app `manifest` the permissions it lists, through permd, returning what
/// was newly granted. They replace those an earlier version was installed with:
/// kept, each version's rules would add to the filter every write is checked
/// against, until the database refuses it as too long. Installing from the system image or with `osctl` (both
/// trusted) grants them without a prompt.
pub async fn grant(bus: &Client, manifest: &Manifest) -> Result<Vec<Grant>, CallError> {
    let params = json!({"app": manifest.id, "rules": manifest.permissions, "replace": true});
    let made = bus.request(perm::SERVICE, perm::method::GRANT, params).await?;
    let made: GrantsResult = serde_json::from_value(made).map_err(|e| local(e.to_string()))?;
    Ok(made.grants)
}

/// The error code of [`uninstall`] for an app that came with the system.
pub const SYSTEM_APP: &str = "system_app";

/// What uninstalling an app takes away, or would.
#[derive(Debug, Clone, PartialEq)]
pub struct Uninstalled {
    /// The app's name, as its document had it.
    pub name: String,
    /// Its permission grants: how many there were (before), or were removed.
    pub grants: u64,
    /// Whether it had edits to its style sheet (the Style Editor's), which go too.
    pub style_edits: bool,
    /// Its documents (its `App` document and those edits) and the blobs only they
    /// used: its code and the files it shipped with.
    pub erased: db::EraseResult,
}

/// Take installed app `id` off the system for good: its `App` document, with its
/// code and the assets it shipped with, its permission grants, and the edits made
/// to its style sheet. With `dry_run` nothing changes, and the answer is what
/// would go.
///
/// An app that came with the system is refused ([`SYSTEM_APP`]). The documents
/// the app worked on stay: a `Note` belongs to the person, not to
/// the app that shows it, and another app may open it. The app must be stopped
/// first ([`stop`]); one still running keeps running, with nothing it may do.
///
/// The grants go first. If something then fails, what's left is an app that is
/// installed and may do nothing, which uninstalling again finishes.
pub async fn uninstall(bus: &Client, id: &str, dry_run: bool) -> Result<Uninstalled, CallError> {
    let app = find(bus, id).await?.ok_or_else(|| local(format!("no app {id} is installed")))?;
    let name = app.data.get("name").and_then(Value::as_str).unwrap_or(id).to_owned();
    if app.data.get("system").and_then(Value::as_bool) == Some(true) {
        let why =
            format!("{name} came with the system, which would install it again the next time it starts");
        return Err(CallError::Bus(protocol::BusError { code: SYSTEM_APP.into(), message: why }));
    }
    let sheets = bus
        .request(
            db::SERVICE,
            db::method::QUERY,
            json!({"type": "StyleSheet", "where": {"target": format!("app:{id}")}, "limit": 100}),
        )
        .await?;
    let sheets: DocsResult = serde_json::from_value(sheets).map_err(|e| local(e.to_string()))?;
    let style_edits = !sheets.docs.is_empty();
    let mut ids = vec![app.id];
    ids.extend(sheets.docs.into_iter().map(|d| d.id));
    let grants = if dry_run {
        let held = bus.request(perm::SERVICE, perm::method::GRANTS, json!({"app": id})).await?;
        let held: GrantsResult = serde_json::from_value(held).map_err(|e| local(e.to_string()))?;
        held.grants.len() as u64
    } else {
        let revoked = bus.request(perm::SERVICE, perm::method::REVOKE, json!({"app": id})).await?;
        revoked["revoked"].as_u64().unwrap_or(0)
    };
    let erased = bus.request(db::SERVICE, db::method::ERASE, json!({"ids": ids, "dry_run": dry_run})).await?;
    let erased = serde_json::from_value(erased).map_err(|e| local(e.to_string()))?;
    Ok(Uninstalled { name, grants, style_edits, erased })
}

/// Ask session to stop app `id`. An app that isn't running, or a system with no
/// session (a test's), is as stopped as it needs to be.
pub async fn stop(bus: &Client, id: &str) -> Result<(), CallError> {
    match bus.request(session::SERVICE, session::method::STOP, json!({"app": id})).await {
        Ok(_) => Ok(()),
        Err(CallError::Bus(e)) if e.code == protocol::bus::code::NO_SUCH_SERVICE || e.code == "not_found" => {
            Ok(())
        }
        Err(e) => Err(e),
    }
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

/// Take away the system's own apps under the ids they had before they were renamed
/// (#1596), each once it's installed under its new one, or the Apps menu would have it
/// twice. Only the `App` documents go, with the code only they used: the grants and
/// style edits stay for the system before this one, which installs its own apps again.
/// Returns the ids that went.
///
/// An app the system didn't come with stays, whatever it calls itself.
pub async fn remove_renamed(bus: &Client) -> Result<Vec<String>, CallError> {
    let all = installed(bus).await?;
    let id = |d: &Doc| d.data.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
    let system = |d: &&Doc| d.data.get("system").and_then(Value::as_bool) == Some(true);
    let ours: Vec<String> = all.iter().filter(system).map(id).collect();
    let old =
        all.iter().filter(system).filter(|d| renamed::app(&id(d)).is_some_and(|new| ours.contains(&new)));
    let (docs, ids): (Vec<String>, Vec<String>) = old.map(|d| (d.id.clone(), id(d))).unzip();
    if !docs.is_empty() {
        bus.request(db::SERVICE, db::method::ERASE, json!({"ids": docs})).await?;
    }
    Ok(ids)
}

/// Installed app `id`'s code, to run.
pub async fn fetch_program(bus: &Client, id: &str) -> Result<crate::runtime::Program, CallError> {
    let doc = find(bus, id).await?.ok_or_else(|| local(format!("no app {id} is installed")))?;
    let sources = doc.data.get("entry").and_then(Value::as_str) == Some(SOURCES_FILE);
    let code = fetch_code(bus, id, &doc).await?;
    let name = if sources { format!("app {id}") } else { format!("{id}/app.js") };
    crate::runtime::Program::of(name, code, sources).map_err(local)
}

/// The code blob of installed app `id`, whose document is `doc`.
async fn fetch_code(bus: &Client, id: &str, doc: &Doc) -> Result<Vec<u8>, CallError> {
    let hash = doc.data.get("bundle").and_then(|b| b.get("$blob")).and_then(Value::as_str);
    let hash = hash.ok_or_else(|| local(format!("app {id} has no bundle")))?;
    let reply =
        bus.request_with(db::SERVICE, db::method::GET_BLOB, json!({"hash": hash}), Vec::new(), None).await?;
    let fd = reply.fds.into_iter().next().ok_or_else(|| local("get_blob sent no descriptor".into()))?;
    let mut code = Vec::new();
    std::io::Read::read_to_end(&mut std::fs::File::from(fd), &mut code)
        .map_err(|e| local(format!("reading app {id}'s code: {e}")))?;
    Ok(code)
}

/// Ask session to start app `id` (or restart it).
pub async fn launch(bus: &Client, id: &str) -> Result<(), CallError> {
    bus.request(session::SERVICE, session::method::LAUNCH, json!({"app": id})).await.map(drop)
}

fn local(message: String) -> CallError {
    CallError::Bus(protocol::BusError { code: "app_host".into(), message })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Settings' own manifest lists `settings`, for help pages' links to its
    /// sections; any other app's that does is refused, like any other scheme.
    #[test]
    fn only_settings_may_show_settings_addresses() {
        let dir = std::env::temp_dir().join(format!("app-host-schemes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let read = |id: &str, schemes: &str| {
            let path = dir.join("manifest.json");
            std::fs::write(&path, format!(r#"{{"id": "{id}", "name": "X", "schemes": {schemes}}}"#)).unwrap();
            Manifest::read(&path)
        };
        assert_eq!(read("org.moxon-os.settings", r#"["settings"]"#).unwrap().schemes, ["settings"]);
        assert_eq!(read("org.moxon-os.mail", r#"["mailto"]"#).unwrap().schemes, ["mailto"]);
        assert_eq!(read("org.moxon-os.web", r#"["https", "http"]"#).unwrap().schemes, ["https", "http"]);
        for (id, schemes) in [
            ("org.moxon-os.web", r#"["settings"]"#),
            ("org.example.settings", r#"["settings"]"#),
            ("org.moxon-os.settings", r#"["file"]"#),
        ] {
            assert!(read(id, schemes).is_err(), "{id} {schemes}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_package_json_has_its_manifest_in_a_section() {
        let path = std::env::temp_dir().join(format!("app-host-section-{}.json", std::process::id()));
        // The second is its name before SDK 0.2.
        for section in ["moxon", "idealos"] {
            let text = format!(r#"{{"version": "1.2.0", "{section}": {{"id": "a.b", "name": "X"}}}}"#);
            std::fs::write(&path, text).unwrap();
            let m = Manifest::read(&path).unwrap();
            assert_eq!((m.id.as_str(), m.version.as_deref()), ("a.b", Some("1.2.0")), "{section}");
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn an_apps_keymap_is_checked() {
        let dir = std::env::temp_dir().join(format!("app-host-keymap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("manifest.json");
        let read = |keymap: &str| {
            std::fs::write(&path, format!(r#"{{"id": "a.b", "name": "X", "keymap": {keymap}}}"#)).unwrap();
            Manifest::read(&path)
        };
        let keys = read(r#"{"mod+shift+a": "x.archive"}"#).unwrap().keymap.unwrap();
        assert_eq!(json!(keys), json!({"Mod+Shift+A": "x.archive"}), "as chords are written");
        // An update takes out the ones it had before, and all of them once it has none.
        let old = json!({"Mod+J": "x.jump", "Mod+Shift+A": "x.archive"});
        let mut data = json!({"keymap": keys});
        drop_old_keys(&mut data, Some(&old));
        assert_eq!(data, json!({"keymap": {"Mod+J": null, "Mod+Shift+A": "x.archive"}}));
        let mut data = json!({"id": "a.b"});
        drop_old_keys(&mut data, Some(&old));
        assert_eq!(data, json!({"id": "a.b", "keymap": null}));
        for bad in [r#"{"Mod+Q": "x.archive"}"#, r#"{"A": "x.archive"}"#, r#"{"Mod+J": "jump"}"#] {
            assert!(read(bad).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn assets_are_the_plain_files_in_the_folder_in_name_order() {
        let dir = std::env::temp_dir().join(format!("app-host-assets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(asset_files(&dir), Ok(Vec::new()), "no folder, no assets");
        std::fs::create_dir_all(dir.join("nested")).unwrap();
        for name in ["back.png", "AS.png", ".DS_Store", "with space.png", "10H.png"] {
            std::fs::write(dir.join(name), name).unwrap();
        }
        let names: Vec<String> = asset_files(&dir).unwrap().into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["10H.png", "AS.png", "back.png"], "no hidden files, odd names or folders");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
