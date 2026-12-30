//! Asks an iPhone's user what to send: photos and videos with iOS's photo picker, which
//! needs no leave to see the library as the app only gets what's picked, and other files
//! with its document picker. Either gives copies, for this app to delete.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, extern_class, extern_methods,
    extern_protocol, msg_send,
};
use objc2_foundation::{NSArray, NSError, NSItemProvider, NSObject, NSString, NSURL};
use objc2_photos_ui::{
    PHPickerConfiguration, PHPickerConfigurationAssetRepresentationMode, PHPickerFilter, PHPickerResult,
};
use objc2_ui_kit::{UIDocumentPickerDelegate, UIDocumentPickerViewController, UIResponder, UIViewController};
use objc2_uniform_type_identifiers::UTType;
use protocol::import::{EXTENSIONS, Kind, kind_of};
use tauri::{AppHandle, Manager};

use crate::PickFrom;

/// The file picked at a place in the order they were picked, or why it can't be had.
type Picked = (usize, Result<PathBuf, String>);

// objc2-photos-ui has the picker's screen only for the Mac, where it's another class.
extern_class!(
    #[unsafe(super(UIViewController, UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    struct PHPickerViewController;
);

impl PHPickerViewController {
    extern_methods!(
        #[unsafe(method(initWithConfiguration:))]
        #[unsafe(method_family = init)]
        fn with(this: objc2::rc::Allocated<Self>, configuration: &PHPickerConfiguration) -> Retained<Self>;

        #[unsafe(method(setDelegate:))]
        fn set_delegate(&self, delegate: Option<&ProtocolObject<dyn PHPickerViewControllerDelegate>>);
    );
}

extern_protocol!(
    /// Hears what was picked in a [`PHPickerViewController`]. Its method has the signature
    /// iOS calls, which is all the trait's safety asks.
    #[allow(clippy::missing_safety_doc)] // the macro hides a section of it from Clippy
    unsafe trait PHPickerViewControllerDelegate: NSObjectProtocol + MainThreadOnly {
        #[unsafe(method(picker:didFinishPicking:))]
        fn picked(&self, picker: &PHPickerViewController, results: &NSArray<PHPickerResult>);
    }
);

struct Asked {
    /// Gone once they've picked: when the last copy goes, there's no more to come.
    tx: RefCell<Option<Sender<Picked>>>,
    /// Where to put photos.
    dir: PathBuf,
}

define_class!(
    /// Hears what was picked.
    // SAFETY: NSObject has no rules for its subclasses, and this has no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Asked]
    struct Hears;

    // SAFETY: NSObjectProtocol has no rules of its own.
    unsafe impl NSObjectProtocol for Hears {}

    // SAFETY: the methods have the protocol's signatures.
    unsafe impl PHPickerViewControllerDelegate for Hears {
        #[unsafe(method(picker:didFinishPicking:))]
        fn photos(&self, picker: &PHPickerViewController, results: &NSArray<PHPickerResult>) {
            picker.dismissViewControllerAnimated_completion(true, None);
            let Some(tx) = self.ivars().tx.take() else { return };
            for (i, result) in results.iter().enumerate() {
                // SAFETY: a result always has a provider.
                let provider = unsafe { result.itemProvider() };
                fetch(&provider, i, self.ivars().dir.join(i.to_string()), &tx);
            }
        }
    }

    // SAFETY: the methods have the protocol's signatures.
    unsafe impl UIDocumentPickerDelegate for Hears {
        #[unsafe(method(documentPicker:didPickDocumentsAtURLs:))]
        fn files(&self, _picker: &UIDocumentPickerViewController, urls: &NSArray<NSURL>) {
            let Some(tx) = self.ivars().tx.take() else { return };
            for (i, url) in urls.iter().enumerate() {
                let _ = tx.send((i, path_of(&url).ok_or_else(|| "A file has no name iOS can give.".into())));
            }
        }

        #[unsafe(method(documentPickerWasCancelled:))]
        fn cancelled(&self, _picker: &UIDocumentPickerViewController) {
            self.ivars().tx.take();
        }
    }
);

impl Hears {
    fn new(asked: Asked, main: MainThreadMarker) -> Retained<Hears> {
        let this = Hears::alloc(main).set_ivars(asked);
        // SAFETY: NSObject's `init` takes nothing and gives the object.
        unsafe { msg_send![super(this), init] }
    }
}

thread_local! {
    /// What hears the picker showing, or the last one: nothing else keeps it.
    static HEARING: RefCell<Option<Retained<Hears>>> = const { RefCell::new(None) };
}

/// Ask what to send. The files picked, in order, each a copy or why there's none; none if
/// they thought better of it. Photos go in `dir`, which mustn't hold any yet. This waits
/// for them to pick, and for photos to come from iCloud: not for the main thread.
pub fn pick(app: &AppHandle, from: PickFrom, dir: PathBuf) -> Result<Vec<Result<PathBuf, String>>, String> {
    let window = app.get_webview_window("main").ok_or("The app's window is gone.")?;
    let (tx, rx) = mpsc::channel();
    let (opened, opens) = mpsc::channel();
    window
        .with_webview(move |webview| {
            let asked = Asked { tx: RefCell::new(Some(tx)), dir };
            let _ = opened.send(present(webview.view_controller(), from, asked));
        })
        .map_err(|e| e.to_string())?;
    opens.recv().map_err(|_| "The picker didn't open.".to_owned())??;
    let mut picked: Vec<Picked> = rx.iter().collect();
    picked.sort_by_key(|(i, _)| *i);
    Ok(picked.into_iter().map(|(_, file)| file).collect())
}

fn present(under: *mut std::ffi::c_void, from: PickFrom, asked: Asked) -> Result<(), String> {
    let main = MainThreadMarker::new().ok_or("The picker opens only on the main thread.")?;
    // SAFETY: Tauri gives the window's own UIViewController, or null, and this is the main thread.
    let under =
        unsafe { Retained::retain(under.cast::<UIViewController>()) }.ok_or("The app has no window.")?;
    let hears = Hears::new(asked, main);
    match from {
        PickFrom::Photos => {
            // SAFETY: plain settings of a new object.
            let configuration = unsafe {
                let c = PHPickerConfiguration::new();
                c.setSelectionLimit(0); // any number
                // JPEG and H.264 in place of HEIC and HEVC, which the device may not read.
                c.setPreferredAssetRepresentationMode(
                    PHPickerConfigurationAssetRepresentationMode::Compatible,
                );
                let kinds = NSArray::from_retained_slice(&[
                    PHPickerFilter::imagesFilter(),
                    PHPickerFilter::videosFilter(),
                ]);
                c.setFilter(Some(&PHPickerFilter::anyFilterMatchingSubfilters(&kinds)));
                c
            };
            let picker = PHPickerViewController::with(PHPickerViewController::alloc(main), &configuration);
            picker.set_delegate(Some(ProtocolObject::from_ref(&*hears)));
            // Closed only by its buttons, which it tells of.
            picker.setModalInPresentation(true);
            under.presentViewController_animated_completion(&picker, true, None);
        }
        PickFrom::Files => {
            let every = EXTENSIONS.iter().flat_map(|(_, all)| *all);
            let types: Vec<_> =
                every.filter_map(|e| UTType::typeWithFilenameExtension(&NSString::from_str(e))).collect();
            let picker = UIDocumentPickerViewController::initForOpeningContentTypes_asCopy(
                UIDocumentPickerViewController::alloc(main),
                &NSArray::from_retained_slice(&types),
                true,
            );
            picker.setAllowsMultipleSelection(true);
            picker.setDelegate(Some(ProtocolObject::from_ref(&*hears)));
            under.presentViewController_animated_completion(&picker, true, None);
        }
    }
    HEARING.set(Some(hears));
    Ok(())
}

/// Have `provider` make the file of a photo or video, move it into `dir`, and say so.
fn fetch(provider: &NSItemProvider, i: usize, dir: PathBuf, tx: &Sender<Picked>) {
    let called = provider.suggestedName().map_or_else(|| "One of them".to_owned(), |n| n.to_string());
    let mut types: Vec<_> = provider
        .registeredTypeIdentifiers()
        .iter()
        .filter_map(|id| {
            let ext = UTType::typeWithIdentifier(&id)?.preferredFilenameExtension()?.to_string();
            (kind_of(&format!("x.{ext}")) != Kind::Other).then_some((ext, id))
        })
        .collect();
    // Offered beside the JPEG made of it.
    types.sort_by_key(|(ext, _)| matches!(ext.as_str(), "heic" | "heif"));
    let Some((_, id)) = types.into_iter().next() else {
        let _ = tx.send((i, Err(format!("{called} isn't a kind of photo or video your device imports."))));
        return;
    };
    let tx = tx.clone();
    let done = RcBlock::new(move |url: *mut NSURL, error: *mut NSError| {
        // SAFETY: iOS gives each as an object or null, for as long as this runs.
        let (url, error) = unsafe { (url.as_ref(), error.as_ref()) };
        let file = match url.and_then(path_of) {
            Some(path) => keep(&path, &dir).map_err(|e| format!("Couldn't copy {called}: {e}")),
            None => {
                let why = error
                    .map_or_else(|| "it isn't there".to_owned(), |e| e.localizedDescription().to_string());
                Err(format!("Couldn't get {called}: {why}"))
            }
        };
        let _ = tx.send((i, file));
    });
    // SAFETY: the block takes what the method gives it, on any thread.
    unsafe { provider.loadFileRepresentationForTypeIdentifier_completionHandler(&id, &done) };
}

/// Move the file at `path`, which iOS is about to delete, into `dir`.
fn keep(path: &Path, dir: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let to = dir.join(path.file_name().unwrap_or("photo".as_ref()));
    std::fs::rename(path, &to).or_else(|_| std::fs::copy(path, &to).map(drop))?;
    Ok(to)
}

fn path_of(url: &NSURL) -> Option<PathBuf> {
    url.path().map(|p| PathBuf::from(p.to_string()))
}

/// Delete the files at `paths`, copies iOS made for this app: only ones in its own folder.
pub fn discard(paths: &[PathBuf]) {
    let Some(home) = std::env::home_dir().and_then(|h| h.canonicalize().ok()) else { return };
    for path in paths {
        if path.canonicalize().is_ok_and(|p| p.starts_with(&home)) {
            let _ = std::fs::remove_file(path);
        }
    }
}
