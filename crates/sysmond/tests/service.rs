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
    let app = bus.app("org.moxon-os.monitor").await;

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
    let app = bus.app("org.moxon-os.monitor").await;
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
    let app = bus.app("org.moxon-os.monitor").await;
    let e = app.request("sysmon", "sample", json!({})).await.unwrap_err();
    assert_eq!(e.code(), "unavailable");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn an_app_sees_the_work_services_publish() {
    use bus_client::activity::{Work, follow};
    use protocol::activity::ActivityList;
    use protocol::progress::Progress;

    let (bus, dir) = start("activity", Source::Fake(Default::default())).await;
    let app = bus.app("org.moxon-os.monitor").await;
    let none: ActivityList =
        serde_json::from_value(app.request("sysmon", "activity", json!(null)).await.unwrap()).unwrap();
    assert!(none.activities.is_empty());

    let mut watch = app.request_stream("sysmon", "activity", json!(null)).await.unwrap();
    let mut next = async || -> ActivityList {
        let part = tokio::time::timeout(Duration::from_secs(3), watch.next()).await.expect("a part");
        serde_json::from_value(part.unwrap().unwrap()).unwrap()
    };
    assert!(next().await.activities.is_empty());

    // An import service follows its own status; it says it's "someone-else",
    // but it holds `import`, so that's what it's listed as.
    let svc = bus.system().await;
    svc.claim("import").await.unwrap();
    let (status, rx) = tokio::sync::watch::channel(None::<u64>);
    let job = follow(svc, "someone-else", "import", rx, |done| {
        done.map(|d| Work::new("Importing from Photos", Some(Progress::items(d, Some(10)))))
    });
    status.send_replace(Some(3));
    let mut seen = next().await;
    while seen.activities.first().and_then(|a| a.progress.as_ref()).map(|p| p.done) != Some(3) {
        seen = next().await;
    }
    let a = &seen.activities[0];
    assert_eq!(
        (a.service.as_str(), a.id.as_str(), a.title.as_str()),
        ("import", "import", "Importing from Photos")
    );

    // When it stops, it's gone.
    status.send_replace(None);
    while !next().await.activities.is_empty() {}
    drop(status);
    job.await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// The line sysmond logs once a minute has the kernel's count and the compositor's,
/// and goes without the compositor's when there's none.
#[tokio::test]
async fn the_logs_line_asks_the_compositor_what_it_holds() {
    let (bus, dir) = start("gpuline", Source::Fake(Default::default())).await;
    let sysmond = bus.system().await;
    let monitor = Monitor::new(Source::Fake(Default::default()));
    let alone = sysmond::gpu_line::now(&sysmond, &monitor).await.unwrap();
    assert!(alone.starts_with("gpu memory ") && !alone.contains("counts"), "{alone}");

    let compositor = bus.system().await;
    compositor.claim("compositor").await.unwrap();
    let mut requests = compositor.take_requests().unwrap();
    tokio::spawn(async move {
        while let Some(bus_client::Incoming::Request { id, method, .. }) = requests.next().await {
            assert_eq!(method, "gpu_memory");
            let held = protocol::scene::CompositorGpuMemory { display: 60 << 20, ..Default::default() };
            let _ = compositor.respond(id, Ok(serde_json::to_value(held.summed()).unwrap())).await;
        }
    });
    let both = sysmond::gpu_line::now(&sysmond, &monitor).await.unwrap();
    assert!(
        both.contains("(compositor 2") && both.contains("counts 60: ") && both.ends_with("display 60"),
        "{both}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// dbd's load is in each sample; a sample goes without it, soon, when dbd isn't there or
/// says nothing.
#[tokio::test]
async fn a_sample_has_the_databases_load_and_doesnt_wait_long_for_it() {
    use protocol::db::LoadResult;
    use std::sync::atomic::{AtomicBool, Ordering};

    let fs = sysmond::reading::ProcFs {
        root: concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/pi4").into(),
        mounts: vec!["/".into()],
        page_size: 4096,
        ticks_per_sec: 100.0,
    };
    let (bus, dir) = start("database", Source::Proc(fs)).await;
    let app = bus.app("org.moxon-os.monitor").await;
    let sample = async || -> Sample {
        serde_json::from_value(app.request("sysmon", "sample", json!({})).await.unwrap()).unwrap()
    };
    assert_eq!(sample().await.database, None, "no dbd");

    let dbd = bus.system().await;
    dbd.claim("db").await.unwrap();
    let mut requests = dbd.take_requests().unwrap();
    let mute = std::sync::Arc::new(AtomicBool::new(false));
    let muted = mute.clone();
    tokio::spawn(async move {
        let mut load = LoadResult { readers: 2, ..Default::default() };
        while let Some(incoming) = requests.next().await {
            let bus_client::Incoming::Request { id, method, .. } = incoming else { continue };
            assert_eq!(method, "load");
            load.up_ms += 1000.0;
            load.writes += 4;
            load.store_busy_ms += 250.0;
            if !muted.load(Ordering::SeqCst) {
                let _ = dbd.respond(id, Ok(serde_json::to_value(&load).unwrap())).await;
            }
        }
    });
    let next = async || {
        // Sooner, the last sample is answered again.
        tokio::time::sleep(Duration::from_millis(550)).await;
        sample().await.database
    };
    assert_eq!(next().await, None, "one answer gives no rate yet");
    let d = next().await.expect("two do");
    assert_eq!((d.busy, d.store_busy, d.writes), (0.25, 0.25, 4.0));

    mute.store(true, Ordering::SeqCst);
    let began = Instant::now();
    assert_eq!(next().await, None);
    assert!(began.elapsed() < Duration::from_millis(1500), "{:?}", began.elapsed());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn the_battery_is_followed_on_its_own() {
    // A device whose battery is a file we can change, with no kernel to say so.
    let root = std::env::temp_dir().join(format!("sysmond-battery-root-{}", std::process::id()));
    let supply = root.join("sys/class/power_supply/BAT0");
    std::fs::create_dir_all(&supply).unwrap();
    let is = |percent: u8| {
        let text = format!(
            "POWER_SUPPLY_TYPE=Battery\nPOWER_SUPPLY_STATUS=Discharging\nPOWER_SUPPLY_CAPACITY={percent}\n"
        );
        std::fs::write(supply.join("uevent"), text).unwrap();
    };
    is(78);
    let mut fs = sysmond::reading::ProcFs::system();
    fs.root = root.clone();
    let (bus, dir) = start("battery", Source::Proc(fs)).await;
    let app = bus.app("org.moxon-os.monitor").await;
    let mut parts = app.request_stream("sysmon", "battery", json!(null)).await.unwrap();
    let first = parts.next().await.unwrap().unwrap();
    assert_eq!(first, json!({"battery": {"percent": 78, "state": "discharging", "plugged_in": false}}));
    is(77);
    let now = app.request("sysmon", "battery", json!(null)).await.unwrap();
    assert_eq!(now["battery"]["percent"], 77);
    std::fs::remove_file(supply.join("uevent")).unwrap();
    assert_eq!(app.request("sysmon", "battery", json!(null)).await.unwrap(), json!({}), "taken out");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&root);
}
