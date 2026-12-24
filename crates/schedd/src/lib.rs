//! The `sched` service: apps ask to be woken at a time, and schedd tells them
//! then, starting them through session if they aren't running (see
//! [`protocol::sched`] for the methods).
//!
//! [`Store`] keeps the wakeups and decides what's due; [`serve`] answers the
//! bus and wakes up for the next one. It never sleeps longer than
//! [`Config::tick`], so a clock set forward (ntpd at boot, on a Pi with no
//! clock of its own) is noticed within that, not when a timer set by the old
//! time runs out.

pub mod store;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bus_client::service::{bad_request, error, parse, to_value};
use bus_client::{Client, Incoming};
use protocol::bus::{BusError, Sender, code as bus_code, valid_app_id};
use protocol::perm::{self, capability};
use protocol::sched::{ListWakeupsParams, SetWakeupParams, WakeupKeyParams, WakeupsResult, code, method};
use serde_json::{Value, json};

pub use store::Store;

/// How schedd keeps time.
#[derive(Clone)]
pub struct Config {
    /// The wall clock, in milliseconds since the Unix epoch.
    pub now: Rc<dyn Fn() -> i64>,
    /// The longest schedd sleeps before looking at the clock again.
    pub tick: Duration,
    /// How long to wait for an app it launched to listen before asking
    /// session again.
    pub relaunch_after: Duration,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            now: Rc::new(now_ms),
            tick: Duration::from_secs(10),
            relaunch_after: Duration::from_secs(60),
        }
    }
}

/// The wall clock, in milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

struct Sched {
    store: Store,
    /// Each listening app's `wakeups` request.
    listeners: HashMap<String, u64>,
    /// When schedd last asked session to launch each app it's waiting on.
    launched: HashMap<String, Instant>,
    /// The apps holding the `wakeups` capability, which may list every app's
    /// wakeups (without notes). None until permd's grants are known.
    watchers: HashSet<String>,
}

/// Who asked, and whose wakeups they get: an app's are under its id; a tool's
/// or service's own under `conn:N` or `service:NAME` (as pdfd and printd tell
/// callers apart), which are never launched.
struct Who {
    owner: String,
    /// A tool or system service, which may `list` every app's wakeups.
    trusted: bool,
    /// An app, rather than a tool or service.
    app: bool,
}

/// Who `from` is, or the app a tool or service names in `as` (which is taken out of `params`).
fn who(from: Option<&Sender>, params: &mut Value) -> Result<Who, BusError> {
    let on_behalf = params.as_object_mut().and_then(|p| p.remove("as"));
    let trusted = matches!(from, Some(Sender::Service(_) | Sender::Conn(_)));
    let app = matches!(from, Some(Sender::App { .. }));
    let owner = match (from, on_behalf) {
        (Some(Sender::App { app, .. }), None) => app.clone(),
        (Some(Sender::App { .. }), Some(_)) => {
            return Err(error(bus_code::PERMISSION_DENIED, "apps can't act for other apps"));
        }
        (_, Some(Value::String(app))) if valid_app_id(&app) => app,
        (_, Some(_)) => return Err(bad_request("`as` takes an app id")),
        (Some(Sender::Service(name)), None) => format!("service:{name}"),
        (Some(Sender::Conn(n)), None) => format!("conn:{n}"),
        (None, None) => return Err(bad_request("requests need a sender")),
    };
    Ok(Who { owner, trusted, app })
}

/// Serve `sched` on `bus` (which has claimed it) with the wakeups in `store`,
/// until the bus closes.
pub async fn serve(bus: Client, store: Store, config: Config) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    let sched = Rc::new(RefCell::new(Sched {
        store,
        listeners: HashMap::new(),
        launched: HashMap::new(),
        watchers: HashSet::new(),
    }));
    tokio::task::spawn_local(follow_grants(bus.clone(), sched.clone()));
    loop {
        let now = (config.now)();
        let waiting = sched.borrow_mut().store.come_due(now);
        for app in &waiting {
            deliver(&bus, &sched, &config, app).await;
        }
        let mut sleep = config.tick;
        if let Some(next) = sched.borrow().store.next_at() {
            sleep = sleep.min(Duration::from_millis((next - now).max(0) as u64));
        }
        if !sched.borrow().store.waiting().is_empty() {
            sleep = sleep.min(config.relaunch_after);
        }
        tokio::select! {
            incoming = requests.next() => match incoming {
                None => return Ok(()),
                Some(Incoming::Request { id, from, method, mut params, .. }) => {
                    let answer = match who(from.as_ref(), &mut params) {
                        Err(e) => Some(Err(e)),
                        Ok(who) => handle(&sched, id, &who, &method, params),
                    };
                    if let Some(result) = answer {
                        let _ = bus.respond(id, result).await;
                    }
                    // A new listener hears what's waiting for it at the top of the loop.
                }
                Some(Incoming::Cancel { id }) => {
                    sched.borrow_mut().listeners.retain(|_, l| *l != id);
                }
            },
            () = tokio::time::sleep(sleep) => {}
        }
    }
}

/// Answer one request: `None` for a `wakeups` stream, which goes on.
fn handle(
    sched: &Rc<RefCell<Sched>>,
    id: u64,
    who: &Who,
    method: &str,
    params: Value,
) -> Option<Result<Value, BusError>> {
    let mut s = sched.borrow_mut();
    let app = who.owner.clone();
    let result = match method {
        method::SET => (|| {
            let p: SetWakeupParams = parse(params)?;
            s.store.set(&app, &p.key, p.at, p.note).map_err(|r| {
                let c = if r == store::Refused::TooMany { code::TOO_MANY } else { bus_code::BAD_REQUEST };
                error(c, r.message())
            })?;
            log::info!("schedd: {app} set {} for {}", p.key, p.at);
            Ok(Value::Null)
        })(),
        method::CANCEL => (|| {
            let p: WakeupKeyParams = parse(params)?;
            s.store.cancel(&app, &p.key);
            Ok(Value::Null)
        })(),
        method::LIST => (|| {
            let p: ListWakeupsParams =
                if params.is_null() { ListWakeupsParams::default() } else { parse(params)? };
            let watcher = who.app && s.watchers.contains(&app);
            if p.all && !who.trusted && !watcher {
                return Err(error(
                    bus_code::PERMISSION_DENIED,
                    "only tools and apps holding `wakeups` may list every app's wakeups",
                ));
            }
            let mut wakeups = s.store.list(if p.all { None } else { Some(&app) });
            if p.all && !who.trusted {
                // Notes are the business of the app that set them.
                for w in &mut wakeups {
                    w.note = Value::Null;
                }
            }
            Ok(to_value(WakeupsResult { wakeups }))
        })(),
        method::WAKEUPS => {
            // A second listener (the app started again before the old
            // connection's cancel arrived) takes over.
            s.listeners.insert(app.clone(), id);
            s.launched.remove(&app);
            return None;
        }
        other => Err(bad_request(format!("sched has no method {other}"))),
    };
    Some(result)
}

/// Keep up with which apps hold `wakeups`. Until the grants are known, none do.
async fn follow_grants(bus: Client, sched: Rc<RefCell<Sched>>) {
    let mut sub = match bus.subscribe(perm::GRANTS_TOPIC).await {
        Ok(sub) => sub,
        Err(e) => return log::error!("schedd: can't follow grants: {e}"),
    };
    let mut newest = -1;
    let mut take = |table: Value| match serde_json::from_value::<perm::GrantsResult>(table) {
        Ok(table) if table.version < newest => {}
        Ok(table) => {
            newest = table.version;
            let all = perm::Rule::capability(capability::WAKEUPS);
            let watchers = table.grants.into_iter().filter(|g| g.rule == all).map(|g| g.app);
            sched.borrow_mut().watchers = watchers.collect();
        }
        Err(e) => log::warn!("schedd: ignored grants that make no sense: {e}"),
    };
    match bus.request(perm::SERVICE, perm::method::GRANTS, json!({})).await {
        Ok(table) => take(table),
        Err(e) => log::warn!("schedd: can't read the grants yet: {e}"),
    }
    while let Some(p) = sub.next().await {
        if p.from == Some(Sender::Service(perm::SERVICE.into())) {
            take(p.data);
        }
    }
}

/// Send `app` its due wakeups if it's listening, or else ask session to start
/// it (once per [`Config::relaunch_after`]).
async fn deliver(bus: &Client, sched: &Rc<RefCell<Sched>>, config: &Config, app: &str) {
    let listener = sched.borrow().listeners.get(app).copied();
    let Some(id) = listener else {
        // A tool's own wakeups wait for it to listen: there's nothing to launch.
        if !valid_app_id(app) {
            return;
        }
        let mut s = sched.borrow_mut();
        let recently = s.launched.get(app).is_some_and(|t| t.elapsed() < config.relaunch_after);
        if !recently {
            s.launched.insert(app.to_owned(), Instant::now());
            let (bus, app) = (bus.clone(), app.to_owned());
            tokio::task::spawn_local(async move {
                log::info!("schedd: starting {app} for its wakeup");
                if let Err(e) = bus.request(protocol::session::SERVICE, "launch", json!({ "app": app })).await
                {
                    log::warn!("schedd: couldn't start {app}: {e}");
                }
            });
        }
        return;
    };
    let mut due = sched.borrow_mut().store.take_due(app);
    while !due.is_empty() {
        let w = due.remove(0);
        if let Err(e) = bus.stream(id, to_value(&w)).await {
            log::warn!("schedd: couldn't tell {app} of {}: {e}", w.key);
            due.insert(0, w);
            let mut s = sched.borrow_mut();
            let now = (config.now)();
            s.store.put_back(app, due, now);
            s.listeners.retain(|_, l| *l != id);
            return;
        }
        log::info!("schedd: woke {app} for {}", w.key);
    }
}
