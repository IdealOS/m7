//! Desktop widgets: small windows that live on the desktop (see
//! [`protocol::scene::WIDGET_TYPE`] and `OpenWindowParams::widget`).
//!
//! Each widget placed is a `Widget` document, which its app follows: it opens a
//! widget window for each of its own, and keeps the document's `x` and `y` as
//! the window is dragged (it hears `moved`). The desktop's part is placing one,
//! from the Apps menu's Widgets submenu: it makes the document, at the pointer if
//! the menu was opened there, and starts the app if it has no window yet. The
//! window manager keeps widgets under every other window (see `restack`), on
//! every workspace, and drags them by their bodies.

use protocol::scene::WIDGET_TYPE;

use super::*;

impl Desktop {
    /// Place a widget `kind` of app `app`: at `at` (the top left corner), or
    /// where the system puts new widgets.
    pub(super) fn place_widget(&mut self, app: &str, kind: &str, at: Option<(f32, f32)>) {
        let mut data = json!({"app": app, "kind": kind});
        if let Some((x, y)) = at {
            data["x"] = json!(x.round() as i32);
            data["y"] = json!(y.round() as i32);
        }
        log::info!("widgets: placing {app}'s {kind}");
        self.request(None, protocol::db::SERVICE, "create", json!({"type": WIDGET_TYPE, "data": data}));
        // An app with a window open is following its widgets; one without may not
        // be running, or may have ended when its last widget was removed.
        if self.apps.frame_of_app(app).is_none() {
            self.request(None, "session", "launch", json!({"app": app}));
        }
    }
}
