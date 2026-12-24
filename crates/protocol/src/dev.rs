//! Development on a computer: `devd` does for the Inspector what an app can't,
//! such as writing the inspector's edits into an app's TypeScript source.
//!
//! devd claims `dev`. It runs only in the desktop `tools/run-hosted` (`make mac`)
//! starts on a Mac, next to the repository it was given with `--repo`; it isn't
//! on the device, so there the Inspector's Save has nothing to reach and isn't
//! shown. Apps reach it with the `service:dev` grant (the Inspector has it).
//!
//! `ui_save` saves the edits `inspect_set` made in one window: devd asks the
//! compositor whose window it is and for its tree, finds that app's folder in
//! the repository by its id (never by a path it's sent), and runs
//! `tools/ui-save.ts` on it. What was saved and what wasn't, and why, comes back
//! line by line. The edits stay on screen: the running app is the old build until
//! it's built again.
//!
//! `source_read` shows where one node was made: devd finds the node's
//! `debug_src` (the call that made it, in the app's source) in the window's
//! tree, and `tools/ui-source.ts` reads that TypeScript file (for an app run
//! from a bundle, the one its source map leads to). Only files in the
//! repository are read.
//!
//! `source_files` lists the source files of a window's app, in its folder's
//! `src`, and reads one of them.
//!
//! Without devd (on the device) the Inspector shows the source an app was
//! installed with, from the compositor's `inspect_source`. devd reads the files
//! as they are now, edited since or not.

use serde::{Deserialize, Serialize};

/// The name devd claims.
pub const SERVICE: &str = "dev";

/// devd's methods.
///
/// | method    | params             | result |
/// |-----------|--------------------|--------|
/// | `ui_save` | [`UiSaveParams`]   | [`UiSaveResult`] |
/// | `source_read` | [`SourceReadParams`] | [`SourceReadResult`] |
/// | `source_files` | [`SourceFilesParams`] | [`SourceFilesResult`] |
pub mod method {
    pub const UI_SAVE: &str = "ui_save";
    pub const SOURCE_READ: &str = "source_read";
    pub const SOURCE_FILES: &str = "source_files";
}

/// Error codes of devd's methods, beside the bus's own.
pub mod code {
    /// No window has that id, no node in it has the id asked for, or no app in the repository has the window's
    /// owner's id (a service's window, an app run by hand, or one installed from
    /// elsewhere).
    pub const NOT_FOUND: &str = "not_found";
    /// `tools/ui-save.ts` couldn't run, or stopped short (an app built without a
    /// source map); the message says why.
    pub const FAILED: &str = "failed";
}

/// Params of `ui_save`: save the inspector's edits in window `window`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UiSaveParams {
    pub window: u64,
    /// Say what would be saved without changing any file.
    #[serde(default)]
    pub dry_run: bool,
}

/// Result of `ui_save`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UiSaveResult {
    /// The app's folder, from the repository: `apps/notes`.
    pub app: String,
    pub dry_run: bool,
    /// One for each changed prop, saved or not. None: nothing in the window was
    /// changed.
    pub items: Vec<UiSaveItem>,
}

/// What became of one changed prop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UiSaveItem {
    /// Written into the source (or, with `dry_run`, would be).
    pub saved: bool,
    /// The node, prop and value: `label #2 text = "Hi"`; just the node and prop
    /// if it never got as far as the source.
    pub what: String,
    /// Where in the source, from the app's folder: `src/main.ts:7`.
    #[serde(default, rename = "where", skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// Why it wasn't saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Params of `source_read`: where node `node` in window `window` was made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SourceReadParams {
    pub window: u64,
    pub node: u64,
}

/// Result of `source_read`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SourceReadResult {
    /// The app's folder, from the repository: `apps/notes`.
    pub app: String,
    /// The file the node was made in, from the app's folder: `src/main.ts`.
    pub file: String,
    /// The call that made it, 1-based.
    pub line: u64,
    pub col: u64,
    /// The whole file.
    pub text: String,
    /// The file changed since the app was built, so the line may have moved.
    #[serde(default)]
    pub stale: bool,
}

/// Params of `source_files`: the app that window `window` belongs to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SourceFilesParams {
    pub window: u64,
    /// The file whose text to send, one of [`SourceFilesResult::files`].
    /// Without it, only the names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

/// Result of `source_files`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SourceFilesResult {
    /// The app's folder, from the repository: `apps/notes`.
    pub app: String,
    /// Its source files, from the app's folder (`src/main.ts`), in order.
    pub files: Vec<String>,
    /// The text of the file asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_item_reads_what_ui_save_json_prints() {
        let item: UiSaveItem = serde_json::from_value(
            json!({"saved": false, "what": "label #3 text = \"Total\"", "where": "src/main.ts:8", "error": "computed"}),
        )
        .unwrap();
        assert_eq!(item.place.as_deref(), Some("src/main.ts:8"));
        let bare: UiSaveItem =
            serde_json::from_value(json!({"saved": true, "what": "label #2 text"})).unwrap();
        assert_eq!(serde_json::to_value(&bare).unwrap(), json!({"saved": true, "what": "label #2 text"}));
    }

    #[test]
    fn dry_run_is_optional() {
        let p: UiSaveParams = serde_json::from_value(json!({"window": 7})).unwrap();
        assert_eq!(p, UiSaveParams { window: 7, dry_run: false });
    }
}
