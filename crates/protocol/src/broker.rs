//! The broker's own methods: requests sent `to` [`BROKER`](crate::bus::BROKER),
//! which `busd` answers itself, and the trace it publishes on
//! [`TAP_TOPIC`](crate::bus::TAP_TOPIC).
//!
//! | method    | params          | result          | who may call       |
//! |-----------|-----------------|-----------------|--------------------|
//! | `hello`   | none            | [`HelloResult`] | anyone             |
//! | `claim`   | [`NameParams`]  | null            | system connections |
//! | `release` | [`NameParams`]  | null            | anyone (own names) |
//! | `list`    | none            | [`ListResult`]  | anyone             |
//! | `adopt`   | [`AdoptParams`] | [`AdoptResult`] | session only       |
//! | `tap_app` | [`TapAppParams`] | a [`TapAppEvent`] per part | system connections, apps holding `inspect_bus` |
//!
//! `tap_app` is a streamed request: each part is one message one of the app's
//! connections sent, or one the broker delivered to it. It never ends by
//! itself; the tapper cancels it, and the broker ends it with
//! `permission_denied` if the tapper loses `inspect_bus`. Only apps can be
//! tapped, not system services. Bodies are cut to [`TAP_BODY_BYTES`], and
//! traffic with the services in [`REDACTED_SERVICES`] carries no body at all.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::bus::{Message, Sender};

/// Method names.
pub mod method {
    pub const HELLO: &str = "hello";
    pub const CLAIM: &str = "claim";
    pub const RELEASE: &str = "release";
    pub const LIST: &str = "list";
    pub const ADOPT: &str = "adopt";
    pub const TAP_APP: &str = "tap_app";
    /// A client says which version of the protocols it speaks
    /// ([`super::SpeaksParams`]). One that doesn't say is taken to be current.
    pub const SPEAKS: &str = "speaks";
}

/// How much of a message's body (params, result, data, as JSON) a `tap_app`
/// part carries. Small, so a busy app can't flood its tapper off the bus.
pub const TAP_BODY_BYTES: usize = 2048;

/// Services whose traffic `tap_app` shows without bodies: method, sizes and
/// outcome only.
pub const REDACTED_SERVICES: &[&str] = &["secrets"];

/// Most `tap_app` streams open on the whole bus at once.
pub const MAX_TAPS: usize = 16;

/// Result of `hello`: who the broker says this connection is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HelloResult {
    /// This connection's number.
    pub conn: u64,
    /// How the broker stamps this connection's messages.
    pub sender: Sender,
}

/// Params of `claim` and `release`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct NameParams {
    /// A service name: lowercase letters, digits, `-` and `.`.
    pub name: String,
    /// For `claim`: the oldest version of the protocols ([`crate::VERSION`]) this
    /// service still serves. Requests from a client that said it speaks an older
    /// one are refused by the broker. Left out, every client is served.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oldest: Option<u32>,
}

/// Params of `speaks`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SpeaksParams {
    /// The version of the protocols ([`crate::VERSION`]) the client was built
    /// against.
    pub protocol: u32,
}

/// Result of `list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListResult {
    /// Each claimed service name and the connection that holds it.
    pub services: BTreeMap<String, u64>,
    /// How many connections the broker has.
    pub connections: u64,
}

/// Params of `adopt`, with which session hands the broker one end of a socket
/// pair (the request's one descriptor) and says what the connection is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum AdoptParams {
    App(AdoptApp),
    System(AdoptSystem),
}

/// An app's connection: its messages are stamped with this reverse-DNS app id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct AdoptApp {
    pub app: String,
}

/// A system service's connection: it may claim names and tap the bus.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct AdoptSystem {
    pub trust: SystemTrust,
}

impl AdoptParams {
    pub fn app(id: impl Into<String>) -> AdoptParams {
        AdoptParams::App(AdoptApp { app: id.into() })
    }

    pub fn system() -> AdoptParams {
        AdoptParams::System(AdoptSystem { trust: SystemTrust::System })
    }
}

/// The one trust level `adopt` names explicitly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum SystemTrust {
    System,
}

/// Result of `adopt`: the new connection's number.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AdoptResult {
    pub conn: u64,
}

/// The data of each publish on the tap topic: one message the broker received.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TapEvent {
    /// The connection the message came from.
    pub conn: u64,
    /// How the broker stamped it.
    pub sender: Sender,
    /// The message as the connection sent it (before the broker rewrote its id).
    pub msg: Message,
    /// For a request the broker forwards: the id the service sees and answers
    /// with, to match the request to its response in the trace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bus_id: Option<u64>,
}

/// Params of `tap_app`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TapAppParams {
    /// The app to follow: every connection with this app id, now or later.
    pub app: String,
}

/// Which way a tapped message went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum TapDir {
    /// The app sent it.
    Out,
    /// The broker delivered it to the app.
    In,
}

/// One part of a `tap_app` stream: one message, summarized.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TapAppEvent {
    pub dir: TapDir,
    /// The app's connection it went through.
    pub conn: u64,
    /// The message's kind: request, response, stream, cancel, publish,
    /// subscribe or unsubscribe.
    pub kind: String,
    /// Who's at the other end: a service name, an app id, `conn:N`, or `bus`
    /// for the broker itself.
    pub peer: String,
    /// The app's own id for the request (or subscription) it belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    /// A streamed request.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stream: bool,
    /// A response's outcome.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<crate::bus::BusError>,
    /// Descriptors that went with it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fds: u32,
    /// The whole body's size as JSON.
    pub bytes: u64,
    /// The body as JSON, cut to [`TAP_BODY_BYTES`]; none when it was null or
    /// redacted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// The body was cut.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// Traffic with one of the [`REDACTED_SERVICES`]: no body.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub redacted: bool,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn adopt_params_are_one_shape_or_the_other() {
        let app: AdoptParams = serde_json::from_value(json!({"app": "org.example.notes"})).unwrap();
        assert_eq!(app, AdoptParams::app("org.example.notes"));
        let system: AdoptParams = serde_json::from_value(json!({"trust": "system"})).unwrap();
        assert_eq!(system, AdoptParams::system());
        for bad in
            [json!({"app": "a.b", "trust": "system"}), json!({"trust": "root"}), json!({}), json!(null)]
        {
            assert!(serde_json::from_value::<AdoptParams>(bad.clone()).is_err(), "{bad}");
        }
        assert_eq!(serde_json::to_value(&system).unwrap(), json!({"trust": "system"}));
    }

    #[test]
    fn tap_events_leave_out_a_missing_bus_id() {
        let event =
            TapEvent { conn: 3, sender: Sender::Conn(3), msg: Message::Cancel { id: 1 }, bus_id: None };
        let v = serde_json::to_value(&event).unwrap();
        assert_eq!(v, json!({"conn": 3, "sender": {"conn": 3}, "msg": {"kind": "cancel", "id": 1}}));
        assert_eq!(serde_json::from_value::<TapEvent>(v).unwrap(), event);
    }

    #[test]
    fn tap_app_events_leave_out_what_they_lack() {
        let event = TapAppEvent {
            dir: TapDir::Out,
            conn: 4,
            kind: "request".into(),
            peer: "db".into(),
            id: Some(2),
            method: Some("query".into()),
            topic: None,
            stream: false,
            ok: None,
            error: None,
            fds: 0,
            bytes: 2,
            body: Some("{}".into()),
            truncated: false,
            redacted: false,
        };
        let v = serde_json::to_value(&event).unwrap();
        let want = json!({"dir": "out", "conn": 4, "kind": "request", "peer": "db", "id": 2, "method": "query", "bytes": 2, "body": "{}"});
        assert_eq!(v, want);
        assert_eq!(serde_json::from_value::<TapAppEvent>(v).unwrap(), event);
    }
}
