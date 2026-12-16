//! passwordsd on a real broker: the broker keeps out apps without the grant, and
//! passwordsd keeps out everyone but the Passwords app, Web and the prompt.

use busd::testing::TestBus;
use serde_json::json;

#[tokio::test]
async fn the_vault_on_a_bus() {
    let dir = std::env::temp_dir().join(format!("passwordsd-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::policy::Grants::new())).await;
    let svc = bus.system().await;
    svc.claim("passwords").await.unwrap();
    let vault = passwordsd::Vault::open(&dir.join("vault.db"), passwordsd::Kdf::TEST).unwrap();
    tokio::spawn(passwordsd::serve(svc, passwordsd::Service::new(vault)));

    // A tool stands in for the compositor's prompt.
    let tool = bus.system().await;
    assert_eq!(
        tool.request("passwords", "status", json!({})).await.unwrap(),
        json!({"set_up": false, "locked": true, "can_reset": false})
    );
    tool.request("passwords", "setup", json!({"passphrase": "correct horse"})).await.unwrap();

    let web = bus.system().await;
    web.claim("web").await.unwrap();
    let id = web
        .request(
            "passwords",
            "put",
            json!({"origin": "https://bsky.app", "username": "josh", "password": "pw"}),
        )
        .await
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let found = web.request("passwords", "matches", json!({"origin": "https://bsky.app"})).await.unwrap();
    assert_eq!(found["entries"][0]["id"], id.as_str());
    let e = web.request("passwords", "get", json!({"id": id, "origin": "https://bsky.app"})).await.unwrap();
    assert_eq!(e["password"], "pw");

    // An app without the grant doesn't reach passwordsd at all.
    let other = bus.app("org.example.other").await;
    let e = other.request("passwords", "status", json!({})).await.unwrap_err();
    assert_eq!(e.code(), "permission_denied");

    tool.request("passwords", "lock", json!({})).await.unwrap();
    let e = web.request("passwords", "matches", json!({"origin": "https://bsky.app"})).await.unwrap_err();
    assert_eq!(e.code(), "locked");
    let e = tool.request("passwords", "unlock", json!({"passphrase": "wrong horse"})).await.unwrap_err();
    assert_eq!(e.code(), "wrong_passphrase");
    tool.request("passwords", "unlock", json!({"passphrase": "correct horse"})).await.unwrap();
    assert_eq!(tool.request("passwords", "list", json!({})).await.unwrap()["entries"][0]["username"], "josh");
    let _ = std::fs::remove_dir_all(&dir);
}
