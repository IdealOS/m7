//! Intl's defaults follow the process's `TZ` (session sets it from the
//! `time.zone` setting) and `LANG`. In a test binary of its own, since it sets
//! environment variables.

use std::time::Duration;

use app_host::runtime::{self, Exit};
use bus_client::{Client, Incoming};
use serde_json::{Value, json};
use tokio::net::UnixListener;

#[tokio::test]
async fn defaults_follow_tz_and_lang() {
    // SAFETY: the only test in this binary, set before anything reads them.
    unsafe {
        std::env::set_var("TZ", "Asia/Tokyo");
        std::env::set_var("LANG", "de_DE.UTF-8");
        std::env::remove_var("LC_ALL");
        std::env::remove_var("LC_MESSAGES");
    }
    let dir = std::env::temp_dir().join(format!("ah-intl-defaults-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("bus.sock");
    tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
    let svc = Client::connect(&socket).await.unwrap();
    svc.claim("svc").await.unwrap();
    let mut requests = svc.take_requests().unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(Incoming::Request { id, params, .. }) = requests.next().await {
            let _ = tx.send(params);
            svc.respond(id, Ok(Value::Null)).await.unwrap();
        }
    });
    let source = r#"
        const at = Date.UTC(2026, 2, 15, 14, 5, 9);
        const r = new Intl.DateTimeFormat().resolvedOptions();
        __idealos.request("svc", "report", {
            locale: r.locale,
            timeZone: r.timeZone,
            date: new Date(at).toLocaleString(),
            number: (1234.5).toLocaleString(),
            sorted: ["z", "ä", "a"].sort((a, b) => a.localeCompare(b)).join(""),
        }).then(() => __idealos.exit(0));
    "#;
    let client = Client::connect(&socket).await.unwrap();
    let local = tokio::task::LocalSet::new();
    let exit =
        tokio::time::timeout(Duration::from_secs(30), local.run_until(runtime::run(client, "t.js", source)))
            .await
            .unwrap()
            .unwrap();
    assert_eq!(exit, Exit::Code(0));
    let got = rx.recv().await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        got,
        json!({
            "locale": "de-DE",
            "timeZone": "Asia/Tokyo",
            "date": "15.03.2026, 23:05:09",
            "number": "1.234,5",
            "sorted": "aäz",
        })
    );
}
