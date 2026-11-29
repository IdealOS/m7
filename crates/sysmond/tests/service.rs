//! sysmond on a real broker: a sample with processes, a watch that streams a
//! sample about every second, bad requests, and a device with no `/proc`.

use std::time::{Duration, Instant};

use busd::testing::TestBus;
use protocol::sysmon::Sample;
use serde_json::json;
use sysmond::{Monitor, Source};

async fn start(name: &str, source: Source) -> (TestBus, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("sysmond-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::AllowAll)).await;
    let svc = bus.system().await;
    svc.claim("sysmon").await.unwrap();
    tokio::spawn(sysmond::serve(svc, Monitor::new(source)));
    (bus, dir)
}

#[tokio::test]
async fn an_app_samples_and_watches() {
    let (bus, dir) = start("watch", Source::Fake(Default::default())).await;
    let app = bus.app("org.idealos.monitor").await;

    let s: Sample = serde_json::from_value(
        app.request("sysmon", "sample", json!({"processes": 3, "sort": "memory"})).await.unwrap(),
    )
    .unwrap();
    assert_eq!(s.cpu.cores.len(), 4);
    assert!(s.cpu.busy > 0.0);
    assert_eq!(s.gpu.as_ref().unwrap().driver, "v3d");
    assert_eq!(s.processes.len(), 3);
    assert_eq!(s.processes[0].name, "browser-host", "the largest first");
    assert!(s.processes.windows(2).all(|w| w[0].memory >= w[1].memory));

    // Without processes asked for, none are sent.
    let bare: Sample =
        serde_json::from_value(app.request("sysmon", "sample", json!(null)).await.unwrap()).unwrap();
    assert!(bare.processes.is_empty());

    let started = Instant::now();
    let mut watch = app.request_stream("sysmon", "watch", json!({"processes": 5})).await.unwrap();
    let first: Sample = serde_json::from_value(watch.next().await.unwrap().unwrap()).unwrap();
    assert_eq!(first.processes.len(), 5);
    let second = tokio::time::timeout(Duration::from_secs(3), watch.next()).await.expect("a second sample");
    let second: Sample = serde_json::from_value(second.unwrap().unwrap()).unwrap();
    assert!(second.uptime_secs > first.uptime_secs);
    assert!(started.elapsed() >= Duration::from_millis(900), "about a second apart");
    assert!(second.processes.windows(2).all(|w| w[0].cpu >= w[1].cpu), "busiest first");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn bad_requests_are_refused() {
    let (bus, dir) = start("bad", Source::Fake(Default::default())).await;
    let app = bus.app("org.idealos.monitor").await;
    let e = app.request("sysmon", "watch", json!({})).await.unwrap_err();
    assert_eq!(e.code(), "bad_request", "watch must be streamed");
    let e = app.request("sysmon", "reboot", json!({})).await.unwrap_err();
    assert_eq!(e.code(), "bad_request");
    let e = app.request("sysmon", "sample", json!({"processes": "lots"})).await.unwrap_err();
    assert_eq!(e.code(), "bad_request");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn without_proc_it_says_so() {
    let mut fs = sysmond::reading::ProcFs::system();
    fs.root = "/nonexistent-root".into();
    let (bus, dir) = start("noproc", Source::Proc(fs)).await;
    let app = bus.app("org.idealos.monitor").await;
    let e = app.request("sysmon", "sample", json!({})).await.unwrap_err();
    assert_eq!(e.code(), "unavailable");
    let _ = std::fs::remove_dir_all(&dir);
}
