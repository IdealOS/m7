//! Wire types shared by every service and app.
//!
//! These mirror the "Key interfaces" section of `docs/implementation-plan.md`.
//! With the `schema` feature they derive `JsonSchema`; `crates/protocol-schema`
//! exports them to `schema.json`, and `sdk/src/protocol.ts` is generated from that
//! (`make protocol`). A test fails when either is out of date.

pub mod activity;
pub mod audio;
pub mod backup;
pub mod bluetooth;
pub mod broker;
pub mod build;
pub mod bus;
pub mod chat;
pub mod computers;
pub mod db;
pub mod dev;
pub mod feed;
pub mod google_oauth;
pub mod health;
pub mod import;
pub mod jellyfin;
pub mod keymap;
pub mod mail;
pub mod model;
pub mod net;
pub mod pad;
pub mod passwords;
pub mod pdf;
pub mod perm;
pub mod print;
pub mod progress;
pub mod pty;
pub mod remote;
pub mod scene;
pub mod sched;
pub mod secrets;
pub mod session;
pub mod sha256;
pub mod social;
pub mod speech;
pub mod surface;
pub mod synth;
pub mod sysmon;
pub mod unix;
pub mod video;
pub mod weather;
pub mod web;
pub mod weblite;
pub mod zim;

pub use bus::{BROKER, BusError, Message, Sender};

/// The schemes, besides the web's, a first-party HTML page's own links may use
/// (simplehtml's `Limits::link_schemes`): a document (`doc:<id>`, the Editor's
/// Markdown preview), an app (`app:terminal`) and a Settings section
/// (`settings:bluetooth`), which the app showing the page acts on.
pub const HTML_LINK_SCHEMES: [&str; 3] = ["app:", "settings:", "doc:"];

/// The same for a first-party page's own pictures: blobs by their SHA-256
/// (`blob:<hash>`, the Editor's), found among its images as relative ones are.
pub const HTML_IMAGE_SCHEMES: [&str; 1] = ["blob:"];
pub use scene::{
    ClipFile, ClipImage, Clipboard, Commit, NodeId, NodeKind, OpenWindowParams, Props, SceneOp, WindowEvent,
};
