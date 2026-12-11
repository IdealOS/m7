//! `Temporal` in app-host: tests/temporal/cases.js, compared with what Node
//! (V8's Temporal) gives for the same cases (tests/temporal/expected.json,
//! from tests/temporal/node-expected.mjs), less the differences listed in
//! [`KNOWN_DIFFERENCES`]; and that it's only built when touched.
//!
//! The cases' results from app-host are written to
//! `target/temporal-cases.json`, for comparing by hand.

use std::path::{Path, PathBuf};
use std::time::Duration;

use app_host::runtime::{self, Exit};
use bus_client::{Client, Incoming};
use serde_json::Value;
use tokio::net::UnixListener;
use tokio::sync::mpsc;

const CASES: &str = include_str!("temporal/cases.js");

struct Bus {
    dir: PathBuf,
    socket: PathBuf,
}

impl Bus {
    fn start(name: &str) -> Bus {
        let dir = std::env::temp_dir().join(format!("ah-temporal-{name}-{}", std::process::id()));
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

/// Cases where app-host and Node differ, and why. Each is checked: if it
/// stops differing, the test says so, so the list stays true.
const KNOWN_DIFFERENCES: &[(&str, &str)] = &[
    (
        "locale zoned",
        "app-host's Intl (ICU4X, CLDR) puts U+202F before AM/PM, as CLDR says; V8 swaps it for a plain space",
    ),
    (
        "locale yearmonth",
        "the spec (and V8) throw a RangeError when an ISO-calendar PlainYearMonth is formatted in a \
         Gregorian locale; app-host formats it, which is what an app wants",
    ),
];

#[tokio::test]
async fn cases_match_node() {
    let source = format!(
        "{CASES}\n__idealos.request('svc', 'report', temporalCases()).then(() => __idealos.exit(0), (e) => {{ console.error(String(e)); __idealos.exit(1); }});"
    );
    let got = report("cases", &source).await;
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let _ = std::fs::write(
        dir.join("../../target/temporal-cases.json"),
        serde_json::to_string_pretty(&got).unwrap() + "\n",
    );
    let expected: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("tests/temporal/expected.json")).unwrap())
            .unwrap();
    let (got, expected) = (got.as_object().unwrap(), expected.as_object().unwrap());
    let known = |k: &str| KNOWN_DIFFERENCES.iter().any(|(name, _)| *name == k);
    let mut wrong = Vec::new();
    for (k, want) in expected {
        let same = got.get(k) == Some(want);
        if !same && !known(k) {
            wrong.push(format!("{k}: Node gives {want}, app-host {}", got.get(k).unwrap_or(&Value::Null)));
        } else if same && known(k) {
            wrong.push(format!("{k}: listed as a known difference, but now matches Node"));
        }
    }
    for k in got.keys().filter(|k| !expected.contains_key(*k)) {
        wrong.push(format!("{k}: not in expected.json (run node-expected.mjs)"));
    }
    assert!(wrong.is_empty(), "{} of {} cases differ:\n{}", wrong.len(), expected.len(), wrong.join("\n"));
}

#[tokio::test]
async fn temporal_is_built_on_first_touch() {
    let source = r#"
        const before = Object.getOwnPropertyDescriptor(globalThis, "Temporal");
        const date = Temporal.PlainDate.from("2026-03-15").add({ days: 1 }).toString();
        const after = Object.getOwnPropertyDescriptor(globalThis, "Temporal");
        const getter = typeof before.get;
        globalThis.Temporal = { mine: true };
        __idealos.request("svc", "report", {
            before: getter, after: typeof after.value, date, replaced: Temporal.mine === true,
        }).then(() => __idealos.exit(0));
    "#;
    let got = report("lazy", source).await;
    assert_eq!(
        got,
        serde_json::json!({"before": "function", "after": "object", "date": "2026-03-16", "replaced": true})
    );
}
