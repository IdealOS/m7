//! netd on a real broker with the pretend network: status, scanning, joining
//! (with a wrong password first), watching for changes, forgetting.

use std::time::Duration;

use busd::testing::TestBus;
use protocol::net::{NetStatus, NetworksResult};
use serde_json::json;

#[tokio::test]
async fn settings_can_join_wifi_and_hear_the_change() {
    let dir = std::env::temp_dir().join(format!("netd-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::AllowAll)).await;
    let svc = bus.system().await;
    svc.claim("net").await.unwrap();
    tokio::spawn(netd::serve(svc, netd::Backend::Fake(netd::fake::Fake::default()), netd::ssh::Ssh::None));
    let settings = bus.app("org.moxon-os.settings").await;

    let status: NetStatus =
        serde_json::from_value(settings.request("net", "status", json!(null)).await.unwrap()).unwrap();
    assert_eq!(status.connections.len(), 1, "wired");
    let mut watch = settings.request_stream("net", "watch", json!(null)).await.unwrap();
    let first: NetStatus = serde_json::from_value(watch.next().await.unwrap().unwrap()).unwrap();
    assert_eq!(first, status);

    let nets: NetworksResult =
        serde_json::from_value(settings.request("net", "networks", json!({"rescan": true})).await.unwrap())
            .unwrap();
    assert_eq!(nets.networks[0].ssid, "Home");
    assert!(nets.networks[0].secure && !nets.networks[0].known);

    let e =
        settings.request("net", "connect", json!({"ssid": "Home", "password": "nope"})).await.unwrap_err();
    assert_eq!(e.code(), "connect_failed");
    let e = settings.request("net", "connect", json!({"ssid": "Nowhere"})).await.unwrap_err();
    assert_eq!(e.code(), "not_found");
    settings.request("net", "connect", json!({"ssid": "Home", "password": "password"})).await.unwrap();

    // The watcher hears it at once (not at the next poll).
    let changed = tokio::time::timeout(Duration::from_secs(1), watch.next()).await.expect("a prompt update");
    let changed: NetStatus = serde_json::from_value(changed.unwrap().unwrap()).unwrap();
    assert!(changed.connections.iter().any(|c| c.name == "Home" && c.kind == "wifi"));

    let nets: NetworksResult =
        serde_json::from_value(settings.request("net", "networks", json!(null)).await.unwrap()).unwrap();
    assert!(nets.networks[0].active && nets.networks[0].known);

    // Home is on both bands: it can be told to keep to one, and back.
    let home = async || -> serde_json::Value {
        settings.request("net", "networks", json!(null)).await.unwrap()["networks"][0].clone()
    };
    assert_eq!(home().await["bands"].as_array().unwrap().len(), 2);
    assert_eq!((home().await["on_band"].clone(), home().await["band"].clone()), (json!("2.4"), json!(null)));
    settings.request("net", "set_band", json!({"ssid": "Home", "band": "5"})).await.unwrap();
    assert_eq!((home().await["on_band"].clone(), home().await["band"].clone()), (json!("5"), json!("5")));
    settings.request("net", "set_band", json!({"ssid": "Home", "band": null})).await.unwrap();
    assert_eq!(home().await["band"], json!(null));
    let e = settings.request("net", "set_band", json!({"ssid": "Cafe", "band": "5"})).await.unwrap_err();
    assert_eq!(e.code(), "not_found", "only a saved network");
    settings.request("net", "forget", json!({"ssid": "Home"})).await.unwrap();
    settings.request("net", "set_wifi", json!({"enabled": false})).await.unwrap();
    let off: NetStatus =
        serde_json::from_value(settings.request("net", "status", json!(null)).await.unwrap()).unwrap();
    assert!(!off.wifi_enabled && off.connections.len() == 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn without_network_manager_it_says_so() {
    let b = netd::Backend::None;
    let s = b.status().await.unwrap();
    assert_eq!(s.state, protocol::net::NetState::Unavailable);
}

#[tokio::test]
async fn only_an_app_granted_remote_login_turns_ssh_on() {
    let dir = std::env::temp_dir().join(format!("netd-ssh-bus-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::AllowAll)).await;
    let perm = bus.system().await;
    perm.claim("perm").await.unwrap();
    // Nobody is granted anything yet.
    let mut asked = perm.take_requests().unwrap();
    let answering = perm.clone();
    tokio::spawn(async move {
        while let Some(incoming) = asked.next().await {
            if let bus_client::Incoming::Request { id, .. } = incoming {
                answering.respond(id, Ok(json!({"version": 0, "grants": []}))).await.unwrap();
            }
        }
    });
    let svc = bus.system().await;
    svc.claim("net").await.unwrap();
    let ssh = netd::ssh::Ssh::Fake(Default::default());
    tokio::spawn(netd::serve(svc, netd::Backend::None, ssh));
    let settings = bus.app("org.moxon-os.settings").await;
    let other = bus.app("org.example.wifi").await;

    for method in ["ssh_status", "ssh_on", "ssh_off"] {
        let e = settings.request("net", method, json!(null)).await.unwrap_err();
        assert_eq!(e.code(), "permission_denied", "{method}, before it's granted");
    }
    let grants = json!({"version": 1, "grants": [
        {"id": 1, "app": "org.moxon-os.settings", "capability": "remote_login", "granted": 0, "by": "t"}
    ]});
    perm.publish(protocol::perm::GRANTS_TOPIC, grants).await.unwrap();
    let mut state = None;
    for _ in 0..50 {
        if let Ok(v) = settings.request("net", "ssh_status", json!(null)).await {
            state = Some(v["state"].clone());
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(state, Some(json!("off")), "off until it's turned on");
    let on = settings.request("net", "ssh_on", json!(null)).await.unwrap();
    assert_eq!(on["user"], "root");
    assert_eq!(settings.request("net", "ssh_status", json!(null)).await.unwrap()["state"], "on");
    assert_eq!(other.request("net", "ssh_off", json!(null)).await.unwrap_err().code(), "permission_denied");
    settings.request("net", "ssh_off", json!(null)).await.unwrap();
    assert_eq!(settings.request("net", "ssh_status", json!(null)).await.unwrap()["state"], "off");
    let _ = std::fs::remove_dir_all(&dir);
}

/// #1806: netd asks the network for its status on a timer only while
/// something watches; with nobody watching it sleeps.
#[tokio::test]
async fn polls_only_while_watched() {
    use std::sync::atomic::Ordering;
    let dir = std::env::temp_dir().join(format!("netd-poll-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::AllowAll)).await;
    let svc = bus.system().await;
    svc.claim("net").await.unwrap();
    let fake = netd::fake::Fake::default();
    let reads = fake.reads();
    let poll = Duration::from_millis(20);
    tokio::spawn(netd::serve_every(svc, netd::Backend::Fake(fake), netd::ssh::Ssh::None, poll));
    let settings = bus.app("org.moxon-os.settings").await;
    // Up, and answering.
    settings.request("net", "status", json!(null)).await.unwrap();

    // Many polls' time with nobody watching: not one read.
    let idle = reads.load(Ordering::Relaxed);
    tokio::time::sleep(poll * 15).await;
    assert_eq!(reads.load(Ordering::Relaxed), idle, "no polling with nobody watching");

    // Watched, it polls.
    let mut watch = settings.request_stream("net", "watch", json!(null)).await.unwrap();
    watch.next().await.unwrap().unwrap();
    let watched = reads.load(Ordering::Relaxed);
    tokio::time::sleep(poll * 15).await;
    assert!(reads.load(Ordering::Relaxed) >= watched + 5, "polls while watched");

    // The watcher gone, it stops again.
    drop(watch);
    tokio::time::sleep(poll * 5).await;
    let after = reads.load(Ordering::Relaxed);
    tokio::time::sleep(poll * 15).await;
    assert_eq!(reads.load(Ordering::Relaxed), after, "no polling once the watcher is gone");
    let _ = std::fs::remove_dir_all(&dir);
}
