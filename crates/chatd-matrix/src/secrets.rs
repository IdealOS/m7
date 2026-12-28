//! Where sign-ins are kept: `secretsd`, which gives each service only its own.

use bus_client::{CallError, Client};
use protocol::secrets::{SERVICE, method};
use serde_json::{Value, json};

/// What secretsd says of a name it doesn't have.
const NOT_FOUND: &str = "not_found";

pub struct Secrets(pub Client);

impl Secrets {
    async fn ask(&self, method: &str, params: Value) -> Result<Value, CallError> {
        self.0.request(SERVICE, method, params).await
    }

    pub async fn list(&self) -> Result<Vec<String>, String> {
        let v = self.ask(method::LIST, json!({})).await.map_err(|e| e.to_string())?;
        serde_json::from_value(v["names"].clone()).map_err(|e| e.to_string())
    }

    pub async fn get(&self, name: &str) -> Result<Option<String>, String> {
        match self.ask(method::GET, json!({"name": name})).await {
            Ok(v) => Ok(v["value"].as_str().map(str::to_owned)),
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    pub async fn put(&self, name: &str, value: &str) -> Result<(), String> {
        let p = json!({"name": name, "value": value});
        self.ask(method::PUT, p).await.map(|_| ()).map_err(|e| e.to_string())
    }

    pub async fn delete(&self, name: &str) -> Result<(), String> {
        match self.ask(method::DELETE, json!({"name": name})).await {
            Err(e) if e.code() != NOT_FOUND => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}
