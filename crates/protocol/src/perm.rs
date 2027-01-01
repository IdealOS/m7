//! Permissions: what each app may do, kept by `permd`.
//!
//! Apps start with nothing. A grant gives one app either access to documents
//! (read, write or create documents of one type, optionally only those matching a
//! filter in the database's query language) or a capability such as network
//! access:
//!
//! ```json
//! {"app": "org.moxon-os.mail", "type": "Email", "access": ["read", "write"]}
//! {"app": "com.example.frame", "type": "Image", "access": ["read"], "filter": {"album": "Family"}}
//! {"app": "org.moxon-os.browser", "capability": "network"}
//! ```
//!
//! Besides its grants, an app may always read and write the documents it created.
//!
//! permd claims `perm`. Whenever the grants change (and when it starts) it
//! publishes all of them on [`GRANTS_TOPIC`], so the services that enforce them
//! (the broker, `db`, session) decide locally from the latest table instead of
//! asking for every message. Until a service has seen a table it treats apps as
//! having no grants.
//!
//! An app asks for more with `request`, which shows the user a prompt drawn by
//! the compositor in a layer apps can't cover. System services and tools, and apps
//! holding the `permissions` capability (Settings), list, grant and revoke
//! directly. Every grant, revocation and answer to a prompt goes into an audit log.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The name permd claims.
pub const SERVICE: &str = "perm";

/// Where permd publishes every grant ([`GrantsResult`]) whenever they change.
pub const GRANTS_TOPIC: &str = "perm.grants";

/// permd's methods.
///
/// | method    | params            | result           | who |
/// |-----------|-------------------|------------------|-----|
/// | `grants`  | [`GrantsParams`]  | [`GrantsResult`] | anyone; an app sees only its own, unless it holds `inspect_data` |
/// | `request` | [`RequestParams`] | [`RequestResult`] | apps: prompts the user |
/// | `grant`   | [`GrantParams`]   | [`GrantsResult`] (the new grants) | managers |
/// | `revoke`  | [`RevokeParams`]  | [`RevokeResult`] | managers |
/// | `audit`   | [`AuditParams`]   | [`AuditResult`]  | managers |
///
/// Managers are system services, tools, and apps with the `permissions`
/// capability.
pub mod method {
    pub const GRANTS: &str = "grants";
    pub const REQUEST: &str = "request";
    pub const GRANT: &str = "grant";
    pub const REVOKE: &str = "revoke";
    pub const AUDIT: &str = "audit";
}

/// The capabilities a grant can give, besides `service:NAME`.
pub mod capability {
    /// Network access beyond loopback. Takes effect when the app next starts.
    pub const NETWORK: &str = "network";
    /// Reading the clipboard with `get_clipboard`. (Pasting into a text widget
    /// needs nothing: the compositor does it for the user.)
    pub const CLIPBOARD: &str = "clipboard";
    /// Managing other apps' grants: Settings.
    pub const PERMISSIONS: &str = "permissions";
    /// Seeing how much the database holds, and listing and taking restore
    /// points:
    /// Settings.
    pub const STORAGE: &str = "storage";
    /// Seeing what's in every app's windows, and changing how it looks while it
    /// runs, and reading the source it was installed with, with the compositor's
    /// `inspect_*` methods: the Inspector.
    pub const INSPECT: &str = "inspect";
    /// Reading what other apps print (session's `logs`): the Inspector. Apps
    /// print whatever they like, tokens included, so it's kept apart from
    /// `inspect`.
    pub const INSPECT_LOGS: &str = "inspect_logs";
    /// Reading the database as any app sees it (`view_as`), and seeing any
    /// app's grants: the Inspector. It reads every document an app may, which
    /// for an app that reads every type is every document.
    pub const INSPECT_DATA: &str = "inspect_data";
    /// Following any app's bus traffic (the broker's `tap_app`): the Inspector.
    /// It sees what the app sends and gets, document contents and other
    /// services' answers included (bodies cut short; `secrets` traffic left out).
    pub const INSPECT_BUS: &str = "inspect_bus";
    /// Turning screen sharing on and off, and seeing who watches, with the
    /// compositor's `share_*` methods: Settings. Each viewer still needs the user's
    /// say-so.
    pub const SHARE: &str = "share";
    /// Turning signing in over SSH on and off, with netd's `ssh_*` methods:
    /// Settings. Whoever has the password it gives controls the whole device.
    pub const REMOTE_LOGIN: &str = "remote_login";
    /// Seeing and cancelling every app's print jobs: Settings.
    pub const PRINTERS: &str = "printers";
    /// Seeing every app's wakeups (schedd's `list` with `all`): the Activity
    /// Monitor. It sees each one's key, app and time, not its note.
    pub const WAKEUPS: &str = "wakeups";
    /// Seeing every change any app or service made to any document, deleted ones
    /// too, and undoing it: the History app.
    pub const HISTORY: &str = "history";
    /// Recording from the microphone with audiod's `record` (which also takes
    /// `service:audio` to reach).
    pub const MICROPHONE: &str = "microphone";
    /// `service:NAME`: sending requests to the system service `NAME`. Apps may
    /// always use `db`, `compositor`, `perm` and `secrets`, which check requests
    /// themselves.
    pub const SERVICE_PREFIX: &str = "service:";
}

/// The `type` of a data rule covering documents of every type (a document browser).
pub const ALL_TYPES: &str = "*";

/// Services every app may send requests to; each checks what it's asked.
pub const OPEN_SERVICES: &[&str] = &["db", "compositor", "perm", "secrets"];

/// What a data grant allows on the documents it covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Access {
    /// Query, get, search and watch them, read their history and blobs.
    Read,
    /// Update, splice and delete them (and read them). A changed document must
    /// still be covered by the grant.
    Write,
    /// Create documents of the type; each must be covered by the grant's filter.
    Create,
}

/// What a grant gives.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum Rule {
    Data(DataRule),
    Capability(CapabilityRule),
}

/// Access to documents of one type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DataRule {
    #[serde(rename = "type")]
    pub doc_type: String,
    pub access: Vec<Access>,
    /// Only documents matching this filter (the database's query language).
    /// Empty covers every document of the type.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub filter: Map<String, Value>,
}

/// A capability: `network`, `clipboard`, `permissions` or `service:NAME`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CapabilityRule {
    pub capability: String,
}

impl DataRule {
    /// The document's id, if the filter is just one `$id`: what session grants
    /// for a document opened in an app.
    pub fn one_document(&self) -> Option<&str> {
        if self.filter.len() == 1 { self.filter.get("$id")?.as_str() } else { None }
    }
}

impl Rule {
    pub fn data(doc_type: &str, access: &[Access]) -> Rule {
        Rule::Data(DataRule { doc_type: doc_type.into(), access: access.to_vec(), filter: Map::new() })
    }

    pub fn capability(name: &str) -> Rule {
        Rule::Capability(CapabilityRule { capability: name.into() })
    }

    /// Why this rule can't be granted, if it can't. (A data rule's filter is
    /// checked by whoever compiles it.)
    pub fn problem(&self) -> Option<String> {
        match self {
            Rule::Data(d) if d.doc_type != ALL_TYPES && !crate::db::valid_type(&d.doc_type) => {
                Some(format!("not a document type: {:?}", d.doc_type))
            }
            Rule::Data(d) if d.access.is_empty() => Some("a data rule needs at least one access".into()),
            Rule::Data(_) => None,
            Rule::Capability(c) => {
                let known = [
                    capability::NETWORK,
                    capability::CLIPBOARD,
                    capability::PERMISSIONS,
                    capability::STORAGE,
                    capability::INSPECT,
                    capability::INSPECT_LOGS,
                    capability::INSPECT_DATA,
                    capability::INSPECT_BUS,
                    capability::SHARE,
                    capability::REMOTE_LOGIN,
                    capability::PRINTERS,
                    capability::WAKEUPS,
                    capability::HISTORY,
                    capability::MICROPHONE,
                ];
                let service = c
                    .capability
                    .strip_prefix(capability::SERVICE_PREFIX)
                    .is_some_and(|s| crate::bus::valid_name(s) && !s.starts_with("bus"));
                (!known.contains(&c.capability.as_str()) && !service)
                    .then(|| format!("unknown capability {:?}", c.capability))
            }
        }
    }

    /// The rule in words, for prompts and Settings: "read and change your Note
    /// documents".
    pub fn describe(&self) -> String {
        match self {
            Rule::Capability(c) => match c.capability.as_str() {
                capability::NETWORK => "use the network".into(),
                capability::CLIPBOARD => "read what you copy".into(),
                capability::PERMISSIONS => "change what other apps may do".into(),
                capability::STORAGE => "see how much is stored, and make backups".into(),
                capability::INSPECT => {
                    "see and change what's in every app's windows, and read its code".into()
                }
                capability::INSPECT_LOGS => "read what every app prints to its logs".into(),
                capability::INSPECT_DATA => "read every app's documents, as each app sees them".into(),
                capability::INSPECT_BUS => "see the messages every app sends and gets".into(),
                capability::SHARE => "share your screen with other computers".into(),
                capability::REMOTE_LOGIN => "let people sign in to this device over SSH".into(),
                capability::PRINTERS => "see and cancel what every app prints".into(),
                capability::WAKEUPS => "see when every app has asked to be woken".into(),
                capability::HISTORY => "see and undo every change made in any app".into(),
                capability::MICROPHONE => "listen with your microphone".into(),
                other => match other.strip_prefix(capability::SERVICE_PREFIX) {
                    // A shell is outside every sandbox: say what that means.
                    Some("pty") => "run commands with full access to this device".into(),
                    Some("net") => "change your network connections".into(),
                    Some("bluetooth") => "pair and connect Bluetooth devices".into(),
                    Some("print") => "see your printers, and ask to print on them".into(),
                    Some("remote") => "open and change files on servers you've added, over SSH".into(),
                    Some("computers") => {
                        "choose which computers may control this one, or show their messages here".into()
                    }
                    Some("sched") => "wake itself up at times it sets, even when it isn't open".into(),
                    Some("spell") => "check your spelling, and see and change the words you've added".into(),
                    Some(s) if s.starts_with(crate::chat::SERVICE_PREFIX) => {
                        "sign in and out of your chat accounts, and see who is online in them".into()
                    }
                    Some(s) => format!("use the {s} service"),
                    None => format!("have {other:?}"),
                },
            },
            Rule::Data(d) => {
                let mut verbs = Vec::new();
                if d.access.contains(&Access::Read) || d.access.contains(&Access::Write) {
                    verbs.push("read");
                }
                if d.access.contains(&Access::Write) {
                    verbs.push("change");
                }
                if d.access.contains(&Access::Create) {
                    verbs.push("add");
                }
                let verbs = match verbs.as_slice() {
                    [one] => one.to_string(),
                    [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
                    [] => "touch".into(),
                };
                let which = if d.filter.is_empty() {
                    String::new()
                } else {
                    format!(" matching {}", serde_json::to_string(&d.filter).unwrap_or_default())
                };
                if d.doc_type == ALL_TYPES {
                    format!("{verbs} all your documents{which}")
                } else {
                    format!("{verbs} your {} documents{which}", d.doc_type)
                }
            }
        }
    }
}

/// One grant.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Grant {
    pub id: i64,
    pub app: String,
    #[serde(flatten)]
    pub rule: Rule,
    /// When, in milliseconds since the Unix epoch. For a document opened in the
    /// app, when it was last opened.
    pub granted: i64,
    /// Who granted it: `user` (a prompt), or the service, tool or app that called
    /// `grant`.
    pub by: String,
}

/// Params of `grants`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GrantsParams {
    /// Only this app's grants. (An app gets only its own, unless it holds
    /// `inspect_data`.)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
}

/// Result of `grants` and `grant`, and the data published on [`GRANTS_TOPIC`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GrantsResult {
    pub grants: Vec<Grant>,
    /// Grows with every change (it survives restarts), so a follower that gets
    /// tables out of order keeps the newest.
    #[serde(default)]
    pub version: i64,
}

/// Params of `request`: what the app would like, and why, in its own words.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RequestParams {
    pub rules: Vec<Rule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Result of `request`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RequestResult {
    /// Whether the app now has everything it asked for (because the user allowed
    /// it, or it already had it).
    pub granted: bool,
}

/// Params of `grant`: give app `app` these rules, without asking the user.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GrantParams {
    pub app: String,
    pub rules: Vec<Rule>,
    /// Also take away what tools granted the app before and `rules` (which may
    /// then be empty) doesn't list: installing an app passes this, so an update
    /// replaces the permissions of the version before. What the user allowed, and
    /// the documents session opened in the app, stay.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replace: bool,
}

/// Params of `revoke`: the grants with these ids, and every grant of `app`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RevokeParams {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ids: Vec<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
}

/// Result of `revoke`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RevokeResult {
    /// How many grants were removed.
    pub revoked: u64,
}

/// Params of `audit`: the most recent entries.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AuditParams {
    /// At most this many (default 100).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// What happened, in an audit entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum AuditAction {
    /// A grant was made.
    Grant,
    /// A grant was removed.
    Revoke,
    /// The user turned down a request.
    Deny,
}

/// One entry in the audit log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AuditEntry {
    pub id: i64,
    /// When, in milliseconds since the Unix epoch.
    pub at: i64,
    pub app: String,
    pub action: AuditAction,
    pub rule: Rule,
    /// Who did it: `user`, or a service, tool or app.
    pub by: String,
}

/// Result of `audit`, newest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AuditResult {
    pub entries: Vec<AuditEntry>,
}

/// The grants of one app, as the enforcing services use them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AppGrants {
    pub data: Vec<DataRule>,
    pub capabilities: Vec<String>,
}

impl AppGrants {
    pub fn has(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|c| c == capability)
    }
}

/// A grant table split by app.
pub fn by_app(grants: &[Grant]) -> std::collections::HashMap<String, AppGrants> {
    let mut apps: std::collections::HashMap<String, AppGrants> = std::collections::HashMap::new();
    for g in grants {
        let entry = apps.entry(g.app.clone()).or_default();
        match &g.rule {
            Rule::Data(d) => entry.data.push(d.clone()),
            Rule::Capability(c) => entry.capabilities.push(c.capability.clone()),
        }
    }
    apps
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn grants_parse_as_the_plan_writes_them() {
        let g: Grant = serde_json::from_value(json!({
            "id": 1, "app": "com.example.frame", "type": "Image", "access": ["read"],
            "filter": {"album": "Family"}, "granted": 5, "by": "user"
        }))
        .unwrap();
        let Rule::Data(d) = &g.rule else { panic!("{g:?}") };
        assert_eq!((d.doc_type.as_str(), d.access.as_slice()), ("Image", &[Access::Read][..]));
        assert_eq!(d.filter["album"], "Family");
        let c: Grant = serde_json::from_value(json!({
            "id": 2, "app": "org.moxon-os.browser", "capability": "network", "granted": 5, "by": "osctl"
        }))
        .unwrap();
        assert_eq!(c.rule, Rule::capability("network"));
        // And back.
        assert_eq!(serde_json::to_value(&c).unwrap()["capability"], "network");
    }

    #[test]
    fn rules_are_checked_and_described() {
        assert_eq!(Rule::data("Note", &[Access::Read]).problem(), None);
        assert!(Rule::data("Note", &[]).problem().is_some());
        assert!(Rule::data("not a type", &[Access::Read]).problem().is_some());
        assert_eq!(Rule::capability("network").problem(), None);
        assert_eq!(Rule::capability("service:net").problem(), None);
        assert!(Rule::capability("service:bus").problem().is_some(), "the broker isn't a service");
        assert!(Rule::capability("root").problem().is_some());
        assert_eq!(
            Rule::data("Note", &[Access::Write, Access::Create]).describe(),
            "read, change and add your Note documents"
        );
        assert_eq!(Rule::data("Image", &[Access::Read]).describe(), "read your Image documents");
        assert_eq!(Rule::capability("network").describe(), "use the network");
        assert_eq!(Rule::data("*", &[Access::Read]).problem(), None);
        assert_eq!(Rule::data("*", &[Access::Read]).describe(), "read all your documents");
        assert_eq!(
            Rule::capability("service:pty").describe(),
            "run commands with full access to this device"
        );
    }
}
