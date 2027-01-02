//! The iPhone's widgets, which show a few to-dos. They're a program of their own
//! (`gen/apple/Widgets`) that reads neither the database nor the vault's keys: the window
//! makes what they show (`src/widget.ts`), and `CompanionWidgets` in
//! `gen/apple/Sources` keeps it where both can get at it.
//!
//! A tap in one opens the app with an address, `moxon-companion://LIST/TODO` or
//! `moxon-companion://LIST`. The system gives a widget's address to its own app, so the
//! scheme isn't registered, and no other app or web page can use it.

use serde::Serialize;
use tauri::Url;

const SCHEME: &str = "moxon-companion";
/// The lists a widget can show.
const LISTS: [&str; 3] = ["today", "inbox", "anytime"];

/// What was tapped: a to-do, or only its list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Tap {
    pub list: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub todo: Option<String>,
}

/// The tap `url` tells of, if it's from a widget.
pub fn tap(url: &Url) -> Option<Tap> {
    if url.scheme() != SCHEME {
        return None;
    }
    let list = url.host_str().filter(|l| LISTS.contains(l))?.to_owned();
    let todo = url.path().trim_matches('/');
    Some(Tap { list, todo: (!todo.is_empty()).then(|| todo.to_owned()) })
}

/// Have the widgets show `tasks`.
#[cfg(target_os = "ios")]
pub fn show(tasks: &str) -> Result<(), String> {
    use objc2::{msg_send, runtime::AnyClass};
    use objc2_foundation::NSString;

    let class = AnyClass::get(c"CompanionWidgets").ok_or("this build has no widgets")?;
    let tasks = NSString::from_str(tasks);
    // SAFETY: the class method takes an NSString and gives a BOOL, on any thread.
    let kept: bool = unsafe { msg_send![class, show: &*tasks] };
    kept.then_some(()).ok_or_else(|| "the Keychain didn't keep the widgets' to-dos".into())
}

#[cfg(not(target_os = "ios"))]
pub fn show(_tasks: &str) -> Result<(), String> {
    Err("only an iPhone has widgets".into())
}

/// Leave nothing for the widgets to show.
pub fn clear() {
    #[cfg(target_os = "ios")]
    if let Err(e) = show("") {
        log::warn!("clearing the widgets: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_widgets_address_is_a_tap() {
        let tap = |url: &str| tap(&Url::parse(url).unwrap());
        assert_eq!(
            tap("moxon-companion://today/01ABC"),
            Some(Tap { list: "today".into(), todo: Some("01ABC".into()) })
        );
        assert_eq!(tap("moxon-companion://inbox"), Some(Tap { list: "inbox".into(), todo: None }));
        for other in ["moxon-companion://logbook/01ABC", "file:///today/01ABC", "https://today/01ABC"] {
            assert_eq!(tap(other), None, "{other}");
        }
    }
}
