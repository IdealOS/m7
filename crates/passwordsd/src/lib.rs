//! The `passwords` service: the vault of website logins.
//!
//! Who may do what is decided here from the sender the broker stamped on each
//! request (see [`protocol::passwords`]): the Passwords app manages the vault,
//! Web reads and saves logins only for an origin it names, the compositor and
//! tools type the passphrase, and anyone may ask whether it's locked or lock it.
//!
//! Wrong passphrases are slowed down: after [`FREE_TRIES`] in a row, each more
//! waits twice as long as the last, up to [`MAX_WAIT`].

pub mod backup;
pub mod import;
pub mod site;
pub mod store;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bus_client::service::{error, parse, to_value};
use bus_client::{Client, Incoming};
use protocol::BusError;
use protocol::bus::{Sender, code};
use protocol::passwords::{
    self as pw, ChangePassphraseParams, GetLoginParams, ImportLoginsParams, LoginIdParams, OriginParams,
    PutLoginParams, PutLoginResult, ResetPassphraseParams, RestoreVaultParams, RestoredVault, SavedLogin,
    SavedLoginsResult, SetResetKeyParams, SetupParams, UnlockParams, VaultStatus, method,
};
use serde_json::Value;

use store::{Error, now_ms};
pub use store::{Kdf, Vault};

/// Wrong passphrases allowed in a row before waiting.
pub const FREE_TRIES: u32 = 3;
/// The longest wait between tries.
pub const MAX_WAIT: Duration = Duration::from_secs(5 * 60);
/// How long the vault stays unlocked with nothing using it.
pub const IDLE_LOCK: Duration = Duration::from_secs(60 * 60);
/// How often the idle lock is checked.
const IDLE_CHECK: Duration = Duration::from_secs(30);

/// Who a request is from, as far as the vault cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    /// The Passwords app.
    App,
    /// browser-host.
    Web,
    /// Where the passphrase is typed: the compositor's trusted prompt, or a tool.
    Prompt,
    /// backupd, giving back a backed-up vault.
    Backup,
    /// Any other service or app.
    Other,
}

impl Caller {
    pub fn of(from: Option<&Sender>) -> Caller {
        match from {
            Some(Sender::App { app, .. }) if app == pw::APP => Caller::App,
            Some(Sender::Service(name)) if name == pw::WEB => Caller::Web,
            Some(Sender::Service(name)) if name == protocol::scene::SERVICE => Caller::Prompt,
            Some(Sender::Service(name)) if name == protocol::backup::SERVICE => Caller::Backup,
            Some(Sender::Conn(_)) => Caller::Prompt,
            _ => Caller::Other,
        }
    }
}

/// Wrong passphrases in a row, and when the next try may come.
#[derive(Debug, Default)]
struct Tries {
    wrong: u32,
    not_before: Option<Instant>,
}

impl Tries {
    fn check(&self, now: Instant) -> Result<(), BusError> {
        match self.not_before {
            Some(t) if now < t => {
                let secs = (t - now).as_secs_f64().ceil() as u64;
                Err(error(pw::code::TRY_LATER, format!("too many wrong passphrases; try again in {secs} s")))
            }
            _ => Ok(()),
        }
    }

    fn failed(&mut self, now: Instant) {
        self.wrong += 1;
        if self.wrong >= FREE_TRIES {
            let shift = (self.wrong - FREE_TRIES).min(16);
            let wait = Duration::from_secs(1u64 << shift).min(MAX_WAIT);
            self.not_before = Some(now + wait);
        }
    }

    fn succeeded(&mut self) {
        *self = Tries::default();
    }
}

pub struct Service {
    vault: Vault,
    /// Where its file is, if it has one.
    dir: Option<PathBuf>,
    tries: Tries,
    /// Count tools as the Passwords app (see [`Service::for_screenshots`]).
    tools_are_the_app: bool,
    /// When the unlocked vault was last used (opened, read or changed).
    last_used: Option<Instant>,
}

fn denied(what: &str) -> BusError {
    error(code::PERMISSION_DENIED, format!("only the Passwords app may {what}"))
}

fn err(e: Error) -> BusError {
    match e {
        Error::Invalid(why) => error(code::BAD_REQUEST, why),
        Error::NotSetUp => error(pw::code::NOT_SET_UP, e.to_string()),
        Error::AlreadySetUp => error(pw::code::ALREADY_SET_UP, e.to_string()),
        Error::Locked => error(pw::code::LOCKED, e.to_string()),
        Error::WrongPassphrase => error(pw::code::WRONG_PASSPHRASE, e.to_string()),
        Error::WrongCode(why) => error(pw::code::WRONG_CODE, why),
        Error::NoCode => error(pw::code::NO_CODE, e.to_string()),
        Error::NotFound => error(pw::code::NOT_FOUND, e.to_string()),
        Error::Internal(why) => {
            log::error!("passwordsd: {why}");
            error("internal", "the password vault failed; see the log")
        }
    }
}

/// The normalised origin in `typed`, or a bad request.
fn origin_of(typed: &str) -> Result<String, BusError> {
    pw::origin(typed)
        .ok_or_else(|| error(code::BAD_REQUEST, format!("{typed:?} isn't an http or https origin")))
}

/// The host in a normalised origin, for a login's default title.
pub(crate) fn host_of(origin: &str) -> &str {
    let rest = origin.split_once("://").map_or(origin, |(_, r)| r);
    rest.strip_prefix("www.").unwrap_or(rest)
}

impl Service {
    pub fn new(vault: Vault) -> Service {
        Service { vault, dir: None, tries: Tries::default(), tools_are_the_app: false, last_used: None }
    }

    /// The vault's directory, where backupd leaves one to restore.
    pub fn in_dir(self, dir: &Path) -> Service {
        Service { dir: Some(dir.to_owned()), ..self }
    }

    /// For app-host's app-shot only, which runs apps on connections with no app
    /// identity: those count as the Passwords app, so its pictures show what it
    /// shows on a device. Never on a device, where any tool could then read
    /// every password.
    pub fn for_screenshots(vault: Vault) -> Service {
        Service { tools_are_the_app: true, ..Service::new(vault) }
    }

    /// Lock the vault if it's gone unused for [`IDLE_LOCK`] by `now`.
    pub fn tick(&mut self, now: Instant) {
        if !self.vault.is_locked() && self.last_used.is_some_and(|t| now.duration_since(t) >= IDLE_LOCK) {
            log::info!("passwordsd: locked after an hour unused");
            self.vault.lock();
            self.last_used = None;
        }
    }

    /// Answer one request from `from`, at `now`.
    pub fn handle(
        &mut self,
        from: Option<&Sender>,
        method: &str,
        params: Value,
        now: Instant,
    ) -> Result<Value, BusError> {
        let answer = self.answer(from, method, params, now);
        if answer.is_ok() && method != method::STATUS && method != method::LOCK && !self.vault.is_locked() {
            self.last_used = Some(now);
        }
        answer
    }

    fn answer(
        &mut self,
        from: Option<&Sender>,
        method: &str,
        params: Value,
        now: Instant,
    ) -> Result<Value, BusError> {
        let caller = match Caller::of(from) {
            Caller::Prompt if self.tools_are_the_app && matches!(from, Some(Sender::Conn(_))) => Caller::App,
            c => c,
        };
        match method {
            method::STATUS => Ok(to_value(VaultStatus {
                set_up: self.vault.is_set_up().map_err(err)?,
                locked: self.vault.is_locked(),
                can_reset: self.vault.can_reset().map_err(err)?,
            })),
            method::LOCK => {
                self.vault.lock();
                Ok(Value::Null)
            }
            method::SETUP | method::UNLOCK | method::CHANGE_PASSPHRASE | method::RESET_PASSPHRASE
                if caller != Caller::Prompt =>
            {
                Err(error(
                    code::PERMISSION_DENIED,
                    "the passphrase is typed in the system's own prompt, not given by apps",
                ))
            }
            method::SETUP => {
                let p: SetupParams = parse(params)?;
                self.vault.setup(&p.passphrase).map(|()| Value::Null).map_err(err)
            }
            method::UNLOCK => {
                let p: UnlockParams = parse(params)?;
                self.tries.check(now)?;
                let r = self.vault.unlock(&p.passphrase);
                self.passphrase_result(r, now)
            }
            method::CHANGE_PASSPHRASE => {
                let p: ChangePassphraseParams = parse(params)?;
                self.tries.check(now)?;
                let r = self.vault.change_passphrase(&p.old, &p.new);
                self.passphrase_result(r, now)
            }
            method::RESET_PASSPHRASE => {
                let p: ResetPassphraseParams = parse(params)?;
                // Codes are too long to guess, so wrong ones needn't wait.
                self.vault.reset_passphrase(&p.recovery_code, &p.new).map_err(err)?;
                log::info!("passwordsd: the recovery code set a new passphrase");
                self.tries.succeeded();
                Ok(Value::Null)
            }
            method::SET_RESET_KEY => match caller {
                Caller::Backup => {
                    let p: SetResetKeyParams = parse(params)?;
                    let key = backup_crypto::ResetKey::from_hex(&p.key)
                        .ok_or_else(|| error(code::BAD_REQUEST, "a reset key is 32 bytes in hex"))?;
                    self.vault.set_reset_key(&key).map(|()| Value::Null).map_err(err)
                }
                _ => Err(denied("say which recovery code resets the passphrase")),
            },
            method::LIST => match caller {
                Caller::App | Caller::Prompt => self
                    .vault
                    .list()
                    .map(|entries| to_value(SavedLoginsResult { entries, related: vec![] }))
                    .map_err(err),
                _ => Err(denied("list every login")),
            },
            method::MATCHES => match caller {
                Caller::App | Caller::Web => {
                    let p: OriginParams = parse(params)?;
                    let origin = origin_of(&p.origin)?;
                    self.vault.matches(&origin).map(to_value).map_err(err)
                }
                _ => Err(denied("look up logins")),
            },
            method::GET => {
                let p: GetLoginParams = parse(params)?;
                match caller {
                    Caller::App => self.vault.get(&p.id).map(to_value).map_err(err),
                    Caller::Web => {
                        let Some(origin) = p.origin.as_deref() else {
                            return Err(error(code::BAD_REQUEST, "Web must name the page's origin"));
                        };
                        let origin = origin_of(origin)?;
                        let mut e = self.vault.get(&p.id).map_err(err)?;
                        let agreed = p.related && e.origins.iter().any(|o| site::related(o, &origin));
                        if !e.origins.contains(&origin) && !agreed {
                            // Don't tell a page whether the id exists.
                            return Err(err(Error::NotFound));
                        }
                        // A fill: remember when it was last used.
                        e.last_used = Some(now_ms());
                        self.vault.save(&e).map_err(err)?;
                        Ok(to_value(e))
                    }
                    _ => Err(denied("read a password")),
                }
            }
            method::PUT => {
                let p: PutLoginParams = parse(params)?;
                match caller {
                    Caller::App => self.put_from_app(p),
                    Caller::Web => self.put_from_web(p),
                    _ => Err(denied("save a login")),
                }
            }
            method::DELETE => match caller {
                Caller::App => {
                    let p: LoginIdParams = parse(params)?;
                    self.vault.delete(&p.id).map(|()| Value::Null).map_err(err)
                }
                _ => Err(denied("delete a login")),
            },
            method::IMPORT => match caller {
                Caller::App => {
                    let p: ImportLoginsParams = parse(params)?;
                    self.vault.import(p.logins, p.replace, p.preview, now_ms()).map(to_value).map_err(err)
                }
                _ => Err(denied("import logins")),
            },
            method::RESTORE => match caller {
                Caller::Backup => {
                    let p: RestoreVaultParams = parse(params)?;
                    self.restore(&p.file)
                }
                _ => Err(denied("restore the vault")),
            },
            other => Err(error(code::BAD_REQUEST, format!("passwords has no method {other:?}"))),
        }
    }

    /// Bring back the vault backupd left in `file`, beside this one.
    fn restore(&mut self, file: &str) -> Result<Value, BusError> {
        let dir = self.dir.as_ref().ok_or_else(|| error("internal", "this vault isn't in a file"))?;
        if !file.starts_with("restore-") || file.contains('/') {
            return Err(error(code::BAD_REQUEST, "a vault to restore is named restore-…"));
        }
        let from = backup::from_file(&dir.join(file)).map_err(err)?;
        let result = match self.vault.restore(&from).map_err(err)? {
            backup::Restored::BroughtBack(n) => RestoredVault { brought_back: n, other_vault: false },
            backup::Restored::OtherVault => RestoredVault { brought_back: 0, other_vault: true },
        };
        log::info!(
            "passwordsd: restored a backup: {} logins brought back{}",
            result.brought_back,
            if result.other_vault { " (it's of another vault)" } else { "" }
        );
        Ok(to_value(result))
    }

    fn passphrase_result(&mut self, r: store::Result<()>, now: Instant) -> Result<Value, BusError> {
        match r {
            Ok(()) => {
                self.tries.succeeded();
                Ok(Value::Null)
            }
            Err(Error::WrongPassphrase) => {
                self.tries.failed(now);
                Err(err(Error::WrongPassphrase))
            }
            Err(e) => Err(err(e)),
        }
    }

    /// The Passwords app may set every field of any login.
    fn put_from_app(&mut self, p: PutLoginParams) -> Result<Value, BusError> {
        let mut origins = Vec::with_capacity(p.origins.len());
        for o in &p.origins {
            let o = origin_of(o)?;
            if !origins.contains(&o) {
                origins.push(o);
            }
        }
        let now = now_ms();
        let (id, created, last_used) = match &p.id {
            Some(id) => {
                let old = self.vault.get(id).map_err(err)?;
                (old.id, old.created, old.last_used)
            }
            None => (Vault::new_id().map_err(err)?, now, None),
        };
        let title = if p.title.trim().is_empty() {
            origins.first().map(|o| host_of(o).to_string()).unwrap_or_else(|| p.username.clone())
        } else {
            p.title
        };
        let e = SavedLogin {
            id,
            title,
            origins,
            username: p.username,
            password: p.password,
            notes: p.notes,
            otp: p.otp,
            created,
            modified: now,
            last_used,
        };
        self.vault.save(&e).map_err(err)?;
        Ok(to_value(PutLoginResult { id: e.id }))
    }

    /// Web saves what was typed into a page: a new login for that page's origin
    /// only, or a new username and password for a login already for it. It can't
    /// touch titles, notes, other sites or other logins.
    fn put_from_web(&mut self, p: PutLoginParams) -> Result<Value, BusError> {
        let Some(origin) = p.origin.as_deref() else {
            return Err(error(code::BAD_REQUEST, "Web must name the page's origin"));
        };
        let origin = origin_of(origin)?;
        let now = now_ms();
        let e = match &p.id {
            Some(id) => {
                let mut old = self.vault.get(id).map_err(err)?;
                if !old.origins.contains(&origin) {
                    return Err(err(Error::NotFound));
                }
                old.username = p.username;
                old.password = p.password;
                old.modified = now;
                old.last_used = Some(now);
                old
            }
            None => SavedLogin {
                id: Vault::new_id().map_err(err)?,
                title: host_of(&origin).to_string(),
                origins: vec![origin],
                username: p.username,
                password: p.password,
                notes: String::new(),
                otp: None,
                created: now,
                modified: now,
                last_used: Some(now),
            },
        };
        self.vault.save(&e).map_err(err)?;
        Ok(to_value(PutLoginResult { id: e.id }))
    }
}

/// Serve `service` on `bus`, which must already have claimed `passwords`.
pub async fn serve(bus: Client, mut service: Service) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    let mut check = tokio::time::interval(IDLE_CHECK);
    loop {
        let incoming = tokio::select! {
            incoming = requests.next() => incoming,
            _ = check.tick() => {
                service.tick(Instant::now());
                continue;
            }
        };
        let Some(incoming) = incoming else { break };
        let Incoming::Request { id, from, method, params, .. } = incoming else { continue };
        // Unlocking runs Argon2 for about a second; nothing else is waiting on the
        // vault meanwhile, so it runs here rather than on another thread.
        let answer = service.handle(from.as_ref(), &method, params, Instant::now());
        // Never log a passphrase, username or password: methods and codes only.
        if let Err(e) = &answer {
            log::debug!("passwordsd: {method} from {from:?}: {}", e.code);
        }
        let _ = bus.respond(id, answer).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn app() -> Sender {
        Sender::App { app: pw::APP.into(), conn: 1 }
    }
    fn web() -> Sender {
        Sender::Service("web".into())
    }
    fn tool() -> Sender {
        Sender::Conn(7)
    }

    fn unlocked() -> Service {
        let mut s = Service::new(Vault::open_in_memory(Kdf::TEST).unwrap());
        s.handle(Some(&tool()), "setup", json!({"passphrase": "correct horse"}), Instant::now()).unwrap();
        s
    }

    fn call(s: &mut Service, from: &Sender, method: &str, params: Value) -> Result<Value, BusError> {
        s.handle(Some(from), method, params, Instant::now())
    }

    #[test]
    fn only_the_prompt_takes_a_passphrase() {
        let mut s = Service::new(Vault::open_in_memory(Kdf::TEST).unwrap());
        for from in
            [app(), web(), Sender::App { app: "org.x.evil".into(), conn: 2 }, Sender::Service("maild".into())]
        {
            for (method, params) in [
                ("setup", json!({"passphrase": "correct horse"})),
                ("reset_passphrase", json!({"recovery_code": "x", "new": "correct horse"})),
                ("set_reset_key", json!({"key": "00"})),
                ("restore", json!({"file": "restore-x"})),
            ] {
                let e = call(&mut s, &from, method, params).unwrap_err();
                assert_eq!(e.code, code::PERMISSION_DENIED, "{method}");
            }
        }
        let compositor = Sender::Service("compositor".into());
        call(&mut s, &compositor, "setup", json!({"passphrase": "correct horse"})).unwrap();
        assert_eq!(
            call(&mut s, &app(), "status", json!({})).unwrap(),
            json!({"set_up": true, "locked": false, "can_reset": false})
        );
    }

    #[test]
    fn the_app_manages_logins_and_others_are_refused() {
        let mut s = unlocked();
        let id = call(
            &mut s,
            &app(),
            "put",
            json!({"origins": ["https://WWW.Bsky.app/login", "https://bsky.app"], "username": "josh", "password": "pw"}),
        )
        .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        let e = call(&mut s, &app(), "get", json!({"id": id})).unwrap();
        assert_eq!(e["title"], "bsky.app");
        assert_eq!(e["origins"], json!(["https://www.bsky.app", "https://bsky.app"]));
        assert_eq!(e["password"], "pw");

        let list = call(&mut s, &tool(), "list", json!({})).unwrap();
        assert_eq!(list["entries"][0]["username"], "josh");
        assert!(list["entries"][0].get("password").is_none(), "no passwords in lists");

        let other = Sender::App { app: "org.moxon-os.mail".into(), conn: 3 };
        for (m, p) in [
            ("list", json!({})),
            ("matches", json!({"origin": "https://bsky.app"})),
            ("get", json!({"id": id})),
            ("put", json!({"password": "x"})),
            ("delete", json!({"id": id})),
            ("import", json!({"logins": []})),
        ] {
            assert_eq!(call(&mut s, &other, m, p).unwrap_err().code, code::PERMISSION_DENIED, "{m}");
        }
        assert_eq!(
            call(&mut s, &tool(), "get", json!({"id": id})).unwrap_err().code,
            code::PERMISSION_DENIED
        );
        assert_eq!(call(&mut s, &web(), "list", json!({})).unwrap_err().code, code::PERMISSION_DENIED);

        call(&mut s, &app(), "delete", json!({"id": id})).unwrap();
        assert_eq!(call(&mut s, &app(), "get", json!({"id": id})).unwrap_err().code, "not_found");
    }

    #[test]
    fn web_sees_only_the_logins_for_its_page() {
        let mut s = unlocked();
        let put = |s: &mut Service, origin: &str| {
            call(s, &app(), "put", json!({"origins": [origin], "username": "josh", "password": "pw"}))
                .unwrap()["id"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let bsky = put(&mut s, "https://bsky.app");
        let google = put(&mut s, "https://accounts.google.com");

        let m = call(&mut s, &web(), "matches", json!({"origin": "https://bsky.app/login?x"})).unwrap();
        assert_eq!(m["entries"].as_array().unwrap().len(), 1);
        assert_eq!(m["entries"][0]["id"], bsky.as_str());

        let e = call(&mut s, &web(), "get", json!({"id": bsky, "origin": "https://bsky.app"})).unwrap();
        assert_eq!(e["password"], "pw");
        assert!(e["last_used"].is_i64(), "a fill is remembered");
        // Another site's login, by id: as if it weren't there.
        let wrong =
            call(&mut s, &web(), "get", json!({"id": google, "origin": "https://bsky.app"})).unwrap_err();
        assert_eq!(wrong.code, "not_found");
        assert_eq!(call(&mut s, &web(), "get", json!({"id": bsky})).unwrap_err().code, code::BAD_REQUEST);
        let bad = call(&mut s, &web(), "matches", json!({"origin": "javascript:alert(1)"})).unwrap_err();
        assert_eq!(bad.code, code::BAD_REQUEST);
    }

    #[test]
    fn web_reads_a_related_login_only_once_agreed_to() {
        let mut s = unlocked();
        let mut put = |origin: &str| {
            let p = json!({"origins": [origin], "username": "josh", "password": "pw"});
            call(&mut s, &app(), "put", p).unwrap()["id"].as_str().unwrap().to_string()
        };
        let google = put("https://google.com");
        let exact = put("https://accounts.google.com");
        let bsky = put("https://bsky.app");

        let page = "https://accounts.google.com";
        let m = call(&mut s, &web(), "matches", json!({"origin": page})).unwrap();
        assert_eq!(m["entries"].as_array().unwrap().len(), 1);
        assert_eq!(m["entries"][0]["id"], exact.as_str());
        assert_eq!(m["related"].as_array().unwrap().len(), 1);
        assert_eq!(m["related"][0]["id"], google.as_str());

        let mut get = |id: &str, origin: &str, related: bool| {
            call(&mut s, &web(), "get", json!({"id": id, "origin": origin, "related": related}))
        };
        assert_eq!(get(&google, page, false).unwrap_err().code, "not_found");
        assert_eq!(get(&google, page, true).unwrap()["password"], "pw");
        assert_eq!(get(&bsky, page, true).unwrap_err().code, "not_found", "another site's");
        let http = get(&google, "http://accounts.google.com", true).unwrap_err();
        assert_eq!(http.code, "not_found", "not into a page anyone can read");

        // Agreeing to a fill doesn't let Web change the login.
        let change = json!({"id": google, "origin": page, "username": "josh", "password": "x"});
        assert_eq!(call(&mut s, &web(), "put", change).unwrap_err().code, "not_found");
    }

    #[test]
    fn web_saves_only_for_its_page() {
        let mut s = unlocked();
        let new = call(
            &mut s,
            &web(),
            "put",
            json!({"origin": "https://bsky.app/login", "origins": ["https://evil.example"], "title": "x",
                   "notes": "n", "username": "josh", "password": "first"}),
        )
        .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        let e = call(&mut s, &app(), "get", json!({"id": new})).unwrap();
        assert_eq!(e["origins"], json!(["https://bsky.app"]), "Web can't name other sites");
        assert_eq!(e["title"], "bsky.app");
        assert_eq!(e["notes"], "");

        // An update from the same site changes the username and password only.
        call(
            &mut s,
            &app(),
            "put",
            json!({"id": new, "title": "Bluesky", "origins": ["https://bsky.app"],
            "notes": "mine", "username": "josh", "password": "first"}),
        )
        .unwrap();
        call(
            &mut s,
            &web(),
            "put",
            json!({"id": new, "origin": "https://bsky.app", "username": "j2", "password": "second"}),
        )
        .unwrap();
        let e = call(&mut s, &app(), "get", json!({"id": new})).unwrap();
        assert_eq!(
            (e["title"].as_str(), e["notes"].as_str(), e["password"].as_str()),
            (Some("Bluesky"), Some("mine"), Some("second"))
        );

        // From another site, it can't.
        let e = call(
            &mut s,
            &web(),
            "put",
            json!({"id": new, "origin": "https://evil.example", "password": "x"}),
        )
        .unwrap_err();
        assert_eq!(e.code, "not_found");
        assert_eq!(
            call(&mut s, &web(), "put", json!({"password": "x"})).unwrap_err().code,
            code::BAD_REQUEST
        );
    }

    #[test]
    fn locked_answers_locked_and_anyone_may_lock() {
        let mut s = unlocked();
        call(&mut s, &Sender::Service("session".into()), "lock", json!({})).unwrap();
        assert_eq!(call(&mut s, &app(), "list", json!({})).unwrap_err().code, "locked");
        assert_eq!(
            call(&mut s, &web(), "matches", json!({"origin": "https://bsky.app"})).unwrap_err().code,
            "locked"
        );
        call(&mut s, &tool(), "unlock", json!({"passphrase": "correct horse"})).unwrap();
        assert!(call(&mut s, &app(), "list", json!({})).is_ok());
    }

    #[test]
    fn wrong_passphrases_are_slowed_down() {
        let mut s = unlocked();
        call(&mut s, &tool(), "lock", json!({})).unwrap();
        let t0 = Instant::now();
        let try_at = |s: &mut Service, pass: &str, at: Instant| {
            s.handle(Some(&tool()), "unlock", json!({"passphrase": pass}), at).map_err(|e| e.code)
        };
        assert_eq!(try_at(&mut s, "nope nope 1", t0), Err("wrong_passphrase".into()));
        assert_eq!(try_at(&mut s, "nope nope 2", t0), Err("wrong_passphrase".into()));
        assert_eq!(try_at(&mut s, "nope nope 3", t0), Err("wrong_passphrase".into()));
        // The third wrong one starts a 1 s wait, even for the right passphrase.
        assert_eq!(try_at(&mut s, "correct horse", t0), Err("try_later".into()));
        let t1 = t0 + Duration::from_secs(1);
        assert_eq!(try_at(&mut s, "nope nope 4", t1), Err("wrong_passphrase".into()));
        // Now 2 s.
        assert_eq!(try_at(&mut s, "correct horse", t1 + Duration::from_secs(1)), Err("try_later".into()));
        assert_eq!(try_at(&mut s, "correct horse", t1 + Duration::from_secs(2)), Ok(Value::Null));
        // And it starts over.
        call(&mut s, &tool(), "lock", json!({})).unwrap();
        let t2 = t1 + Duration::from_secs(3);
        assert_eq!(try_at(&mut s, "nope nope 5", t2), Err("wrong_passphrase".into()));
        assert_eq!(try_at(&mut s, "correct horse", t2), Ok(Value::Null));
    }

    #[test]
    fn only_screenshots_count_tools_as_the_app() {
        let mut s = unlocked();
        assert_eq!(
            call(&mut s, &tool(), "get", json!({"id": "x"})).unwrap_err().code,
            code::PERMISSION_DENIED
        );
        let mut shots = Service::for_screenshots(Vault::open_in_memory(Kdf::TEST).unwrap());
        shots
            .handle(Some(&tool()), "setup", json!({"passphrase": "correct horse"}), Instant::now())
            .unwrap_err();
        assert_eq!(call(&mut shots, &tool(), "get", json!({"id": "x"})).unwrap_err().code, "locked");
    }

    #[test]
    fn an_unused_vault_locks_itself() {
        let mut s = unlocked();
        let t0 = Instant::now();
        s.handle(Some(&app()), "list", json!({}), t0).unwrap();
        s.tick(t0 + IDLE_LOCK - Duration::from_secs(1));
        // Asking whether it's locked doesn't count as using it.
        s.handle(Some(&app()), "status", json!({}), t0 + IDLE_LOCK - Duration::from_secs(1)).unwrap();
        assert!(!s.vault.is_locked());
        s.tick(t0 + IDLE_LOCK);
        assert!(s.vault.is_locked());
        s.handle(Some(&tool()), "unlock", json!({"passphrase": "correct horse"}), t0 + IDLE_LOCK).unwrap();
        s.tick(t0 + IDLE_LOCK + Duration::from_secs(60));
        assert!(!s.vault.is_locked(), "unlocking counts as using it");
    }

    #[test]
    fn the_wait_is_capped() {
        let mut t = Tries::default();
        let now = Instant::now();
        for _ in 0..40 {
            t.failed(now);
        }
        assert_eq!(t.not_before, Some(now + MAX_WAIT));
    }
}
