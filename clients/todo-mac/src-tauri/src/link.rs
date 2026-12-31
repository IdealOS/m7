//! Opens a link in the app that's for it: the browser, or Mail.

use tauri::Url;

/// Open web or email address `url`. The window shows links out of notes, which anyone may
/// have written, so nothing else is opened: another scheme could start any app with whatever
/// the link says.
pub fn open(url: &str) -> Result<(), String> {
    open_in_app(&address(url)?)
}

fn address(url: &str) -> Result<Url, String> {
    match Url::parse(url) {
        Ok(u) if matches!(u.scheme(), "http" | "https" | "mailto") => Ok(u),
        _ => Err("Only web and email links can be opened.".into()),
    }
}

#[cfg(not(target_os = "ios"))]
fn open_in_app(url: &Url) -> Result<(), String> {
    // It starts with its scheme, so it can't be taken for an option.
    let done = std::process::Command::new("/usr/bin/open")
        .arg(url.as_str())
        .output()
        .map_err(|e| format!("Couldn't open the link: {e}"))?;
    if done.status.success() {
        return Ok(());
    }
    log::warn!("open: {}", String::from_utf8_lossy(&done.stderr));
    Err("No app on this Mac opened the link.".into())
}

/// On the main thread.
#[cfg(target_os = "ios")]
fn open_in_app(url: &Url) -> Result<(), String> {
    use objc2_foundation::{NSDictionary, NSString, NSURL};

    let main = objc2::MainThreadMarker::new().ok_or("A link opens only from the main thread.")?;
    let url = NSURL::URLWithString(&NSString::from_str(url.as_str())).ok_or("iOS can't read this link.")?;
    let app = objc2_ui_kit::UIApplication::sharedApplication(main);
    // SAFETY: there are no options, so none is of the wrong type.
    unsafe { app.openURL_options_completionHandler(&url, &NSDictionary::new(), None) };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_and_email_addresses_are_opened() {
        for good in ["https://example.com/a?b=c#d", "HTTP://example.com", "mailto:ada@example.com"] {
            assert!(address(good).is_ok(), "{good}");
        }
        for bad in ["file:///etc/hosts", "javascript:alert(1)", "ssh://host", "-R", "/etc/hosts", "", "tel:1"]
        {
            assert!(address(bad).is_err(), "{bad}");
        }
    }
}
