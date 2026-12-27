//! Running an app from its sources: each TypeScript file is a module of its own,
//! which QuickJS asks for by name as imports reach it.
//!
//! An app is a set of files named by their path from a root (`apps/music/src/main.ts`,
//! `sdk/src/ui.ts`), an entry module among them, and an import map for the bare
//! specifiers (`@idealos/sdk` is `sdk/src/index.ts`). The files come either packed
//! ([`Sources`], `dist/sources.json`, what `tools/build-app.ts` writes and
//! installing stores) or straight from a folder on disk (`app-host --source DIR`,
//! for development).
//!
//! Resolving is deliberately plain, the same rules as `tools/build-app.ts`'s:
//! a relative specifier (`./view.ts`, `../../../sdk/src/count.ts`) names a file
//! exactly, extension and all, as the apps' tsconfig (`allowImportingTsExtensions`)
//! already has them write it; a bare one must be in the import map. Nothing
//! resolves outside the root, and a packed app sees only the files it was packed
//! with.
//!
//! Loading turns a file into JavaScript by its extension: `.ts` has its types
//! stripped (SWC's strip-only mode, which blanks the types out in place, so every
//! line and column stays where it was in the source and stack traces point into the
//! `.ts` files), `.js` is as is, `.css` and `.wgsl` are a module whose default
//! export is the file's text, and `.json` one whose default export is its value.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::{Ctx, Module, module::Declared};
use serde::{Deserialize, Serialize};

/// The bare specifier apps import the SDK by.
pub const SDK: &str = "@idealos/sdk";
/// Where the SDK's entry module is, from the root.
pub const SDK_ENTRY: &str = "sdk/src/index.ts";

/// The most a packed app's files may come to: far more than any app's sources.
pub const MAX_SOURCES_BYTES: usize = 32 * 1024 * 1024;

/// An app's sources, packed: `dist/sources.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Sources {
    /// The module the app starts at, such as `apps/music/src/main.ts`.
    pub entry: String,
    /// Bare specifiers, and the file each one is.
    #[serde(default)]
    pub imports: BTreeMap<String, String>,
    /// The app's assets by name, with their blob hashes: what the SDK's
    /// `asset(name)` looks up, as `__IDEALOS_ASSETS__`.
    #[serde(default)]
    pub assets: BTreeMap<String, String>,
    /// The version of the bus protocols ([`protocol::VERSION`]) of the SDK the app
    /// was packed with: `PROTOCOL_VERSION` in its `sdk/src/protocol.ts`. An app
    /// packed before there was one has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<u32>,
    /// Every file the app imports, by path from the root, as written.
    pub files: BTreeMap<String, String>,
}

impl Sources {
    /// Read `dist/sources.json`'s text, checking that the entry and the import
    /// map's files are in it and that every name is a plain path.
    pub fn parse(text: &str) -> Result<Sources, String> {
        if text.len() > MAX_SOURCES_BYTES {
            return Err(format!("the sources are {} bytes; at most {MAX_SOURCES_BYTES}", text.len()));
        }
        let s: Sources = serde_json::from_str(text).map_err(|e| format!("not an app's sources: {e}"))?;
        if let Some(bad) = s.files.keys().find(|p| normalize(p).as_deref() != Ok(p.as_str())) {
            return Err(format!("{bad:?} is not a plain path"));
        }
        for path in std::iter::once(&s.entry).chain(s.imports.values()) {
            if !s.files.contains_key(path) {
                return Err(format!("{path} is not among the sources"));
            }
        }
        Ok(s)
    }

    /// The app's own style sheet, as written: the `style.css` beside its entry.
    pub fn style(&self) -> Option<&str> {
        let folder = self.entry.rsplit_once('/').map_or("", |(folder, _)| folder);
        let path = if folder.is_empty() { "style.css".to_owned() } else { format!("{folder}/style.css") };
        self.files.get(&path).map(String::as_str)
    }
}

/// Where an app's files come from.
#[derive(Debug)]
enum Files {
    Packed(BTreeMap<String, String>),
    /// A folder on disk: the root, as given and canonical.
    Dir(PathBuf),
}

/// An app to run from its sources.
#[derive(Debug)]
pub struct App {
    pub entry: String,
    pub imports: BTreeMap<String, String>,
    pub assets: BTreeMap<String, String>,
    files: Files,
    /// The version of the bus protocols the app speaks, to tell the broker: a
    /// packed app's is its SDK's (1 for one packed before versions, which is what
    /// the protocols were then). An app run from a folder is as current as this
    /// build, and says nothing.
    pub speaks: Option<u32>,
    /// Time spent stripping types so far.
    strip_time: Cell<Duration>,
    /// Modules loaded so far.
    loaded: Cell<usize>,
}

impl App {
    /// The app packed in `sources`.
    pub fn packed(sources: Sources) -> App {
        let speaks = Some(sources.protocol.unwrap_or(1));
        App {
            speaks,
            ..App::new(sources.entry, sources.imports, sources.assets, Files::Packed(sources.files))
        }
    }

    /// The app in folder `dir` (with `src/main.ts`), read from disk as it's
    /// imported. The root is the nearest folder up from `dir` with the SDK in it
    /// (`sdk/src/index.ts`), so the app may import the SDK and anything else in
    /// that tree, but nothing outside it.
    pub fn from_dir(dir: &Path) -> Result<App, String> {
        let dir = dir.canonicalize().map_err(|e| format!("{}: {e}", dir.display()))?;
        let root = dir
            .ancestors()
            .find(|d| d.join(SDK_ENTRY).is_file())
            .ok_or_else(|| format!("{}: no {SDK_ENTRY} in it or any folder above it", dir.display()))?
            .to_path_buf();
        let entry = dir.join("src").join("main.ts");
        if !entry.is_file() {
            return Err(format!("{}: no src/main.ts", dir.display()));
        }
        let entry = path_name(entry.strip_prefix(&root).expect("under the root"))?;
        let imports = BTreeMap::from([(SDK.to_owned(), SDK_ENTRY.to_owned())]);
        Ok(App::new(entry, imports, BTreeMap::new(), Files::Dir(root)))
    }

    fn new(
        entry: String,
        imports: BTreeMap<String, String>,
        assets: BTreeMap<String, String>,
        files: Files,
    ) -> App {
        App {
            entry,
            imports,
            assets,
            files,
            speaks: None,
            strip_time: Cell::default(),
            loaded: Cell::default(),
        }
    }

    /// How long stripping types has taken so far, and how many modules have loaded.
    pub fn stats(&self) -> (Duration, usize) {
        (self.strip_time.get(), self.loaded.get())
    }

    fn exists(&self, path: &str) -> bool {
        match &self.files {
            Files::Packed(files) => files.contains_key(path),
            Files::Dir(root) => within(root, path).is_some_and(|p| p.is_file()),
        }
    }

    fn read(&self, path: &str) -> Result<String, String> {
        match &self.files {
            Files::Packed(files) => files.get(path).cloned().ok_or_else(|| format!("no module {path}")),
            Files::Dir(root) => {
                let file =
                    within(root, path).ok_or_else(|| format!("{path} is outside {}", root.display()))?;
                std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))
            }
        }
    }

    /// The file `specifier`, imported by module `base`, is.
    pub fn resolve(&self, base: &str, specifier: &str) -> Result<String, String> {
        let path = if specifier.starts_with("./") || specifier.starts_with("../") {
            let dir = base.rsplit_once('/').map_or("", |(dir, _)| dir);
            normalize(&format!("{dir}/{specifier}"))?
        } else if let Some(path) = self.imports.get(specifier) {
            path.clone()
        } else if specifier.starts_with('/') {
            return Err("absolute paths can't be imported; import relative to the module".into());
        } else {
            let known: Vec<&str> = self.imports.keys().map(String::as_str).collect();
            return Err(format!("no package {specifier} (there's {})", known.join(", ")));
        };
        if self.exists(&path) { Ok(path) } else { Err(format!("there's no file {path}")) }
    }

    /// Module `path` as JavaScript.
    pub fn load(&self, path: &str) -> Result<String, String> {
        let text = self.read(path)?;
        let started = Instant::now();
        let js = to_js(path, text);
        if path.ends_with(".ts") {
            self.strip_time.set(self.strip_time.get() + started.elapsed());
        }
        self.loaded.set(self.loaded.get() + 1);
        js
    }
}

/// `root`/`path`, if that's inside `root` once links are followed.
fn within(root: &Path, path: &str) -> Option<PathBuf> {
    let file = root.join(normalize(path).ok()?).canonicalize().ok()?;
    file.starts_with(root).then_some(file)
}

/// A path's name as a module's: `/`-separated, from the root.
fn path_name(path: &Path) -> Result<String, String> {
    let parts: Option<Vec<&str>> = path.components().map(|c| c.as_os_str().to_str()).collect();
    parts.map(|p| p.join("/")).ok_or_else(|| format!("{} is not UTF-8", path.display()))
}

/// `a/./b/../c.ts` as `a/c.ts`: no `.`, `..` or empty segments, not absolute,
/// and not above the root.
pub fn normalize(path: &str) -> Result<String, String> {
    if path.starts_with('/') || path.contains('\\') || path.contains('\0') {
        return Err(format!("{path:?} is not a relative path"));
    }
    let mut out: Vec<&str> = Vec::new();
    for c in Path::new(path).components() {
        match c {
            Component::Normal(s) => out.push(s.to_str().ok_or("not UTF-8")?),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop().ok_or_else(|| format!("{path} is above the root"))?;
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(format!("{path:?} is not a relative path"));
            }
        }
    }
    if out.is_empty() {
        return Err(format!("{path:?} names no file"));
    }
    Ok(out.join("/"))
}

/// File `path`'s `text` as a JavaScript module, by its extension.
pub fn to_js(path: &str, text: String) -> Result<String, String> {
    let ext = path.rsplit_once('.').map_or("", |(_, e)| e);
    match ext {
        "ts" | "mts" => strip_types(path, text),
        "js" | "mjs" => Ok(text),
        // `import style from "./style.css"` gives the sheet's text, for
        // openWindow; a shader's likewise.
        "css" | "wgsl" => Ok(format!("export default {};\n", serde_json::Value::String(text))),
        "json" => {
            serde_json::from_str::<serde_json::Value>(&text).map_err(|e| format!("{path}: {e}"))?;
            Ok(format!("export default {text}\n;\n"))
        }
        _ => Err(format!("{path}: can't import a .{ext} file")),
    }
}

/// TypeScript `text` with its types blanked out, so it runs as JavaScript with
/// every line and column where it was. Only erasable syntax is taken (the apps'
/// tsconfig has `erasableSyntaxOnly` and `verbatimModuleSyntax`): an `enum` or
/// a `namespace`, which would need code made for them, is an error.
pub fn strip_types(path: &str, text: String) -> Result<String, String> {
    use swc_common::errors::Handler;
    use swc_common::{SourceMap, sync::Lrc};

    let cm: Lrc<SourceMap> = Default::default();
    let messages = Messages::default();
    let handler = Handler::with_emitter_writer(Box::new(messages.clone()), Some(cm.clone()));
    let options = swc_ts_fast_strip::Options {
        module: Some(true),
        filename: Some(path.to_owned()),
        ..Default::default()
    };
    match swc_ts_fast_strip::operate(&cm, &handler, text, options) {
        Ok(out) => Ok(out.code),
        Err(e) => {
            let detail = messages.text();
            Err(if detail.is_empty() { format!("{path}: {e}") } else { format!("{path}: {e}\n{detail}") })
        }
    }
}

/// What SWC reported, kept to go with the error.
#[derive(Clone, Default)]
struct Messages(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl Messages {
    fn text(&self) -> String {
        let bytes = self.0.lock().map(|b| b.clone()).unwrap_or_default();
        String::from_utf8_lossy(&bytes).trim_end().to_owned()
    }
}

impl std::io::Write for Messages {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Ok(mut b) = self.0.lock() {
            b.extend_from_slice(buf);
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// [`App`] as QuickJS's module resolver and loader.
#[derive(Clone)]
pub struct AppLoader(pub Rc<App>);

impl Resolver for AppLoader {
    fn resolve<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        self.0.resolve(base, name).map_err(|e| rquickjs::Error::new_resolving_message(base, name, e))
    }
}

impl Loader for AppLoader {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<Module<'js, Declared>> {
        let js = self.0.load(name).map_err(|e| rquickjs::Error::new_loading_message(name, e))?;
        Module::declare(ctx.clone(), name, js)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packed(files: &[(&str, &str)]) -> App {
        App::packed(Sources {
            entry: files[0].0.into(),
            imports: BTreeMap::from([(SDK.into(), SDK_ENTRY.into())]),
            assets: BTreeMap::new(),
            protocol: None,
            files: files.iter().map(|(p, t)| (p.to_string(), t.to_string())).collect(),
        })
    }

    #[test]
    fn relative_imports_name_files_exactly_and_bare_ones_go_through_the_import_map() {
        let app = packed(&[
            ("apps/x/src/main.ts", ""),
            ("apps/x/src/view.ts", ""),
            ("apps/x/src/style.css", ""),
            ("sdk/src/index.ts", ""),
            ("sdk/src/count.ts", ""),
        ]);
        let base = "apps/x/src/main.ts";
        assert_eq!(app.resolve(base, "./view.ts").unwrap(), "apps/x/src/view.ts");
        assert_eq!(app.resolve(base, "./style.css").unwrap(), "apps/x/src/style.css");
        assert_eq!(app.resolve(base, "../../../sdk/src/count.ts").unwrap(), "sdk/src/count.ts");
        assert_eq!(app.resolve(base, "@idealos/sdk").unwrap(), "sdk/src/index.ts");
        assert_eq!(app.resolve("sdk/src/index.ts", "./count.ts").unwrap(), "sdk/src/count.ts");
        assert!(app.resolve(base, "./view").is_err(), "no extension guessing");
        assert!(app.resolve(base, "./missing.ts").is_err());
        assert!(app.resolve(base, "../../../../etc/passwd").is_err(), "above the root");
        assert!(app.resolve(base, "/etc/passwd").is_err());
        assert!(app.resolve(base, "left-pad").unwrap_err().contains("no package left-pad"));
    }

    #[test]
    fn normalizing_keeps_paths_under_the_root() {
        assert_eq!(normalize("a/./b/../c.ts").unwrap(), "a/c.ts");
        assert!(normalize("../a.ts").is_err());
        assert!(normalize("/a.ts").is_err());
        assert!(normalize("a/..").is_err());
    }

    #[test]
    fn an_apps_style_sheet_is_the_one_beside_its_entry() {
        let style = |entry: &str, files: &[&str]| {
            let files = files.iter().map(|f| (f.to_string(), format!("/* {f} */"))).collect();
            Sources { entry: entry.into(), files, ..Sources::default() }.style().map(str::to_owned)
        };
        let files = ["apps/a/src/style.css", "sdk/src/style.css", "style.css"];
        assert_eq!(style("apps/a/src/main.ts", &files).as_deref(), Some("/* apps/a/src/style.css */"));
        assert_eq!(style("main.ts", &files).as_deref(), Some("/* style.css */"));
        assert_eq!(style("apps/b/src/main.ts", &files), None);
    }

    #[test]
    fn a_packed_app_speaks_its_sdks_protocols_and_one_from_a_folder_this_builds() {
        let sources = |protocol: &str| {
            let text = format!(r#"{{"entry": "a/main.ts", {protocol} "files": {{"a/main.ts": ""}}}}"#);
            serde_json::from_str::<Sources>(&text).unwrap()
        };
        assert_eq!(App::packed(sources(r#""protocol": 3,"#)).speaks, Some(3));
        // Packed before there were versions: what the protocols were then.
        assert_eq!(sources("").protocol, None);
        assert_eq!(App::packed(sources("")).speaks, Some(1));
        // One run from its folder is built with the SDK beside it: current.
        let new =
            App::new("a/main.ts".into(), BTreeMap::new(), BTreeMap::new(), Files::Packed(BTreeMap::new()));
        assert_eq!(new.speaks, None);
    }

    #[test]
    fn packed_sources_must_hold_their_entry_and_plain_paths() {
        let ok = r#"{"entry": "a/main.ts", "imports": {"@idealos/sdk": "sdk/src/index.ts"},
            "files": {"a/main.ts": "", "sdk/src/index.ts": ""}}"#;
        assert!(Sources::parse(ok).is_ok());
        assert!(Sources::parse(r#"{"entry": "a/main.ts", "files": {}}"#).is_err());
        assert!(
            Sources::parse(r#"{"entry": "a/main.ts", "files": {"a/main.ts": "", "a/../../b.ts": ""}}"#)
                .is_err()
        );
        let sdk_missing = r#"{"entry": "a/main.ts", "imports": {"@idealos/sdk": "sdk/src/index.ts"}, "files": {"a/main.ts": ""}}"#;
        assert!(Sources::parse(sdk_missing).is_err());
    }

    #[test]
    fn types_are_blanked_out_in_place() {
        let ts = "import { type A, b } from \"./b.ts\";\nexport function f(x: number, y?: A): string {\n  return (x as any) + y!;\n}\ninterface I {\n  n: number;\n}\nlet z = f<string>(1);\n";
        let js = strip_types("a.ts", ts.into()).unwrap();
        assert_eq!(js.lines().count(), ts.lines().count(), "{js}");
        assert!(js.contains("export function f(x"), "{js}");
        assert!(!js.contains("number") && !js.contains("interface") && !js.contains("as any"), "{js}");
        let col = |s: &str, what: &str| s.lines().find(|l| l.contains(what)).map(|l| l.find(what));
        assert_eq!(col(&js, "return"), col(ts, "return"), "columns stay put");
    }

    #[test]
    fn syntax_that_needs_code_made_is_refused() {
        let e = strip_types("a.ts", "enum E { A, B }\n".into()).unwrap_err();
        assert!(e.starts_with("a.ts: "), "{e}");
    }

    #[test]
    fn text_files_and_json_are_modules_with_a_default_export() {
        assert_eq!(
            to_js("s.css", "a { b: \"c\" }".into()).unwrap(),
            "export default \"a { b: \\\"c\\\" }\";\n"
        );
        assert_eq!(to_js("d.json", "{\"a\": 1}".into()).unwrap(), "export default {\"a\": 1}\n;\n");
        assert!(to_js("d.json", "{".into()).is_err());
        assert!(to_js("x.png", String::new()).is_err());
    }
}
