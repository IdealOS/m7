//! Shows a file from the library on an iPhone: iOS's own preview, over the app. It plays
//! songs and videos, and its Share button hands the file to other apps.

use std::cell::RefCell;
use std::path::Path;
use std::sync::mpsc;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString, NSURL};
use objc2_ui_kit::{
    UIDocumentInteractionController, UIDocumentInteractionControllerDelegate, UIViewController,
};
use tauri::{AppHandle, Manager};

define_class!(
    /// Says what the preview goes over.
    // SAFETY: NSObject has no rules for its subclasses, and this has no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Retained<UIViewController>]
    struct Over;

    // SAFETY: NSObjectProtocol has no rules of its own.
    unsafe impl NSObjectProtocol for Over {}

    // SAFETY: the method has the protocol's signature.
    unsafe impl UIDocumentInteractionControllerDelegate for Over {
        #[unsafe(method_id(documentInteractionControllerViewControllerForPreview:))]
        fn over(&self, _preview: &UIDocumentInteractionController) -> Retained<UIViewController> {
            self.ivars().clone()
        }
    }
);

impl Over {
    fn new(under: Retained<UIViewController>, main: MainThreadMarker) -> Retained<Over> {
        let this = Over::alloc(main).set_ivars(under);
        // SAFETY: NSObject's `init` takes nothing and gives the object.
        unsafe { msg_send![super(this), init] }
    }
}

thread_local! {
    /// The preview showing, or the last one: nothing else keeps it or its delegate.
    static SHOWING: RefCell<Option<(Retained<UIDocumentInteractionController>, Retained<Over>)>> =
        const { RefCell::new(None) };
}

/// Show the file at `path`. False if iOS can't show its kind. Not for the main thread,
/// which it waits for.
pub fn show(app: &AppHandle, path: &Path) -> Result<bool, String> {
    let window = app.get_webview_window("main").ok_or("The app's window is gone.")?;
    let path = path.to_str().ok_or("The file has a name iOS can't read.")?.to_owned();
    let (tx, rx) = mpsc::channel();
    window
        .with_webview(move |webview| {
            let _ = tx.send(present(webview.view_controller(), &path));
        })
        .map_err(|e| e.to_string())?;
    rx.recv().map_err(|_| "The preview didn't open.".to_owned())?
}

fn present(under: *mut std::ffi::c_void, path: &str) -> Result<bool, String> {
    let main = MainThreadMarker::new().ok_or("The preview opens only on the main thread.")?;
    // SAFETY: Tauri gives the window's own UIViewController, or null, and this is the main thread.
    let under =
        unsafe { Retained::retain(under.cast::<UIViewController>()) }.ok_or("The app has no window.")?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    let preview = UIDocumentInteractionController::interactionControllerWithURL(&url, main);
    let over = Over::new(under, main);
    preview.setDelegate(Some(ProtocolObject::from_ref(&*over)));
    let shown = preview.presentPreviewAnimated(true);
    SHOWING.set(shown.then_some((preview, over)));
    Ok(shown)
}
