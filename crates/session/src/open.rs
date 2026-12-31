//! Opening documents in apps: session's `open` and `opens`.
//!
//! `open {doc}` takes three requests, each sent when the one before it answers:
//!
//! 1. db `get`, as the caller when it's an app, so an app opens only a document
//!    it can read itself. The answer gives the document's type.
//! 2. db `query` of the installed apps (`App` documents), to find the one whose
//!    manifest `opens` that type. If several do, the one `open` names (`app`)
//!    wins, or else the first by app id.
//! 3. perm `grant`, giving that app read access to that one document (a data
//!    rule filtered by `$id`). permd skips a grant the app holds already.
//!
//! The document then goes to the app: on its `opens` stream if it's listening,
//! or else it waits (at most [`MAX_WAITING_OPENS`]) and the app is started if it
//! isn't running. Nothing here touches the bus: [`Opens`] says what to do as a
//! list of [`Do`]s, which the main loop carries out.
//!
//! `open_url {url}` takes one request, db `query` of the installed apps, to
//! find the one whose manifest lists the address's scheme in `schemes` (the one
//! `app` names, if it does, or else the first by app id). The
//! address then goes to that app the same way, with no grant: an address is
//! not a document.

use std::collections::{HashMap, VecDeque};

use protocol::bus::{BusError, Sender, code};
use protocol::db::{self, Doc, DocsResult};
use protocol::perm;
use protocol::session::{
    MAX_AT, MAX_URL, MAX_WAITING_OPENS, OpenInAppParams, OpenUrlParams, OpenedDoc, OpenedIn,
};
use serde_json::{Value, json};

/// Something the main loop should do for [`Opens`].
#[derive(Debug, PartialEq)]
pub enum Do {
    /// Send this request, then tell [`Opens::sent`] its id (or
    /// [`Opens::failed`] why it couldn't be sent), with `job`.
    Call { job: u64, to: &'static str, method: &'static str, params: Value },
    /// Answer request `id`.
    Respond { id: u64, result: Result<Value, BusError> },
    /// Send a part of streamed request `id`.
    Part { id: u64, data: Value },
    /// Start this app, unless it's running.
    Launch(String),
}

/// Where an `open` has got to: what its outstanding request is for.
#[derive(Debug)]
enum Stage {
    Reading,
    FindingApp {
        doc_type: String,
        /// The app asked for, if any.
        wanted: Option<String>,
    },
    Granting {
        app: String,
        doc_type: String,
    },
    /// `open_url`: finding the app for the address's scheme.
    FindingUrlApp {
        url: String,
        scheme: String,
        /// The app asked for, if any.
        wanted: Option<String>,
    },
}

#[derive(Debug)]
struct Job {
    /// The `open` request, to answer.
    request: u64,
    doc: String,
    /// Where in it to go, if asked.
    at: Option<String>,
    /// The app to open it in, if asked.
    app: Option<String>,
    stage: Stage,
}

/// The `open`s in progress, the apps listening for documents, and the
/// documents waiting for apps that aren't.
#[derive(Debug, Default)]
pub struct Opens {
    next_job: u64,
    jobs: HashMap<u64, Job>,
    /// Which job each request session sent is for.
    calls: HashMap<u64, u64>,
    /// Each listening app's `opens` request.
    listeners: HashMap<String, u64>,
    waiting: HashMap<String, VecDeque<OpenedDoc>>,
}

/// The longest document id taken (db's are 36-character UUIDs).
const MAX_ID: usize = 128;

fn refuse(id: u64, code: &str, message: impl Into<String>) -> Vec<Do> {
    vec![Do::Respond { id, result: Err(BusError { code: code.into(), message: message.into() }) }]
}

impl Opens {
    /// `open` request `id` from `from`.
    pub fn open(&mut self, id: u64, from: Option<&Sender>, params: Value) -> Vec<Do> {
        let Ok(OpenInAppParams { doc, at, app }) = serde_json::from_value::<OpenInAppParams>(params) else {
            return refuse(id, code::BAD_REQUEST, "open takes {\"doc\": \"<document id>\"}");
        };
        if doc.is_empty() || doc.len() > MAX_ID {
            return refuse(id, code::BAD_REQUEST, "not a document id");
        }
        if at.as_ref().is_some_and(|a| a.len() > MAX_AT || a.chars().any(char::is_control)) {
            return refuse(id, code::BAD_REQUEST, format!("`at` is at most {MAX_AT} bytes of text"));
        }
        if app.as_deref().is_some_and(|a| !protocol::bus::valid_app_id(a)) {
            return refuse(id, code::BAD_REQUEST, "`app` is an app's id");
        }
        let caller = match from {
            Some(Sender::App { app, .. }) => Some(app.clone()),
            Some(Sender::Service(_) | Sender::Conn(_)) => None,
            None => return refuse(id, code::PERMISSION_DENIED, "open needs a sender"),
        };
        let mut params = json!({"id": doc});
        if let Some(app) = &caller {
            params["as"] = json!(app);
        }
        let job = self.next_job;
        self.next_job += 1;
        self.jobs.insert(job, Job { request: id, doc, at, app, stage: Stage::Reading });
        vec![Do::Call { job, to: db::SERVICE, method: db::method::GET, params }]
    }

    /// `open_url` request `id` from `from`.
    pub fn open_url(&mut self, id: u64, from: Option<&Sender>, params: Value) -> Vec<Do> {
        let Ok(OpenUrlParams { url, app }) = serde_json::from_value::<OpenUrlParams>(params) else {
            return refuse(id, code::BAD_REQUEST, "open_url takes {\"url\": \"https://...\"}");
        };
        if from.is_none() {
            return refuse(id, code::PERMISSION_DENIED, "open_url needs a sender");
        }
        let Some(scheme) = openable_scheme(&url) else {
            return refuse(
                id,
                code::BAD_REQUEST,
                "only https:, http:, mailto: and settings: addresses can be opened",
            );
        };
        if app.as_deref().is_some_and(|a| !protocol::bus::valid_app_id(a)) {
            return refuse(id, code::BAD_REQUEST, "`app` is an app's id");
        }
        let job = self.next_job;
        self.next_job += 1;
        self.jobs.insert(
            job,
            Job {
                request: id,
                doc: String::new(),
                at: None,
                app: None,
                stage: Stage::FindingUrlApp { url: url.trim().to_string(), scheme, wanted: app },
            },
        );
        vec![Do::Call {
            job,
            to: db::SERVICE,
            method: db::method::QUERY,
            params: json!({"type": "App", "limit": 1000}),
        }]
    }

    /// Request `call` was sent for `job`.
    pub fn sent(&mut self, call: u64, job: u64) {
        self.calls.insert(call, job);
    }

    /// The request for `job` couldn't be sent.
    pub fn failed(&mut self, job: u64, why: String) -> Vec<Do> {
        match self.jobs.remove(&job) {
            Some(j) => refuse(j.request, "unavailable", why),
            None => Vec::new(),
        }
    }

    /// The answer to request `call`.
    pub fn reply(&mut self, call: u64, result: Result<Value, BusError>) -> Vec<Do> {
        let Some(job_id) = self.calls.remove(&call) else { return Vec::new() };
        let Some(mut job) = self.jobs.remove(&job_id) else { return Vec::new() };
        let value = match result {
            Ok(v) => v,
            Err(e) => {
                let e = match job.stage {
                    // db says not_found for a document the caller can't read too.
                    Stage::Reading => e,
                    Stage::FindingApp { .. } => {
                        BusError { message: format!("listing apps: {}", e.message), ..e }
                    }
                    Stage::Granting { .. } => BusError { message: format!("granting: {}", e.message), ..e },
                    Stage::FindingUrlApp { .. } => {
                        BusError { message: format!("listing apps: {}", e.message), ..e }
                    }
                };
                return vec![Do::Respond { id: job.request, result: Err(e) }];
            }
        };
        match job.stage {
            Stage::Reading => {
                let Ok(doc) = serde_json::from_value::<Doc>(value) else {
                    return refuse(job.request, "failed", "db's answer wasn't a document");
                };
                job.stage = Stage::FindingApp { doc_type: doc.doc_type, wanted: job.app.take() };
                let params = json!({"type": "App", "limit": 1000});
                self.jobs.insert(job_id, job);
                vec![Do::Call { job: job_id, to: db::SERVICE, method: db::method::QUERY, params }]
            }
            Stage::FindingApp { doc_type, wanted } => {
                let Ok(DocsResult { docs }) = serde_json::from_value::<DocsResult>(value) else {
                    return refuse(job.request, "failed", "db's answer wasn't a list of apps");
                };
                let app = match wanted {
                    Some(w) if apps_listing(&docs, "opens", &doc_type).any(|a| a == w) => w,
                    Some(w) => {
                        return refuse(
                            job.request,
                            "not_found",
                            format!("{w} doesn't open {doc_type} documents"),
                        );
                    }
                    None => match app_for(&docs, &doc_type) {
                        Some(app) => app,
                        None => {
                            return refuse(
                                job.request,
                                "not_found",
                                format!("no app opens {doc_type} documents"),
                            );
                        }
                    },
                };
                let rule = json!({"type": doc_type, "access": ["read"], "filter": {"$id": job.doc}});
                let params = json!({"app": app, "rules": [rule]});
                job.stage = Stage::Granting { app, doc_type };
                self.jobs.insert(job_id, job);
                vec![Do::Call { job: job_id, to: perm::SERVICE, method: perm::method::GRANT, params }]
            }
            Stage::Granting { app, doc_type } => {
                let mut todo =
                    self.deliver(&app, OpenedDoc { doc: job.doc, doc_type, url: None, at: job.at });
                let answer = serde_json::to_value(OpenedIn { app }).expect("serializes");
                todo.push(Do::Respond { id: job.request, result: Ok(answer) });
                todo
            }
            Stage::FindingUrlApp { url, scheme, wanted } => {
                let Ok(DocsResult { docs }) = serde_json::from_value::<DocsResult>(value) else {
                    return refuse(job.request, "failed", "db's answer wasn't a list of apps");
                };
                let app = match wanted {
                    Some(w) if apps_listing(&docs, "schemes", &scheme).any(|a| a == w) => w,
                    Some(w) => {
                        return refuse(
                            job.request,
                            "not_found",
                            format!("{w} doesn't open {scheme}: addresses"),
                        );
                    }
                    None => match app_listing(&docs, "schemes", &scheme) {
                        Some(app) => app,
                        None => {
                            return refuse(
                                job.request,
                                "not_found",
                                format!("no app opens {scheme}: addresses"),
                            );
                        }
                    },
                };
                let opened =
                    OpenedDoc { doc: String::new(), doc_type: String::new(), url: Some(url), at: None };
                let mut todo = self.deliver(&app, opened);
                let answer = serde_json::to_value(OpenedIn { app }).expect("serializes");
                todo.push(Do::Respond { id: job.request, result: Ok(answer) });
                todo
            }
        }
    }

    /// Give `doc` to `app`: on its stream, or to wait for it.
    fn deliver(&mut self, app: &str, doc: OpenedDoc) -> Vec<Do> {
        if let Some(&id) = self.listeners.get(app) {
            return vec![Do::Part { id, data: serde_json::to_value(doc).expect("serializes") }];
        }
        let queue = self.waiting.entry(app.to_owned()).or_default();
        if queue.len() >= MAX_WAITING_OPENS {
            queue.pop_front();
        }
        queue.push_back(doc);
        vec![Do::Launch(app.to_owned())]
    }

    /// `opens` request `id` from `from`: an app listening for documents. A
    /// second stream from the same app replaces the first, which ends.
    pub fn listen(&mut self, id: u64, from: Option<&Sender>, stream: bool) -> Vec<Do> {
        let Some(Sender::App { app, .. }) = from else {
            return refuse(id, code::PERMISSION_DENIED, "only apps hear of documents opened in them");
        };
        if !stream {
            return refuse(id, code::BAD_REQUEST, "opens is a streamed request");
        }
        let mut todo = Vec::new();
        if let Some(old) = self.listeners.insert(app.clone(), id) {
            todo.push(Do::Respond { id: old, result: Ok(Value::Null) });
        }
        for doc in self.waiting.remove(app).unwrap_or_default() {
            todo.push(Do::Part { id, data: serde_json::to_value(doc).expect("serializes") });
        }
        todo
    }

    /// Streamed request `id` was cancelled (or its app went away).
    pub fn cancelled(&mut self, id: u64) {
        self.listeners.retain(|_, &mut l| l != id);
    }
}

/// The installed app that opens documents of type `doc_type`: the first by id
/// of those whose manifest lists it in `opens`.
fn app_for(apps: &[Doc], doc_type: &str) -> Option<String> {
    app_listing(apps, "opens", doc_type)
}

/// `url`'s scheme if it can be opened: a web address (`https:` or `http:`,
/// with a host), a mail address (`mailto:`), or a Settings section (`settings:` and its name, as help
/// pages link to them). The app whose manifest lists the scheme hears of it.
fn openable_scheme(url: &str) -> Option<String> {
    let url = url.trim();
    if url.len() > MAX_URL || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let (scheme, rest) = url.split_once(':')?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme == "settings" {
        let ok = !rest.is_empty()
            && rest.len() <= 64
            && rest.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        return ok.then_some(scheme);
    }
    if scheme == "mailto" {
        return rest.contains('@').then_some(scheme);
    }
    let host = rest.strip_prefix("//")?.split(['/', '?', '#']).next().unwrap_or("");
    (matches!(scheme.as_str(), "https" | "http") && !host.is_empty()).then_some(scheme)
}

/// The first app by id whose manifest's list `key` holds `value`.
fn app_listing(apps: &[Doc], key: &str, value: &str) -> Option<String> {
    apps_listing(apps, key, value).min().map(str::to_owned)
}

/// The ids of the apps whose manifest's list `key` holds `value`.
fn apps_listing<'a>(apps: &'a [Doc], key: &'a str, value: &'a str) -> impl Iterator<Item = &'a str> {
    apps.iter()
        .filter(move |d| {
            d.data
                .get(key)
                .and_then(Value::as_array)
                .is_some_and(|types| types.iter().any(|t| t.as_str() == Some(value)))
        })
        .filter_map(|d| d.data.get("id").and_then(Value::as_str))
        .filter(|id| protocol::bus::valid_app_id(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str) -> Sender {
        Sender::App { app: id.into(), conn: 9 }
    }

    fn installed(apps: &[(&str, &[&str])]) -> Value {
        let docs: Vec<Value> = apps
            .iter()
            .map(|(id, opens)| {
                json!({"id": format!("app-{id}"), "type": "App", "created": 1, "updated": 1,
                       "data": {"id": id, "name": id, "opens": opens}})
            })
            .collect();
        json!({ "docs": docs })
    }

    fn doc(id: &str, doc_type: &str) -> Value {
        json!({"id": id, "type": doc_type, "created": 1, "updated": 1, "data": {}})
    }

    /// Answer each request the way `answers` says, in turn, until there are no
    /// more to send; return what was left to do, and the requests sent.
    fn run(
        opens: &mut Opens,
        mut todo: Vec<Do>,
        answers: &[Result<Value, BusError>],
    ) -> (Vec<Do>, Vec<Value>) {
        let mut sent = Vec::new();
        let mut answers = answers.iter();
        let mut call = 100;
        loop {
            let Some(i) = todo.iter().position(|d| matches!(d, Do::Call { .. })) else {
                return (todo, sent);
            };
            let Do::Call { job, to, method, params } = todo.remove(i) else { unreachable!() };
            sent.push(json!({"to": to, "method": method, "params": params}));
            call += 1;
            opens.sent(call, job);
            let answer = answers.next().expect("an answer for each request").clone();
            todo.extend(opens.reply(call, answer));
        }
    }

    #[test]
    fn an_app_opens_a_document_it_can_read_in_the_app_for_its_type() {
        let mut o = Opens::default();
        let start = o.open(1, Some(&app("org.moxon-os.files")), json!({"doc": "d1"}));
        let answers = [
            Ok(doc("d1", "Document")),
            Ok(installed(&[
                ("org.x.zed", &["Document"]),
                ("org.moxon-os.reader", &["Document"]),
                ("org.moxon-os.photos", &["Image"]),
            ])),
            Ok(json!({"grants": []})),
        ];
        let (todo, sent) = run(&mut o, start, &answers);
        assert_eq!(
            sent[0],
            json!({"to": "db", "method": "get", "params": {"id": "d1", "as": "org.moxon-os.files"}})
        );
        assert_eq!(sent[1]["params"], json!({"type": "App", "limit": 1000}));
        assert_eq!(
            sent[2],
            json!({"to": "perm", "method": "grant", "params": {"app": "org.moxon-os.reader",
                   "rules": [{"type": "Document", "access": ["read"], "filter": {"$id": "d1"}}]}})
        );
        assert_eq!(
            todo,
            [
                Do::Launch("org.moxon-os.reader".into()),
                Do::Respond { id: 1, result: Ok(json!({"app": "org.moxon-os.reader"})) }
            ]
        );

        // The reader starts and listens: the document is waiting for it.
        let heard = o.listen(7, Some(&app("org.moxon-os.reader")), true);
        assert_eq!(heard, [Do::Part { id: 7, data: json!({"doc": "d1", "type": "Document"}) }]);

        // Opened again while it listens: straight to its stream, no launch.
        let start = o.open(2, Some(&Sender::Conn(4)), json!({"doc": "d1"}));
        let answers = [
            Ok(doc("d1", "Document")),
            Ok(installed(&[("org.moxon-os.reader", &["Document"])])),
            Ok(json!({})),
        ];
        let (todo, sent) = run(&mut o, start, &answers);
        assert_eq!(sent[0]["params"], json!({"id": "d1"}), "a tool reads as itself");
        assert_eq!(
            todo,
            [
                Do::Part { id: 7, data: json!({"doc": "d1", "type": "Document"}) },
                Do::Respond { id: 2, result: Ok(json!({"app": "org.moxon-os.reader"})) }
            ]
        );

        // A place in it goes to the app as it was asked.
        let start = o.open(4, Some(&Sender::Conn(4)), json!({"doc": "d1", "at": "page=3&text=Sow"}));
        let (todo, _) = run(&mut o, start, &answers);
        assert_eq!(
            todo[0],
            Do::Part { id: 7, data: json!({"doc": "d1", "type": "Document", "at": "page=3&text=Sow"}) }
        );
        let start = o.open(5, Some(&Sender::Conn(4)), json!({"doc": "d1", "at": "x".repeat(MAX_AT + 1)}));
        assert!(matches!(&start[..], [Do::Respond { result: Err(_), .. }]), "too long a place");

        // Once its stream ends, documents wait again.
        o.cancelled(7);
        let start = o.open(3, Some(&Sender::Service("maild".into())), json!({"doc": "d2"}));
        let answers = [
            Ok(doc("d2", "Document")),
            Ok(installed(&[("org.moxon-os.reader", &["Document"])])),
            Ok(json!({})),
        ];
        let (todo, _) = run(&mut o, start, &answers);
        assert_eq!(todo[0], Do::Launch("org.moxon-os.reader".into()));
    }

    #[test]
    fn open_with_names_the_app_among_those_that_open_the_type() {
        let mut o = Opens::default();
        let apps = installed(&[("org.moxon-os.reader", &["Document"]), ("org.x.annotate", &["Document"])]);
        let start =
            o.open(1, Some(&app("org.moxon-os.browser")), json!({"doc": "d1", "app": "org.x.annotate"}));
        let (todo, sent) = run(&mut o, start, &[Ok(doc("d1", "Document")), Ok(apps.clone()), Ok(json!({}))]);
        assert_eq!(sent[2]["params"]["app"], json!("org.x.annotate"));
        assert_eq!(todo[1], Do::Respond { id: 1, result: Ok(json!({"app": "org.x.annotate"})) });

        // An app that doesn't open the type is refused, and nothing granted.
        let start =
            o.open(2, Some(&app("org.moxon-os.browser")), json!({"doc": "d1", "app": "org.moxon-os.mail"}));
        let (todo, sent) = run(&mut o, start, &[Ok(doc("d1", "Document")), Ok(apps)]);
        assert_eq!(sent.len(), 2);
        let [Do::Respond { id: 2, result: Err(e) }] = todo.as_slice() else { panic!("{todo:?}") };
        assert_eq!(e.message, "org.moxon-os.mail doesn't open Document documents");

        let todo = o.open(3, Some(&app("org.moxon-os.browser")), json!({"doc": "d1", "app": "not an id"}));
        assert!(matches!(&todo[..], [Do::Respond { result: Err(e), .. }] if e.code == "bad_request"));
    }

    #[test]
    fn what_cannot_be_read_or_opened_is_refused() {
        let mut o = Opens::default();
        let gone = BusError { code: "not_found".into(), message: "no document d9".into() };
        let start = o.open(1, Some(&app("org.moxon-os.files")), json!({"doc": "d9"}));
        let (todo, sent) = run(&mut o, start, &[Err(gone.clone())]);
        assert_eq!(sent.len(), 1, "nothing granted");
        assert_eq!(todo, [Do::Respond { id: 1, result: Err(gone) }]);

        let start = o.open(2, Some(&app("org.moxon-os.files")), json!({"doc": "d1"}));
        let answers = [
            Ok(doc("d1", "Track")),
            Ok(installed(&[("org.moxon-os.reader", &["Document"]), ("bad id", &["Track"])])),
        ];
        let (todo, sent) = run(&mut o, start, &answers);
        assert_eq!(sent.len(), 2, "nothing granted");
        let [Do::Respond { id: 2, result: Err(e) }] = todo.as_slice() else { panic!("{todo:?}") };
        assert_eq!((e.code.as_str(), e.message.as_str()), ("not_found", "no app opens Track documents"));

        for bad in [json!({}), json!({"doc": ""}), json!({"doc": 4}), json!({"doc": "x".repeat(200)})] {
            let todo = o.open(3, Some(&app("org.moxon-os.files")), bad.clone());
            assert!(
                matches!(&todo[..], [Do::Respond { id: 3, result: Err(e) }] if e.code == "bad_request"),
                "{bad}"
            );
        }
        let todo = o.open(4, None, json!({"doc": "d1"}));
        assert!(matches!(&todo[..], [Do::Respond { result: Err(e), .. }] if e.code == "permission_denied"));

        let refused = BusError { code: "permission_denied".into(), message: "no".into() };
        let start = o.open(5, Some(&Sender::Conn(1)), json!({"doc": "d1"}));
        let answers = [
            Ok(doc("d1", "Document")),
            Ok(installed(&[("org.moxon-os.reader", &["Document"])])),
            Err(refused),
        ];
        let (todo, _) = run(&mut o, start, &answers);
        assert!(matches!(&todo[..], [Do::Respond { id: 5, result: Err(e) }] if e.message == "granting: no"));

        let start = o.open(6, Some(&Sender::Conn(1)), json!({"doc": "d1"}));
        let Do::Call { job, .. } = start[0] else { panic!() };
        assert!(matches!(&o.failed(job, "broker gone".into())[..], [Do::Respond { id: 6, result: Err(_) }]));
        assert!(o.jobs.is_empty() && o.calls.is_empty(), "nothing left behind");
    }

    #[test]
    fn only_apps_listen_and_a_new_stream_replaces_the_old() {
        let mut o = Opens::default();
        assert!(matches!(
            &o.listen(1, Some(&Sender::Conn(2)), true)[..],
            [Do::Respond { result: Err(_), .. }]
        ));
        assert!(matches!(
            &o.listen(1, Some(&app("org.x.a")), false)[..],
            [Do::Respond { result: Err(_), .. }]
        ));
        assert!(o.listen(2, Some(&app("org.x.a")), true).is_empty());
        assert_eq!(
            o.listen(3, Some(&app("org.x.a")), true),
            [Do::Respond { id: 2, result: Ok(Value::Null) }]
        );
        o.cancelled(2);
        assert_eq!(o.listeners.get("org.x.a"), Some(&3), "the old stream's cancel doesn't drop the new one");
    }

    #[test]
    fn documents_waiting_for_an_app_are_capped() {
        let mut o = Opens::default();
        for i in 0..MAX_WAITING_OPENS + 3 {
            o.deliver(
                "org.x.a",
                OpenedDoc { doc: format!("d{i}"), doc_type: "Document".into(), url: None, at: None },
            );
        }
        let heard = o.listen(1, Some(&app("org.x.a")), true);
        assert_eq!(heard.len(), MAX_WAITING_OPENS);
        assert_eq!(
            heard[0],
            Do::Part { id: 1, data: json!({"doc": "d3", "type": "Document"}) },
            "the oldest went"
        );
    }

    #[test]
    fn a_web_address_opens_in_the_app_for_its_scheme() {
        let mut o = Opens::default();
        let apps = json!({"docs": [
            {"id": "a1", "type": "App", "created": 1, "updated": 1,
             "data": {"id": "org.moxon-os.web", "name": "Web", "schemes": ["https", "http"]}},
            {"id": "a2", "type": "App", "created": 1, "updated": 1,
             "data": {"id": "org.moxon-os.reader", "name": "Reader", "opens": ["Document"]}}
        ]});
        let start = o.open_url(1, Some(&app("org.moxon-os.feeds")), json!({"url": "https://a.example/post"}));
        let (todo, sent) = run(&mut o, start, &[Ok(apps.clone())]);
        assert_eq!(sent, [json!({"to": "db", "method": "query", "params": {"type": "App", "limit": 1000}})]);
        assert_eq!(
            todo,
            [
                Do::Launch("org.moxon-os.web".into()),
                Do::Respond { id: 1, result: Ok(json!({"app": "org.moxon-os.web"})) }
            ]
        );
        let heard = o.listen(7, Some(&app("org.moxon-os.web")), true);
        assert_eq!(
            heard,
            [Do::Part { id: 7, data: json!({"doc": "", "type": "", "url": "https://a.example/post"}) }]
        );

        // Anything but a web address or a Settings section is refused before
        // any request.
        for bad in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "https://",
            "https://a b",
            "mailto:",
            "mailto:nobody",
            "",
            "settings:",
            "settings:Blue tooth",
            "settings://x",
            "app:terminal",
        ] {
            let todo = o.open_url(2, Some(&app("org.x.a")), json!({"url": bad}));
            assert!(
                matches!(&todo[..], [Do::Respond { result: Err(e), .. }] if e.code == code::BAD_REQUEST),
                "{bad}"
            );
        }
        let start = o.open_url(4, Some(&app("org.x.a")), json!({"url": "MailTo:x@y.example?subject=Hi"}));
        let apps = json!({"docs": [{"id": "a1", "type": "App", "created": 1, "updated": 1,
            "data": {"id": "org.moxon-os.mail", "name": "Mail", "schemes": ["mailto"]}}]});
        let (todo, _) = run(&mut o, start, &[Ok(apps)]);
        assert!(!matches!(&todo[..], [Do::Respond { result: Err(_), .. }]), "Mail hears of a mail address");
        // No app for the scheme: not_found.
        let start = o.open_url(3, Some(&Sender::Conn(4)), json!({"url": "http://a.example/"}));
        let none = json!({"docs": []});
        let (todo, _) = run(&mut o, start, &[Ok(none)]);
        assert!(matches!(&todo[..], [Do::Respond { result: Err(e), .. }] if e.code == "not_found"));
    }

    #[test]
    fn a_web_address_opens_in_the_app_asked_for_if_it_shows_them() {
        let mut o = Opens::default();
        let apps = json!({"docs": [
            {"id": "a1", "type": "App", "created": 1, "updated": 1,
             "data": {"id": "org.moxon-os.web-lite", "name": "Web Lite", "schemes": ["https", "http"]}},
            {"id": "a2", "type": "App", "created": 1, "updated": 1,
             "data": {"id": "org.moxon-os.web", "name": "Web", "schemes": ["https", "http"]}},
            {"id": "a3", "type": "App", "created": 1, "updated": 1,
             "data": {"id": "org.moxon-os.mail", "name": "Mail", "schemes": ["mailto"]}}
        ]});
        let mail = app("org.moxon-os.mail");
        let mut open = |params: Value| {
            let start = o.open_url(1, Some(&mail), params);
            run(&mut o, start, &[Ok(apps.clone())]).0
        };
        let opened = |todo: &[Do]| match todo {
            [Do::Launch(app), Do::Respond { result: Ok(_), .. }] => Some(app.clone()),
            _ => None,
        };
        let url = "https://a.example/";
        let asked = open(json!({"url": url, "app": "org.moxon-os.web-lite"}));
        assert_eq!(opened(&asked).as_deref(), Some("org.moxon-os.web-lite"));
        // Not asked for, it's Web, whichever was installed first.
        assert_eq!(opened(&open(json!({"url": url}))).as_deref(), Some("org.moxon-os.web"));
        // One that doesn't show web pages, or isn't there, isn't started.
        for other in ["org.moxon-os.mail", "org.x.gone"] {
            let todo = open(json!({"url": url, "app": other}));
            assert!(
                matches!(&todo[..], [Do::Respond { result: Err(e), .. }] if e.code == "not_found"),
                "{other}"
            );
        }
        let todo = o.open_url(2, Some(&mail), json!({"url": url, "app": "../x"}));
        assert!(matches!(&todo[..], [Do::Respond { result: Err(e), .. }] if e.code == code::BAD_REQUEST));
    }

    #[test]
    fn a_settings_section_opens_in_the_app_for_its_scheme() {
        let mut o = Opens::default();
        let apps = json!({"docs": [
            {"id": "a1", "type": "App", "created": 1, "updated": 1,
             "data": {"id": "org.moxon-os.settings", "name": "Settings", "schemes": ["settings"]}},
            {"id": "a2", "type": "App", "created": 1, "updated": 1,
             "data": {"id": "org.moxon-os.web", "name": "Web", "schemes": ["https", "http"]}}
        ]});
        let start = o.open_url(1, Some(&app("org.moxon-os.terminal")), json!({"url": "settings:bluetooth"}));
        let (todo, _) = run(&mut o, start, &[Ok(apps)]);
        assert_eq!(
            todo,
            [
                Do::Launch("org.moxon-os.settings".into()),
                Do::Respond { id: 1, result: Ok(json!({"app": "org.moxon-os.settings"})) }
            ]
        );
        let heard = o.listen(7, Some(&app("org.moxon-os.settings")), true);
        assert_eq!(
            heard,
            [Do::Part { id: 7, data: json!({"doc": "", "type": "", "url": "settings:bluetooth"}) }]
        );
    }
}
