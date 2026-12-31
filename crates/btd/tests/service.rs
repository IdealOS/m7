//! btd on a real broker with pretend devices: scanning, pairing (one refuses),
//! watching for changes, disconnecting, forgetting, switching off.

use std::time::Duration;

use busd::testing::TestBus;
use protocol::bluetooth::{BtKind, BtStatus};
use serde_json::json;

const AIRPODS: &str = "38:C4:3A:17:C7:53";
const KEYBOARD: &str = "F0:B3:EC:77:88:99";

fn status(v: serde_json::Value) -> BtStatus {
    serde_json::from_value(v).unwrap()
}

#[tokio::test]
async fn settings_can_pair_headphones_and_hear_the_change() {
    let dir = std::env::temp_dir().join(format!("btd-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::AllowAll)).await;
    let svc = bus.system().await;
    svc.claim("bluetooth").await.unwrap();
    tokio::spawn(btd::serve(svc, btd::Backend::Fake(btd::fake::Fake::default())));
    let settings = bus.app("org.moxon-os.settings").await;

    let first = status(settings.request("bluetooth", "status", json!(null)).await.unwrap());
    assert!(first.present && first.powered && !first.scanning);
    assert!(first.devices.is_empty(), "nothing paired, nothing found yet");
    let e = settings.request("bluetooth", "pair", json!({"address": AIRPODS})).await.unwrap_err();
    assert_eq!(e.code(), "not_found", "not found until a scan");

    let mut watch = settings.request_stream("bluetooth", "watch", json!(null)).await.unwrap();
    assert_eq!(status(watch.next().await.unwrap().unwrap()), first);
    settings.request("bluetooth", "scan", json!({"on": true})).await.unwrap();
    let found = status(watch.next().await.unwrap().unwrap());
    assert!(found.scanning);
    let names: Vec<&str> = found.devices.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, ["AirPods Pro", "WH-1000XM4", "Magic Keyboard", "Pixel 8"], "audio first, no beacons");

    let e = settings.request("bluetooth", "pair", json!({"address": KEYBOARD})).await.unwrap_err();
    assert_eq!(e.code(), "failed");
    // Addresses are matched whatever their case.
    settings.request("bluetooth", "pair", json!({"address": AIRPODS.to_lowercase()})).await.unwrap();
    let changed = tokio::time::timeout(Duration::from_secs(1), watch.next()).await.expect("a prompt update");
    let paired = status(changed.unwrap().unwrap());
    let airpods = &paired.devices[0];
    assert_eq!((airpods.address.as_str(), airpods.kind), (AIRPODS, BtKind::Audio));
    assert!(airpods.paired && airpods.connected && airpods.audio, "{airpods:?}");

    settings.request("bluetooth", "disconnect", json!({"address": AIRPODS})).await.unwrap();
    let s = status(settings.request("bluetooth", "status", json!(null)).await.unwrap());
    assert!(s.devices[0].paired && !s.devices[0].connected && !s.devices[0].audio);
    settings.request("bluetooth", "connect", json!({"address": AIRPODS})).await.unwrap();

    settings.request("bluetooth", "power", json!({"on": false})).await.unwrap();
    let off = status(settings.request("bluetooth", "status", json!(null)).await.unwrap());
    assert!(!off.powered && !off.devices[0].connected, "paired, but off");
    let e = settings.request("bluetooth", "scan", json!({"on": true})).await.unwrap_err();
    assert_eq!(e.code(), "unavailable");
    settings.request("bluetooth", "power", json!({"on": true})).await.unwrap();

    settings.request("bluetooth", "forget", json!({"address": AIRPODS})).await.unwrap();
    let s = status(settings.request("bluetooth", "status", json!(null)).await.unwrap());
    assert!(s.devices.iter().all(|d| !d.paired));
    let e = settings.request("bluetooth", "connect", json!({"address": AIRPODS})).await.unwrap_err();
    assert_eq!(e.code(), "failed", "not paired any more");
    let e = settings.request("bluetooth", "bogus", json!(null)).await.unwrap_err();
    assert_eq!(e.code(), "bad_request");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn without_bluez_it_says_so() {
    let b = btd::Backend::None;
    let s = b.status().await.unwrap();
    assert!(!s.present && !s.powered && s.devices.is_empty());
}
