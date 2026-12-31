//! weblited on a real broker with dbd, which decides what an app may read: the
//! app that asks for a picture may read it, and no other app may.

use std::sync::Arc;

use bus_client::Client;
use busd::testing::TestBus;
use protocol::bus::code::PERMISSION_DENIED;
use protocol::weblite::{SERVICE, WebLitePage, WebLitePicture};
use serde_json::{Value, json};
use weblited::{Weblited, fake, worker};

const APP: &str = "org.moxon-os.web-lite";
const OTHER: &str = "org.example.other";

/// The first bytes of blob `hash`, as dbd gives it to `c`, or why it won't.
async fn blob(c: &Client, hash: &str) -> Result<Vec<u8>, String> {
    use std::io::Read;
    match c.request_with("db", "get_blob", json!({"hash": hash}), Vec::new(), None).await {
        Ok(mut r) => {
            let mut start = vec![0; 4];
            std::fs::File::from(r.fds.remove(0)).read_exact(&mut start).unwrap();
            Ok(start)
        }
        Err(bus_client::CallError::Bus(e)) => Err(e.code),
        Err(e) => panic!("get_blob: {e}"),
    }
}

#[tokio::test]
async fn the_app_that_asks_for_a_picture_may_read_it_and_no_other_may() {
    let dir = std::env::temp_dir().join(format!("weblited-service-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::AllowAll)).await;
    let service = bus.system().await;
    service.claim(protocol::db::SERVICE).await.unwrap();
    let path = dir.join("test.db");
    tokio::spawn(dbd::serve(service, db::Store::open(&path).unwrap(), dbd::Config::beside(&path)));
    let tool = bus.system().await;
    for app in [APP, OTHER] {
        let doc = json!({"type": "App", "data": {"id": app, "name": app}});
        tool.request("db", "create", doc).await.unwrap();
    }
    let service = bus.system().await;
    service.claim(SERVICE).await.unwrap();
    let weblited =
        Weblited::new(Arc::new(fake::Site), Arc::new(|job, body: &[u8]| Ok(worker::work(job, body))));
    let ask = async {
        let app = bus.app(APP).await;
        let get = |method: &'static str, url: String| app.request(SERVICE, method, json!({"url": url}));
        let page: Value = get("page", "https://harbour.example/".into()).await.unwrap();
        let page: WebLitePage = serde_json::from_value(page).unwrap();
        let picture = get("picture", page.pictures[0].clone()).await.unwrap();
        let WebLitePicture { hash } = serde_json::from_value(picture).unwrap();
        assert_eq!(blob(&app, &hash).await.unwrap(), b"\x89PNG");
        assert_eq!(blob(&bus.app(OTHER).await, &hash).await.unwrap_err(), PERMISSION_DENIED);
    };
    tokio::task::LocalSet::new()
        .run_until(async {
            tokio::select! {
                r = weblited::serve(service, weblited) => panic!("weblited stopped: {r:?}"),
                () = ask => {}
            }
        })
        .await;
    let _ = std::fs::remove_dir_all(&dir);
}
