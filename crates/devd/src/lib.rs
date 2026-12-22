//! The `dev` service ([`protocol::dev`]): what the Inspector needs from the
//! computer it's developed on, which an app can't do itself. Today that's
//! `ui_save`, writing the inspector's edits into an app's source by running
//! `tools/ui-save.ts` from the repository devd was given, and `source_read`,
//! showing where a node was made by running `tools/ui-source.ts`, and
//! `source_files`, listing and reading the files in the app's `src`.
//!
//! devd takes nothing from the requester but a window id (and a node id, or the
//! name of a file it listed itself). The app's folder comes
//! from the window's owner, matched against each `apps/*/package.json`'s
//! `idealos.id`, so a request can't point ui-save at any other folder.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use bus_client::service::error;
use bus_client::{CallError, Client, Incoming};
use protocol::BusError;
use protocol::bus::code as bus_code;
use protocol::dev::{
    SourceFilesParams, SourceFilesResult, SourceReadParams, SourceReadResult, UiSaveItem, UiSaveParams,
    UiSaveResult, code, method,
};
use protocol::scene::{self, InspectWindowsResult};
use serde::Deserialize;
use serde_json::{Value, json};

/// Where devd finds the repository and how it runs the tools in it.
#[derive(Debug, Clone)]
pub struct Dev {
    /// The repository: `apps/` and `tools/ui-save.ts` are in it.
    pub repo: PathBuf,
    /// The Node to run `tools/ui-save.ts` with.
    pub node: PathBuf,
}

/// Answers requests until the bus closes the connection.
pub async fn serve(bus: Client, dev: Dev) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    let dev = Arc::new(dev);
    while let Some(incoming) = requests.next().await {
        if let Incoming::Request { id, method, params, .. } = incoming {
            let (bus, dev) = (bus.clone(), dev.clone());
            tokio::spawn(async move {
                let answer = match method.as_str() {
                    method::UI_SAVE => ui_save(&bus, &dev, params).await.map(|r| json!(r)),
                    method::SOURCE_READ => source_read(&bus, &dev, params).await.map(|r| json!(r)),
                    method::SOURCE_FILES => source_files(&bus, &dev, params).await.map(|r| json!(r)),
                    other => Err(error(bus_code::BAD_REQUEST, format!("dev has no method {other}"))),
                };
                let _ = bus.respond(id, answer).await;
            });
        }
    }
    Ok(())
}

/// The folder of the app that owns window `window`, from the repository, and
/// the window's tree, as the compositor gives it.
async fn window_app(bus: &Client, dev: &Dev, window_id: u64) -> Result<(String, Value), BusError> {
    let app = window_folder(bus, dev, window_id).await?;
    let tree = bus
        .request(scene::SERVICE, scene::method::INSPECT_TREE, json!({"window": window_id}))
        .await
        .map_err(compositor)?;
    Ok((app, tree))
}

/// The folder of the app that owns window `window`, from the repository.
async fn window_folder(bus: &Client, dev: &Dev, window_id: u64) -> Result<String, BusError> {
    let windows: InspectWindowsResult = serde_json::from_value(
        bus.request(scene::SERVICE, scene::method::INSPECT_WINDOWS, json!({})).await.map_err(compositor)?,
    )
    .map_err(|e| error(code::FAILED, format!("the compositor's window list made no sense: {e}")))?;
    let window = windows
        .windows
        .iter()
        .find(|w| w.window == window_id)
        .ok_or_else(|| error(code::NOT_FOUND, format!("no window {window_id}")))?;
    let owner = window
        .owner
        .as_deref()
        .ok_or_else(|| error(code::NOT_FOUND, format!("window {window_id} is a service's, not an app's")))?;
    app_dir(&dev.repo, owner).ok_or_else(|| {
        error(code::NOT_FOUND, format!("no app in {}/apps has the id {owner}", dev.repo.display()))
    })
}

/// Saves the inspector's edits in the window `params` names.
async fn ui_save(bus: &Client, dev: &Dev, params: Value) -> Result<UiSaveResult, BusError> {
    let p: UiSaveParams = serde_json::from_value(params)
        .map_err(|e| error(bus_code::BAD_REQUEST, format!("bad ui_save params: {e}")))?;
    let (app, tree) = window_app(bus, dev, p.window).await?;
    let (dev, folder) = (dev.clone(), app.clone());
    let out = tokio::task::spawn_blocking(move || run_ui_save(&dev, &folder, &tree, p.dry_run))
        .await
        .map_err(|e| error(code::FAILED, format!("ui-save didn't finish: {e}")))??;
    let report = parse_report(&out)?;
    Ok(UiSaveResult { app, dry_run: report.dry_run, items: report.items })
}

/// Where the node `params` names was made, and its file's text.
async fn source_read(bus: &Client, dev: &Dev, params: Value) -> Result<SourceReadResult, BusError> {
    let p: SourceReadParams = serde_json::from_value(params)
        .map_err(|e| error(bus_code::BAD_REQUEST, format!("bad source_read params: {e}")))?;
    let (app, tree) = window_app(bus, dev, p.window).await?;
    let node = find_node(tree.get("root").unwrap_or(&tree), p.node)
        .ok_or_else(|| error(code::NOT_FOUND, format!("window {} has no node {}", p.window, p.node)))?;
    let src = debug_src(node).ok_or_else(|| {
        error(
            code::NOT_FOUND,
            if node.get("system").and_then(Value::as_bool) == Some(true) {
                "the compositor drew this node itself; it has no source".to_string()
            } else {
                "the app wasn't built with an SDK that says where nodes are made".to_string()
            },
        )
    })?;
    let chain = chain_of(node).join(",");
    let (dev, folder) = (dev.clone(), app.clone());
    let out = tokio::task::spawn_blocking(move || run_ui_source(&dev, &folder, &src, &chain))
        .await
        .map_err(|e| error(code::FAILED, format!("ui-source didn't finish: {e}")))??;
    parse_source(&app, &out)
}

/// The source files of the app that owns the window `params` names, and the text
/// of the one it asks for.
async fn source_files(bus: &Client, dev: &Dev, params: Value) -> Result<SourceFilesResult, BusError> {
    let p: SourceFilesParams = serde_json::from_value(params)
        .map_err(|e| error(bus_code::BAD_REQUEST, format!("bad source_files params: {e}")))?;
    let app = window_folder(bus, dev, p.window).await?;
    let dir = dev.repo.join(&app);
    tokio::task::spawn_blocking(move || {
        let files = list_sources(&dir);
        let text = match p.file {
            None => None,
            // Only one of those listed, so a name can't lead anywhere else.
            Some(file) if files.contains(&file) => Some(
                std::fs::read_to_string(dir.join(&file))
                    .map_err(|e| error(code::FAILED, format!("{app}/{file}: {e}")))?,
            ),
            Some(file) => return Err(error(code::NOT_FOUND, format!("{app} has no source file {file}"))),
        };
        Ok(SourceFilesResult { app, files, text })
    })
    .await
    .map_err(|e| error(code::FAILED, format!("reading the source didn't finish: {e}")))?
}

/// The files an app is written in, by extension: those it can import.
const SOURCES: [&str; 7] = ["ts", "mts", "js", "mjs", "css", "wgsl", "json"];

/// The source files in app folder `dir`'s `src`, from `dir` (`src/main.ts`), in
/// order. Hidden files and links are left out.
pub fn list_sources(dir: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let mut folders = vec!["src".to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(dir.join(&folder)).into_iter().flatten().flatten() {
            let (Ok(name), Ok(kind)) = (entry.file_name().into_string(), entry.file_type()) else { continue };
            if name.starts_with('.') {
                continue;
            }
            let path = format!("{folder}/{name}");
            if kind.is_dir() {
                folders.push(path);
            } else if kind.is_file() && name.rsplit_once('.').is_some_and(|(_, ext)| SOURCES.contains(&ext)) {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

/// The node with id `id` in the tree under `n`.
pub fn find_node(n: &Value, id: u64) -> Option<&Value> {
    if n.get("id").and_then(Value::as_u64) == Some(id) {
        return Some(n);
    }
    n.get("children")?.as_array()?.iter().find_map(|c| find_node(c, id))
}

/// The kinds of the nodes made at `node`'s `debug_src`, innermost first, ending
/// with its own: QuickJS gives a stack the place of the last call in its
/// arguments, so a child made there shares it. ui-source picks the node's call by
/// them (findCall in tools/source-calls.ts). Only plain kinds (`text_field`) are kept.
pub fn chain_of(node: &Value) -> Vec<String> {
    let mut chain = Vec::new();
    let src = debug_src(node);
    let mut n = node;
    while let Some(inner) = src
        .as_ref()
        .and_then(|src| n.get("children")?.as_array()?.iter().find(|c| debug_src(c).as_ref() == Some(src)))
    {
        chain.push(inner);
        n = inner;
    }
    chain.reverse();
    chain.push(node);
    chain
        .iter()
        .filter_map(|n| n.get("type")?.as_str())
        .filter(|k| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .map(str::to_string)
        .collect()
}

/// Where the call that made `node` is, as the SDK sends it: `FILE:LINE:COL`, FILE
/// the source file from the repository, or `LINE:COL` for an app run from a
/// bundle. Only a place of that shape is passed to ui-source, which looks for
/// FILE in the repository alone.
pub fn debug_src(node: &Value) -> Option<String> {
    let src = node.get("props")?.get("debug_src")?.as_str()?;
    let place = match src.split_once(".ts:") {
        Some((file, place)) if is_plain_path(file) => place,
        Some(_) => return None,
        None => src,
    };
    let ok = place.split(':').count() <= 2 && place.split(':').all(|p| p.parse::<u32>().is_ok());
    ok.then(|| src.to_string())
}

/// A relative path of plain names: `apps/notes/src/main`.
fn is_plain_path(path: &str) -> bool {
    path.split('/').all(|name| {
        !name.is_empty()
            && !name.starts_with(['.', '-'])
            && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    })
}

/// Reads ui-source's `--json` output, for the app in `app`.
pub fn parse_source(app: &str, out: &str) -> Result<SourceReadResult, BusError> {
    #[derive(Deserialize)]
    struct Source {
        file: String,
        line: u64,
        col: u64,
        text: String,
        #[serde(default)]
        stale: bool,
    }
    let s: Source = serde_json::from_str(out.trim())
        .map_err(|e| error(code::FAILED, format!("ui-source's answer made no sense: {e}")))?;
    Ok(SourceReadResult {
        app: app.to_string(),
        file: s.file,
        line: s.line,
        col: s.col,
        text: s.text,
        stale: s.stale,
    })
}

/// The folder, from the repository (`apps/notes`), of the app whose
/// `package.json` gives `idealos.id` = `id`.
pub fn app_dir(repo: &Path, id: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Package {
        idealos: Option<Idealos>,
    }
    #[derive(Deserialize)]
    struct Idealos {
        id: Option<String>,
    }
    let mut names: Vec<String> = std::fs::read_dir(repo.join("apps"))
        .ok()?
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect();
    names.sort();
    names.into_iter().find_map(|name| {
        let text = std::fs::read_to_string(repo.join("apps").join(&name).join("package.json")).ok()?;
        let package: Package = serde_json::from_str(&text).ok()?;
        (package.idealos?.id.as_deref() == Some(id)).then(|| format!("apps/{name}"))
    })
}

/// What `ui-save.ts --json` prints.
#[derive(Debug, Deserialize)]
pub struct Report {
    pub dry_run: bool,
    pub items: Vec<UiSaveItem>,
}

/// Reads ui-save's `--json` output.
pub fn parse_report(out: &str) -> Result<Report, BusError> {
    serde_json::from_str(out.trim())
        .map_err(|e| error(code::FAILED, format!("ui-save's answer made no sense ({e}): {}", out.trim())))
}

/// Runs `node tools/ui-save.ts APP --tree - --json` in the repository with the
/// window's tree on its standard input; its standard output if it worked.
fn run_ui_save(dev: &Dev, app: &str, tree: &Value, dry_run: bool) -> Result<String, BusError> {
    let mut cmd = Command::new(&dev.node);
    cmd.current_dir(&dev.repo).arg("tools/ui-save.ts").args([app, "--tree", "-", "--json"]);
    if dry_run {
        cmd.arg("--dry-run");
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| error(code::FAILED, format!("can't run {}: {e}", dev.node.display())))?;
    // ui-save reads all of its input before writing anything, so this can't block
    // on a full output pipe.
    let input = json!({"root": tree.get("root").unwrap_or(tree)}).to_string();
    child
        .stdin
        .take()
        .expect("piped")
        .write_all(input.as_bytes())
        .map_err(|e| error(code::FAILED, format!("can't give ui-save the tree: {e}")))?;
    let out = child.wait_with_output().map_err(|e| error(code::FAILED, format!("ui-save: {e}")))?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let said = said.strip_prefix("ui-save: ").unwrap_or(&said).to_string();
        return Err(error(
            code::FAILED,
            if said.is_empty() { format!("ui-save failed ({})", out.status) } else { said },
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Runs `node tools/ui-source.ts APP LINE:COL --json` in the repository; its
/// standard output if it worked.
fn run_ui_source(dev: &Dev, app: &str, src: &str, chain: &str) -> Result<String, BusError> {
    let mut args = vec![app, src, "--json"];
    if !chain.is_empty() {
        args.extend(["--chain", chain]);
    }
    let out = Command::new(&dev.node)
        .current_dir(&dev.repo)
        .arg("tools/ui-source.ts")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| error(code::FAILED, format!("can't run {}: {e}", dev.node.display())))?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let said = said.strip_prefix("ui-source: ").unwrap_or(&said).to_string();
        return Err(error(
            code::FAILED,
            if said.is_empty() { format!("ui-source failed ({})", out.status) } else { said },
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// An error from asking the compositor, passed on.
fn compositor(e: CallError) -> BusError {
    match e {
        CallError::Bus(e) => {
            BusError { code: e.code, message: format!("the compositor said: {}", e.message) }
        }
        CallError::Disconnected => error(code::FAILED, "the bus closed the connection"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("devd-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (folder, package) in [
            ("notes", r#"{"idealos": {"id": "org.idealos.notes"}}"#),
            ("broken", "not json"),
            ("plain", r#"{"name": "no idealos here"}"#),
        ] {
            std::fs::create_dir_all(dir.join("apps").join(folder)).unwrap();
            std::fs::write(dir.join("apps").join(folder).join("package.json"), package).unwrap();
        }
        std::fs::create_dir_all(dir.join("apps").join("empty")).unwrap();
        dir
    }

    #[test]
    fn an_app_is_found_by_its_id_and_nothing_else() {
        let dir = repo("find");
        assert_eq!(app_dir(&dir, "org.idealos.notes").as_deref(), Some("apps/notes"));
        assert_eq!(app_dir(&dir, "org.idealos.music"), None);
        assert_eq!(app_dir(&dir, "../notes"), None);
        assert_eq!(app_dir(&dir, "conn:4"), None, "an app run by hand has no folder");
        assert_eq!(app_dir(&dir.join("nowhere"), "org.idealos.notes"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_nodes_place_is_found_in_the_tree_and_checked() {
        let tree = json!({"id": 1, "type": "vstack", "props": {}, "children": [
            {"id": 2, "type": "label", "props": {"debug_src": "40:12"}},
            {"id": 3, "type": "label", "props": {"debug_src": "--evil"}},
            {"id": 4, "type": "label", "props": {"debug_src": "41"}},
            {"id": 5, "type": "label", "props": {"debug_src": "apps/type-lab/src/main.ts:12:5"}},
        ]});
        assert_eq!(find_node(&tree, 2).and_then(debug_src).as_deref(), Some("40:12"));
        assert_eq!(find_node(&tree, 4).and_then(debug_src).as_deref(), Some("41"));
        assert_eq!(find_node(&tree, 3).and_then(debug_src), None, "only a place goes to ui-source");
        assert_eq!(find_node(&tree, 1).and_then(debug_src), None);
        assert_eq!(
            find_node(&tree, 5).and_then(debug_src).as_deref(),
            Some("apps/type-lab/src/main.ts:12:5")
        );
        for bad in [
            "",
            "../x.ts:1:1",
            "/etc/x.ts:1:1",
            "--x.ts:1:1",
            "a b.ts:1:1",
            "a.ts:",
            "a.ts:1:1:1",
            "a.js:1:1",
        ] {
            assert_eq!(debug_src(&json!({"props": {"debug_src": bad}})), None, "{bad}");
        }
        assert!(find_node(&tree, 9).is_none());
    }

    #[test]
    fn a_stack_sharing_its_place_with_its_last_child_says_so() {
        // QuickJS gives `vstack({}, hstack({}, button(...)))` all three the button's place.
        let tree = json!({"id": 1, "type": "vstack", "props": {"debug_src": "9:5"}, "children": [
            {"id": 2, "type": "label", "props": {"debug_src": "8:5"}},
            {"id": 3, "type": "hstack", "props": {"debug_src": "9:5"}, "children": [
                {"id": 4, "type": "button", "props": {"debug_src": "9:5"}},
            ]},
        ]});
        assert_eq!(chain_of(find_node(&tree, 1).unwrap()), ["button", "hstack", "vstack"]);
        assert_eq!(chain_of(find_node(&tree, 3).unwrap()), ["button", "hstack"]);
        assert_eq!(chain_of(find_node(&tree, 2).unwrap()), ["label"]);
        assert_eq!(chain_of(&json!({"id": 5, "type": "--evil", "props": {}})), Vec::<String>::new());
    }

    #[test]
    fn a_source_is_read_or_refused() {
        let r = parse_source(
            "apps/notes",
            r#"{"file":"src/main.ts","line":7,"col":5,"text":"a\nb","stale":false}"#,
        )
        .unwrap();
        assert_eq!(
            (r.app.as_str(), r.file.as_str(), r.line, r.text.as_str()),
            ("apps/notes", "src/main.ts", 7, "a\nb")
        );
        assert_eq!(parse_source("apps/notes", "nope").unwrap_err().code, code::FAILED);
    }

    #[test]
    fn a_report_is_read_or_refused() {
        let r = parse_report(
            "{\"dry_run\":true,\"items\":[{\"saved\":true,\"what\":\"label #2 text = \\\"Hi\\\"\",\"where\":\"src/main.ts:7\"}]}\n",
        )
        .unwrap();
        assert!(r.dry_run);
        assert_eq!(r.items[0].place.as_deref(), Some("src/main.ts:7"));
        let e = parse_report("saved  src/main.ts:7").unwrap_err();
        assert_eq!(e.code, code::FAILED);
    }
}
