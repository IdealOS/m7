//! `Intl` in app-host: each formatter in a few locales and time zones
//! (tests/intl/cases.js, compared with tests/intl/expected.json), and that it's
//! only built when touched.
//!
//! `UPDATE_INTL_EXPECTED=1 cargo test -p app-host --test intl` rewrites the
//! expected file from what app-host gives; review the diff.

use std::path::{Path, PathBuf};
use std::time::Duration;

use app_host::runtime::{self, Exit};
use bus_client::{Client, Incoming};
use serde_json::Value;
use tokio::net::UnixListener;
use tokio::sync::mpsc;

const CASES: &str = include_str!("intl/cases.js");

struct Bus {
    dir: PathBuf,
    socket: PathBuf,
}

impl Bus {
    fn start(name: &str) -> Bus {
        let dir = std::env::temp_dir().join(format!("ah-intl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("bus.sock");
        tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
        Bus { dir, socket }
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Run `source` and give back what it sent to `svc.report`.
async fn report(name: &str, source: &str) -> Value {
    let bus = Bus::start(name);
    let svc = Client::connect(&bus.socket).await.unwrap();
    svc.claim("svc").await.unwrap();
    let mut requests = svc.take_requests().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(incoming) = requests.next().await {
            if let Incoming::Request { id, params, .. } = incoming {
                let _ = tx.send(params);
                svc.respond(id, Ok(Value::Null)).await.unwrap();
            }
        }
    });
    let client = Client::connect(&bus.socket).await.unwrap();
    let local = tokio::task::LocalSet::new();
    let exit = tokio::time::timeout(
        Duration::from_secs(30),
        local.run_until(runtime::run(client, "test.js", source)),
    )
    .await
    .expect("finished in time")
    .unwrap();
    assert_eq!(exit, Exit::Code(0));
    rx.recv().await.expect("a report")
}

#[tokio::test]
async fn formatters_match_the_expected_output() {
    let source = format!(
        "{CASES}\n__idealos.request('svc', 'report', intlCases()).then(() => __idealos.exit(0), (e) => {{ console.error(String(e)); __idealos.exit(1); }});"
    );
    let got = report("cases", &source).await;
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/intl/expected.json");
    if std::env::var_os("UPDATE_INTL_EXPECTED").is_some() {
        std::fs::write(&path, serde_json::to_string_pretty(&got).unwrap() + "\n").unwrap();
        return;
    }
    let expected: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let (got, expected) = (got.as_object().unwrap(), expected.as_object().unwrap());
    let mut wrong = Vec::new();
    for (k, want) in expected {
        if got.get(k) != Some(want) {
            wrong.push(format!("{k}: expected {want}, got {}", got.get(k).unwrap_or(&Value::Null)));
        }
    }
    for k in got.keys().filter(|k| !expected.contains_key(*k)) {
        wrong.push(format!("{k}: not in expected.json"));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn intl_is_built_on_first_touch() {
    let source = r#"
        const before = Object.getOwnPropertyDescriptor(globalThis, "Intl");
        const formatted = new Intl.NumberFormat("de-DE").format(1234.5);
        const after = Object.getOwnPropertyDescriptor(globalThis, "Intl");
        // Assigning Intl replaces it (some apps polyfill).
        const before2 = typeof before.get;
        globalThis.Intl = { mine: true };
        __idealos.request("svc", "report", {
            before: before2,
            hadValue: "value" in before,
            after: typeof after.value,
            formatted,
            replaced: Intl.mine === true,
        }).then(() => __idealos.exit(0));
    "#;
    let got = report("lazy", source).await;
    assert_eq!(
        got,
        serde_json::json!({
            "before": "function", "hadValue": false, "after": "object",
            "formatted": "1.234,5", "replaced": true,
        })
    );
}
