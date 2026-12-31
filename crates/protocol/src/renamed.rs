//! The system's own apps by their ids from before the rename to Moxon (#1596):
//! `org.idealos.mail` is now `org.moxon-os.mail`.
//!
//! For converting what a device has stored under an old id, which each service does
//! with its own data as it starts, and for an app to keep hold of what it made under
//! its old id ([`before`]). **Never for deciding what an app with an old id may do:**
//! taking it for the new app would trust any app that called itself
//! `org.idealos.passwords`. For the same reason these are the 43 apps there were,
//! and not whatever starts with the old prefix.

use serde_json::Value;

const OLD: &str = "org.idealos.";
const NEW: &str = "org.moxon-os.";

/// The apps the system came with when they were renamed, by the last part of their
/// ids. It never grows: an app made since has no old id.
pub const APPS: [&str; 43] = [
    "ask",
    "assistant",
    "browser",
    "calendar",
    "cards",
    "chat",
    "clipboard",
    "clock",
    "contacts",
    "draw",
    "editor",
    "feeds",
    "files",
    "gallery",
    "history",
    "inspector",
    "magnifier",
    "mahjong",
    "mail",
    "mandelbrot",
    "mines",
    "monitor",
    "music",
    "notes",
    "passwords",
    "photos",
    "reader",
    "settings",
    "shader-lab",
    "social",
    "styles",
    "synth-lab",
    "tables",
    "terminal",
    "todo",
    "type-lab",
    "videos",
    "voice-lab",
    "web",
    "web-lite",
    "widgets",
    "wiki",
    "writer",
];

/// What wrote a change the conversion made, in histories and logs.
pub const ORIGIN: &str = "rename";

/// Each app's old id and its new one.
pub fn apps() -> impl Iterator<Item = (String, String)> {
    APPS.iter().map(|a| (format!("{OLD}{a}"), format!("{NEW}{a}")))
}

/// The new id of the app whose old one is `id`; none if it isn't one of theirs.
pub fn app(id: &str) -> Option<String> {
    let name = id.strip_prefix(OLD)?;
    APPS.contains(&name).then(|| format!("{NEW}{name}"))
}

/// The old id of the app whose new one is `id`; none if it had none. What a document
/// or a change recorded as its maker says this for good, and it's the app's still.
pub fn before(id: &str) -> Option<String> {
    let name = id.strip_prefix(NEW)?;
    APPS.contains(&name).then(|| format!("{OLD}{name}"))
}

/// A setting's key that starts with an old id (`org.idealos.editor.windows`), with
/// the new one.
pub fn key(key: &str) -> Option<String> {
    let rest = key.strip_prefix(OLD)?;
    let (name, _) = rest.split_once('.')?;
    APPS.contains(&name).then(|| format!("{NEW}{rest}"))
}

/// What names an app as `app:<id>` (a style sheet's target, where a shortcut
/// holds), with the new id.
pub fn target(target: &str) -> Option<String> {
    app(target.strip_prefix("app:")?).map(|id| format!("app:{id}"))
}

/// Give every string in `value` that is an old id, or a key or target with one, the
/// new id. Whether there was any.
pub fn strings(value: &mut Value) -> bool {
    match value {
        Value::String(s) => match app(s).or_else(|| key(s)).or_else(|| target(s)) {
            Some(new) => {
                *s = new;
                true
            }
            None => false,
        },
        Value::Array(all) => all.iter_mut().fold(false, |any, v| strings(v) | any),
        Value::Object(map) => map.values_mut().fold(false, |any, v| strings(v) | any),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_the_systems_own_old_ids_have_new_ones() {
        assert_eq!(app("org.idealos.mail").as_deref(), Some("org.moxon-os.mail"));
        assert_eq!(app("org.idealos.web-lite").as_deref(), Some("org.moxon-os.web-lite"));
        for other in ["org.idealos.mine", "org.idealos.mail.x", "org.idealos.", "org.moxon-os.mail", "mail"] {
            assert_eq!(app(other), None, "{other}");
        }
        for other in ["org.idealos.mail", "org.moxon-os.mine", "org.example.mail"] {
            assert_eq!(before(other), None, "{other}");
        }
        assert_eq!(key("org.idealos.editor.windows").as_deref(), Some("org.moxon-os.editor.windows"));
        for other in ["org.idealos.editor", "org.idealos.mine.windows", "mail.sidebar"] {
            assert_eq!(key(other), None, "{other}");
        }
        assert_eq!(target("app:org.idealos.web").as_deref(), Some("app:org.moxon-os.web"));
        for other in ["system", "org.idealos.web", "app:org.example.web"] {
            assert_eq!(target(other), None, "{other}");
        }
        for (old, new) in apps() {
            assert!(crate::bus::valid_app_id(&new), "{new}");
            assert_eq!(before(&new).as_ref(), Some(&old));
            assert_eq!(app(&old), Some(new));
        }
    }

    #[test]
    fn a_kept_layout_opens_the_same_apps() {
        let window = |app: &str| json!({"app": app, "nth": 0, "x": 1.0, "y": 2.0, "width": 3, "height": 4, "workspace": 1});
        let layout = |apps: [&str; 2]| -> crate::session::WindowLayout {
            serde_json::from_value(json!({"workspace": 1, "windows": apps.map(window)})).unwrap()
        };
        let mut l = layout(["org.idealos.mail", "org.example.a"]);
        l.rename_apps();
        assert_eq!(l, layout(["org.moxon-os.mail", "org.example.a"]));
    }

    #[test]
    fn strings_change_wherever_they_are_and_names_of_fields_do_not() {
        let mut v =
            json!({"key": {"$in": ["org.idealos.browser.queries", "mail.sidebar"]}, "org.idealos.mail": 1});
        assert!(strings(&mut v));
        assert_eq!(
            v,
            json!({"key": {"$in": ["org.moxon-os.browser.queries", "mail.sidebar"]}, "org.idealos.mail": 1})
        );
        assert!(!strings(&mut v), "twice is once");
    }
}
