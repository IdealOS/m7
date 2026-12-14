//! feedd on a real broker, with dbd started after it.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use busd::testing::TestBus;
use feedd::engine::{Engine, Read};
use feedd::state::State;
use fetch::helper::Fetch;
use fetch::{Error, Fetched, Request};
use serde_json::json;

/// No web: every fetch fails, and the URLs asked are kept.
#[derive(Default)]
struct NoWeb {
    asked: Mutex<Vec<String>>,
}

impl Fetch for NoWeb {
    fn fetch(&self, req: &Request) -> Result<Fetched, Error> {
        self.asked.lock().unwrap().push(req.url.clone());
        Err(Error::Dns("no web in tests".into()))
    }
}

/// session starts every service at once, so feedd may be up before dbd. It
/// waits for dbd, then follows the feeds at once: a Feed made just after dbd
/// comes up is fetched straight away, not after feedd's 5 s retry.
#[test]
fn feedd_started_before_db_waits_for_it() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    tokio::task::LocalSet::new().block_on(&runtime, async {
        let dir = std::env::temp_dir().join(format!("feedd-before-db-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::AllowAll)).await;

        let web = Arc::new(NoWeb::default());
        let read: Read = Arc::new(|_, _| Err("nothing to read".into()));
        let feed = bus.system().await;
        feed.claim(protocol::feed::SERVICE).await.unwrap();
        let engine =
            Engine::new(feedd::docs::BusDocs { bus: feed.clone() }, web.clone(), read, State::in_memory());
        tokio::task::spawn_local(feedd::serve(feed, engine));
        tokio::time::sleep(Duration::from_millis(300)).await;

        let db_bus = bus.system().await;
        db_bus.claim(protocol::db::SERVICE).await.unwrap();
        let db = dir.join("test.db");
        tokio::task::spawn_local(dbd::serve(db_bus, db::Store::open(&db).unwrap(), dbd::Config::beside(&db)));
        let tool = bus.system().await;
        tool.request(protocol::db::SERVICE, "schemas", json!({})).await.unwrap();
        // Give feedd's wait a moment to see dbd and start following.
        tokio::time::sleep(Duration::from_millis(400)).await;
        let url = "https://example.test/feed.xml";
        tool.request(protocol::db::SERVICE, "create", json!({"type": "Feed", "data": {"url": url}}))
            .await
            .unwrap();

        let made = Instant::now();
        while !web.asked.lock().unwrap().iter().any(|u| u == url) {
            assert!(made.elapsed() < Duration::from_secs(3), "the new feed wasn't fetched within 3 s");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let _ = std::fs::remove_dir_all(&dir);
    });
}
