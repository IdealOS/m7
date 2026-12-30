//! spelld on a real broker, with a real database for the person's words.

use std::time::Duration;

use bus_client::{CallError, Client};
use protocol::spell::{SERVICE, WORD_TYPE};
use serde_json::{Value, json};
use tokio::net::UnixListener;

async fn ask(c: &Client, method: &str, params: Value) -> Value {
    c.request(SERVICE, method, params).await.unwrap_or_else(|e| panic!("{method}: {e}"))
}

async fn refused(c: &Client, method: &str, params: Value) -> String {
    match c.request(SERVICE, method, params).await {
        Err(CallError::Bus(e)) => e.code,
        other => panic!("{method} should be refused: {other:?}"),
    }
}

/// Wait for the words to be `want`: changes made elsewhere arrive a moment later.
async fn words_become(c: &Client, want: Value) {
    for _ in 0..250 {
        if ask(c, "words", json!({})).await["words"] == want {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the words never became {want}");
}

#[test]
fn checks_suggests_and_learns() {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    tokio::task::LocalSet::new().block_on(&rt, async {
        let dir = std::env::temp_dir().join(format!("spelld-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("dictionaries")).unwrap();
        std::fs::write(dir.join("dictionaries/xx.aff"), "SET UTF-8\nSFX A Y many\n").unwrap();
        std::fs::write(dir.join("dictionaries/xx.dic"), "1\nword\n").unwrap();
        let socket = dir.join("bus.sock");
        tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
        let claim = async |name: &str| {
            let c = Client::connect(&socket).await.unwrap();
            c.claim(name).await.unwrap();
            c
        };
        let db_path = dir.join("db.sqlite");
        let store = db::Store::open(&db_path).unwrap();
        tokio::spawn(dbd::serve(claim("db").await, store, dbd::Config::beside(&db_path)));
        // Dictionaries are let go at once, so each request reads its own again.
        let config = spelld::Config {
            keep: Duration::from_millis(1),
            ..spelld::Config::new(dir.join("dictionaries"))
        };
        tokio::task::spawn_local(spelld::serve(claim(SERVICE).await, config));

        let c = Client::connect(&socket).await.unwrap();
        assert_eq!(ask(&c, "languages", json!({})).await, json!({"languages": ["en-US", "xx"]}));

        let check = async |text: &str| {
            ask(&c, "check", json!({"language": "en", "texts": ["All good.", text]})).await["misspellings"]
                .clone()
        };
        assert_eq!(
            check("Mr Quennable beleives it").await,
            json!([[], [{"start": 3, "end": 12}, {"start": 13, "end": 21}]])
        );
        let found = ask(&c, "suggest", json!({"language": "en-US", "word": "beleives"})).await;
        assert!(found["suggestions"].as_array().unwrap().contains(&json!("believes")), "{found}");

        // A learned word is right straight away, and kept once, as a document.
        for _ in 0..2 {
            ask(&c, "learn", json!({"word": " Quennable "})).await;
        }
        assert_eq!(check("Mr Quennable\u{2019}s tea").await, json!([[], []]));
        let docs = c.request("db", "query", json!({"type": WORD_TYPE})).await.unwrap();
        assert_eq!(docs["docs"].as_array().unwrap().len(), 1);
        assert_eq!(docs["docs"][0]["data"], json!({"word": "Quennable"}));

        // One added or deleted elsewhere (an undo, another device) is noticed.
        let new = json!({"type": WORD_TYPE, "data": {"word": "blorft"}});
        let made = c.request("db", "create", new).await.unwrap();
        words_become(&c, json!(["Quennable", "blorft"])).await;
        c.request("db", "delete", json!({"id": made["id"]})).await.unwrap();
        words_become(&c, json!(["Quennable"])).await;
        ask(&c, "forget", json!({"word": "Quennable"})).await;
        words_become(&c, json!([])).await;
        assert_eq!(check("Quennable").await, json!([[], [{"start": 0, "end": 9}]]));

        let licence = ask(&c, "licence", json!({"language": "en-US"})).await;
        assert!(
            licence["text"]
                .as_str()
                .unwrap()
                .contains("Permission to use, copy, modify, distribute and sell")
        );

        // What it can't do, it says, and goes on.
        assert_eq!(refused(&c, "check", json!({"language": "de", "texts": ["Hallo"]})).await, "no_language");
        assert_eq!(refused(&c, "check", json!({"language": "xx", "texts": ["word"]})).await, "internal");
        for word in ["two words", "", "42", &"x".repeat(101)] {
            assert_eq!(refused(&c, "learn", json!({"word": word})).await, "bad_request", "{word:?}");
        }
        let long = "word ".repeat(300_000);
        assert_eq!(refused(&c, "check", json!({"language": "en", "texts": [long]})).await, "bad_request");
        assert_eq!(refused(&c, "define", json!({"word": "tea"})).await, "bad_request");
        assert_eq!(check("still here").await, json!([[], []]));
        std::fs::remove_dir_all(&dir).unwrap();
    });
}
