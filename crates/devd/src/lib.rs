//! The `dev` service ([`protocol::dev`]): what the Inspector needs from the
//! computer it's developed on, which an app can't do itself. Today that's
//! `ui_save`, writing the inspector's edits into an app's source by running
//! `tools/ui-save.ts` from the repository devd was given.
//!
//! devd takes nothing from the requester but a window id. The app's folder comes
//! from the window's owner, matched against each `apps/*/package.json`'s
//! `idealos.id`, so a request can't point ui-save at any other folder.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use bus_client::{CallError, Client, Incoming};
use protocol::BusError;
use protocol::bus::code as bus_code;
use protocol::dev::{UiSaveItem, UiSaveParams, UiSaveResult, code, method};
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
                    other => Err(error(bus_code::BAD_REQUEST, format!("dev has no method {other}"))),
                };
                let _ = bus.respond(id, answer).await;
            });
        }
    }
    Ok(())
}

/// Saves the inspector's edits in the window `params` names.
async fn ui_save(bus: &Client, dev: &Dev, params: Value) -> Result<UiSaveResult, BusError> {
    let p: UiSaveParams = serde_json::from_value(params)
        .map_err(|e| error(bus_code::BAD_REQUEST, format!("bad ui_save params: {e}")))?;
    let windows: InspectWindowsResult = serde_json::from_value(
        bus.request(scene::SERVICE, scene::method::INSPECT_WINDOWS, json!({})).await.map_err(compositor)?,
    )
    .map_err(|e| error(code::FAILED, format!("the compositor's window list made no sense: {e}")))?;
    let window = windows
        .windows
        .iter()
        .find(|w| w.window == p.window)
        .ok_or_else(|| error(code::NOT_FOUND, format!("no window {}", p.window)))?;
    let owner = window
        .owner
        .as_deref()
        .ok_or_else(|| error(code::NOT_FOUND, format!("window {} is a service's, not an app's", p.window)))?;
    let app = app_dir(&dev.repo, owner).ok_or_else(|| {
        error(code::NOT_FOUND, format!("no app in {}/apps has the id {owner}", dev.repo.display()))
    })?;
    let tree = bus
        .request(scene::SERVICE, scene::method::INSPECT_TREE, json!({"window": p.window}))
        .await
        .map_err(compositor)?;
    let (dev, folder) = (dev.clone(), app.clone());
    let out = tokio::task::spawn_blocking(move || run_ui_save(&dev, &folder, &tree, p.dry_run))
        .await
        .map_err(|e| error(code::FAILED, format!("ui-save didn't finish: {e}")))??;
    let report = parse_report(&out)?;
    Ok(UiSaveResult { app, dry_run: report.dry_run, items: report.items })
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

fn error(code: &str, message: String) -> BusError {
    BusError { code: code.into(), message }
}

/// An error from asking the compositor, passed on.
fn compositor(e: CallError) -> BusError {
    match e {
        CallError::Bus(e) => {
            BusError { code: e.code, message: format!("the compositor said: {}", e.message) }
        }
        CallError::Disconnected => error(code::FAILED, "the bus closed the connection".into()),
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
