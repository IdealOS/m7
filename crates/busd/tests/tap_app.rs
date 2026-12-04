//! `tap_app` on a real broker: a tool follows one app's traffic as stream parts.

use std::time::Duration;

use bus_client::{Client, Incoming};
use busd::testing::TestBus;
use protocol::broker::{TapAppEvent, TapDir};
use protocol::bus::code;
use serde_json::{Value, json};

async fn echo(bus: &TestBus) -> Client {
    let svc = bus.system().await;
    svc.claim("echo").await.unwrap();
    let mut requests = svc.take_requests().unwrap();
    let responder = svc.clone();
    tokio::spawn(async move {
        while let Some(Incoming::Request { id, params, .. }) = requests.next().await {
            responder.respond(id, Ok(params)).await.unwrap();
        }
    });
    svc
}

async fn next(tap: &mut bus_client::Stream) -> TapAppEvent {
    let part = tokio::time::timeout(Duration::from_secs(2), tap.next()).await.unwrap().unwrap().unwrap();
    serde_json::from_value(part).unwrap()
}

#[tokio::test]
async fn a_tool_follows_an_apps_requests_and_answers() {
    let dir = std::env::temp_dir().join(format!("busd-tapapp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::AllowAll)).await;
    let _svc = echo(&bus).await;
    let notes = bus.app("org.x.notes").await;
    let tool = bus.system().await;
    let mut tap = tool.request_stream("bus", "tap_app", json!({"app": "org.x.notes"})).await.unwrap();
    // The tap is open once the broker has read the request; any later round trip shows that.
    tool.hello().await.unwrap();

    assert_eq!(notes.request("echo", "echo", json!({"n": 1})).await.unwrap(), json!({"n": 1}));
    let out = next(&mut tap).await;
    assert_eq!((out.dir, out.kind.as_str(), out.peer.as_str()), (TapDir::Out, "request", "echo"));
    assert_eq!((out.method.as_deref(), out.body.as_deref()), (Some("echo"), Some(r#"{"n":1}"#)));
    let back = next(&mut tap).await;
    assert_eq!((back.dir, back.kind.as_str(), back.ok), (TapDir::In, "response", Some(true)));
    assert_eq!(back.id, out.id, "paired by the app's own id");

    // A refusal from the broker shows too.
    let err = notes.request("nobody", "x", Value::Null).await.unwrap_err();
    assert_eq!(err.code(), code::NO_SUCH_SERVICE);
    next(&mut tap).await;
    let refused = next(&mut tap).await;
    assert_eq!((refused.peer.as_str(), refused.error.unwrap().code.as_str()), ("bus", code::NO_SUCH_SERVICE));

    // Dropping the stream cancels the tap: the broker keeps routing without it.
    drop(tap);
    tool.hello().await.unwrap();
    assert_eq!(notes.request("echo", "echo", json!(2)).await.unwrap(), json!(2));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn apps_may_not_tap_without_inspect_bus() {
    let dir = std::env::temp_dir().join(format!("busd-tapdeny-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::policy::Grants::new())).await;
    let app = bus.app("org.x.curious").await;
    let mut tap = app.request_stream("bus", "tap_app", json!({"app": "org.x.notes"})).await.unwrap();
    let end = tokio::time::timeout(Duration::from_secs(2), tap.next()).await.unwrap().unwrap();
    assert_eq!(end.unwrap_err().code(), code::PERMISSION_DENIED);
    let _ = std::fs::remove_dir_all(&dir);
}
