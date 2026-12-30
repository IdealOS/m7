//! Keeps pages from fetching adverts and trackers ([`webfilter`]): Servo asks
//! about each request before it makes it.

use std::cell::Cell;
use std::rc::Rc;

use servo::{ServoDelegate, WebResourceLoad, WebResourceResponse};
use url::Url;

/// Whether to block, shared by every page, and how many requests were.
#[derive(Clone, Default)]
pub struct Filter(Rc<State>);

#[derive(Default)]
struct State {
    off: Cell<bool>,
    blocked: Cell<u64>,
}

impl Filter {
    pub fn set(&self, on: bool) {
        self.0.off.set(!on);
    }

    pub fn blocked(&self) -> u64 {
        self.0.blocked.get()
    }

    /// Lets `load`, for the page at `page`, go ahead, or fails it as if the
    /// server couldn't be reached. A page itself always loads.
    pub fn load(&self, page: Option<&Url>, load: WebResourceLoad) {
        let request = load.request();
        if self.0.off.get() || request.is_for_main_frame {
            return;
        }
        let url = request.url.clone().into_url();
        let host = url.host_str().unwrap_or_default();
        if webfilter::blocks(host, page.and_then(Url::host_str)) {
            self.0.blocked.set(self.0.blocked.get() + 1);
            load.intercept(WebResourceResponse::new(url)).cancel();
        }
    }
}

/// For requests that no page makes, such as a service worker's.
impl ServoDelegate for Filter {
    fn load_web_resource(&self, load: WebResourceLoad) {
        let from = load.request().referrer_url.clone().map(|u| u.into_url());
        self.load(from.as_ref(), load);
    }
}
