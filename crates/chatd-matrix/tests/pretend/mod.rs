//! A pretend Matrix homeserver on this machine: one user who signs in with a password,
//! the rooms it's given, and only what the SDK asks of a server to sync, send, react,
//! read and page back.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

pub const ME: &str = "@me:pretend.example";
pub const ADA: &str = "@ada:pretend.example";
pub const PASSWORD: &str = "a pretend password";

/// How many of a room's messages a first sync brings.
const FIRST: usize = 2;

#[derive(Default)]
struct World {
    /// Every event there is, in order: the room and the event.
    events: Vec<(String, Value)>,
    /// What each sync connection has had.
    had: HashMap<String, usize>,
    /// Sends taken, by their transaction ids.
    txns: HashMap<String, String>,
    /// Tokens that work.
    tokens: HashSet<String>,
    signed_in: usize,
    /// Every change asked for: its method and path, and its body.
    asked: Vec<(String, Value)>,
    /// Questions about signing in get no answer.
    silent: bool,
    /// Sends of this text are refused.
    refuse: Option<String>,
}

pub struct Server {
    pub url: String,
    world: Mutex<World>,
    news: Notify,
}

impl Server {
    pub async fn start() -> Arc<Server> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = Arc::new(Server { url, world: Mutex::default(), news: Notify::new() });
        let s = server.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                tokio::spawn(s.clone().talk(socket));
            }
        });
        server
    }

    /// A room with me and Ada in it.
    pub fn room(&self, room: &str, name: &str) {
        let state = |kind: &str, key: &str, sender: &str, content: Value| json!({"type": kind, "state_key": key, "sender": sender, "content": content});
        self.add(room, state("m.room.create", "", ADA, json!({"room_version": "10", "creator": ADA})));
        self.add(room, state("m.room.member", ADA, ADA, json!({"membership": "join", "displayname": "Ada"})));
        self.add(room, state("m.room.member", ME, ME, json!({"membership": "join", "displayname": "Me"})));
        self.add(room, state("m.room.name", "", ADA, json!({"name": name})));
    }

    /// Ada says `content`; its event id.
    pub fn say(&self, room: &str, content: Value) -> String {
        self.add(room, json!({"type": "m.room.message", "sender": ADA, "content": content}))
    }

    /// Something happens in a room; its event id.
    pub fn add(&self, room: &str, mut event: Value) -> String {
        let mut w = self.world.lock().unwrap();
        let n = w.events.len();
        let id = format!("$event{n}");
        event["event_id"] = json!(id);
        // A minute ago and later, in order.
        event["origin_server_ts"] = json!(started() + n as i64);
        w.events.push((room.into(), event));
        drop(w);
        self.news.notify_waiters();
        id
    }

    /// Whether to leave whoever asks how to sign in waiting.
    pub fn keep_waiting(&self, on: bool) {
        self.world.lock().unwrap().silent = on;
    }

    pub fn refuse(&self, text: &str) {
        self.world.lock().unwrap().refuse = Some(text.into());
    }

    /// End every sign-in, as the user can from another device.
    pub fn end_sessions(&self) {
        self.world.lock().unwrap().tokens.clear();
        self.news.notify_waiters();
    }

    pub fn sign_ins(&self) -> usize {
        self.world.lock().unwrap().signed_in
    }

    /// The changes asked for so far whose path holds `what`.
    pub fn asked(&self, what: &str) -> Vec<Value> {
        let w = self.world.lock().unwrap();
        w.asked.iter().filter(|(path, _)| path.contains(what)).map(|(_, body)| body.clone()).collect()
    }

    async fn talk(self: Arc<Server>, socket: TcpStream) {
        let mut socket = BufReader::new(socket);
        loop {
            let mut head = Vec::new();
            loop {
                let mut line = String::new();
                if socket.read_line(&mut line).await.unwrap_or(0) == 0 {
                    return;
                }
                if line.trim().is_empty() {
                    break;
                }
                head.push(line.trim().to_owned());
            }
            let header = |name: &str| {
                head.iter().find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case(name).then(|| v.trim().to_owned())
                })
            };
            let size = header("content-length").and_then(|n| n.parse().ok()).unwrap_or(0);
            let mut body = vec![0; size];
            if socket.read_exact(&mut body).await.is_err() {
                return;
            }
            let mut first = head[0].split(' ');
            let (method, target) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
            let token = header("authorization").and_then(|a| a.strip_prefix("Bearer ").map(str::to_owned));
            let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let (status, answer) = self.answer(method, target, token, body).await;
            let answer = answer.to_string();
            let answer = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{answer}",
                answer.len()
            );
            if socket.write_all(answer.as_bytes()).await.is_err() {
                return;
            }
        }
    }

    async fn answer(&self, method: &str, target: &str, token: Option<String>, body: Value) -> (u16, Value) {
        let (path, args) = target.split_once('?').unwrap_or((target, ""));
        let path = unescape(path);
        let error = |status: u16, code: &str| (status, json!({"errcode": code, "error": "Pretend."}));
        match (method, path.as_str()) {
            ("GET", "/.well-known/matrix/client") => {
                return (200, json!({"m.homeserver": {"base_url": self.url}}));
            }
            ("GET", "/_matrix/client/versions") => {
                let features = json!({"org.matrix.simplified_msc3575": true});
                return (200, json!({"versions": ["v1.1", "v1.6", "v1.11"], "unstable_features": features}));
            }
            ("GET", p) if p.ends_with("/login") => {
                while self.world.lock().unwrap().silent {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                return (200, json!({"flows": [{"type": "m.login.password"}]}));
            }
            ("POST", p) if p.ends_with("/login") => {
                if body["password"] != PASSWORD || body["identifier"]["user"] != "me" {
                    return error(403, "M_FORBIDDEN");
                }
                let mut w = self.world.lock().unwrap();
                w.signed_in += 1;
                let (token, device) = (format!("token{}", w.signed_in), format!("DEVICE{}", w.signed_in));
                w.tokens.insert(token.clone());
                return (200, json!({"user_id": ME, "access_token": token, "device_id": device}));
            }
            _ => {}
        }
        let known = |t: &String| self.world.lock().unwrap().tokens.contains(t);
        if !token.as_ref().is_some_and(known) {
            return error(401, "M_UNKNOWN_TOKEN");
        }
        if path.ends_with("simplified_msc3575/sync") {
            return self.sync(args, token.unwrap_or_default(), body).await;
        }
        let parts: Vec<&str> = path.split('/').collect();
        if method != "GET" && !path.contains("/keys/") {
            self.world.lock().unwrap().asked.push((format!("{method} {path}"), body.clone()));
        }
        // /_matrix/client/v3/rooms/ROOM/WHAT/...
        if parts.get(4) == Some(&"rooms") && parts.len() > 6 {
            let room = parts[5];
            match (method, parts[6]) {
                ("PUT", what @ ("send" | "redact")) => {
                    let txn = parts[parts.len() - 1];
                    return self.send(room, what, &parts, txn, body);
                }
                ("GET", "messages") => return (200, self.older(room, args)),
                ("GET", "event") => {
                    let w = self.world.lock().unwrap();
                    let found = w.events.iter().find(|(_, e)| e["event_id"] == parts[7]);
                    return found.map_or(error(404, "M_NOT_FOUND"), |(_, e)| (200, e.clone()));
                }
                ("GET", "relations") => return (200, json!({"chunk": self.related(parts[7])})),
                ("GET", "members") => return (200, json!({"chunk": self.state(room, &["m.room.member"])})),
                _ => {}
            }
        }
        match (method, path.as_str()) {
            ("POST", p) if p.ends_with("/keys/upload") => {
                (200, json!({"one_time_key_counts": {"signed_curve25519": 50}}))
            }
            ("GET", p) if p.contains("/profile/") => (200, json!({"displayname": "Me"})),
            ("GET", _) => error(404, "M_NOT_FOUND"),
            _ => (200, json!({})),
        }
    }

    fn send(&self, room: &str, what: &str, parts: &[&str], txn: &str, body: Value) -> (u16, Value) {
        {
            let w = self.world.lock().unwrap();
            if w.refuse.is_some() && w.refuse.as_deref() == body["body"].as_str() {
                return (403, json!({"errcode": "M_FORBIDDEN", "error": "Not here."}));
            }
            if let Some(id) = w.txns.get(txn) {
                return (200, json!({"event_id": id}));
            }
        }
        let event = if what == "redact" {
            json!({"type": "m.room.redaction", "sender": ME, "redacts": parts[7], "content": {"redacts": parts[7]}})
        } else {
            json!({"type": parts[7], "sender": ME, "content": body, "unsigned": {"transaction_id": txn}})
        };
        let id = self.add(room, event);
        self.world.lock().unwrap().txns.insert(txn.into(), id.clone());
        (200, json!({"event_id": id}))
    }

    fn state(&self, room: &str, kinds: &[&str]) -> Vec<Value> {
        let w = self.world.lock().unwrap();
        w.events
            .iter()
            .filter(|(r, e)| {
                r == room
                    && e.get("state_key").is_some()
                    && (kinds.is_empty() || kinds.iter().any(|k| e["type"] == *k))
            })
            .map(|(_, e)| e.clone())
            .collect()
    }

    fn related(&self, id: &str) -> Vec<Value> {
        let w = self.world.lock().unwrap();
        w.events
            .iter()
            .filter(|(_, e)| e["content"]["m.relates_to"]["event_id"] == id)
            .map(|(_, e)| e.clone())
            .collect()
    }

    /// What came before `from`, newest first.
    fn older(&self, room: &str, args: &str) -> Value {
        let before = arg(args, "from").and_then(|f| f.parse().ok()).unwrap_or(usize::MAX);
        let w = self.world.lock().unwrap();
        let chunk: Vec<Value> = w
            .events
            .iter()
            .enumerate()
            .filter(|(n, (r, _))| *n < before && r == room)
            .map(|(_, (_, e))| e.clone())
            .rev()
            .collect();
        // All of it at once, so there's no more after.
        json!({"start": arg(args, "from"), "chunk": chunk})
    }

    async fn sync(&self, args: &str, token: String, body: Value) -> (u16, Value) {
        let conn = format!("{token} {}", body["conn_id"]);
        let wait: u64 = arg(args, "timeout").and_then(|t| t.parse().ok()).unwrap_or(0);
        let fresh = arg(args, "pos").is_none();
        let wants_rooms = body["lists"].as_object().is_some_and(|l| !l.is_empty());
        let deadline = tokio::time::Instant::now() + Duration::from_millis(wait);
        loop {
            let news = self.news.notified();
            {
                let mut w = self.world.lock().unwrap();
                if !w.tokens.contains(&token) {
                    return (401, json!({"errcode": "M_UNKNOWN_TOKEN", "error": "Pretend."}));
                }
                let had = if fresh { 0 } else { w.had.get(&conn).copied().unwrap_or(0) };
                let now = w.events.len();
                let late = tokio::time::Instant::now() >= deadline;
                if (wants_rooms && now > had) || fresh || late {
                    w.had.insert(conn, now);
                    let rooms = if wants_rooms { rooms(&w.events, had) } else { json!({}) };
                    let count = w.events.iter().map(|(r, _)| r).collect::<HashSet<_>>().len();
                    let lists: serde_json::Map<String, Value> = body["lists"]
                        .as_object()
                        .map(|l| l.keys().map(|k| (k.clone(), json!({"count": count}))).collect())
                        .unwrap_or_default();
                    let keys = json!({"e2ee": {"device_one_time_keys_count": {"signed_curve25519": 50}}});
                    let extensions = if wants_rooms { json!({}) } else { keys };
                    let answer = json!({"pos": format!("p{now}"), "lists": lists, "rooms": rooms, "extensions": extensions});
                    return (200, answer);
                }
            }
            let _ = tokio::time::timeout_at(deadline, news).await;
        }
    }
}

/// The rooms with events after the first `had`, as a sync says them.
fn rooms(events: &[(String, Value)], had: usize) -> Value {
    let mut rooms = serde_json::Map::new();
    let changed: HashSet<&String> = events[had..].iter().map(|(r, _)| r).collect();
    for room in changed {
        let all: Vec<(usize, &Value)> =
            events.iter().enumerate().filter(|(_, (r, _))| r == room).map(|(n, (_, e))| (n, e)).collect();
        let known = had > 0 && all.iter().any(|(n, _)| *n < had);
        let mut said: Vec<&(usize, &Value)> = all.iter().filter(|(n, _)| *n >= had).collect();
        if !known {
            said = said.split_off(said.len().saturating_sub(FIRST));
        }
        let state: Vec<&Value> =
            all.iter().map(|(_, e)| *e).filter(|e| !known && e.get("state_key").is_some()).collect();
        let newest = all.last().map_or(0, |(n, _)| *n);
        let mut r = json!({
            "timeline": said.iter().map(|(_, e)| e).collect::<Vec<_>>(),
            "required_state": state,
            "joined_count": 2,
            "invited_count": 0,
            "bump_stamp": newest,
            "num_live": 0,
        });
        if !known {
            r["initial"] = json!(true);
            r["limited"] = json!(true);
            r["prev_batch"] = json!(said.first().map_or(0, |(n, _)| *n).to_string());
        }
        rooms.insert(room.clone(), r);
    }
    rooms.into()
}

fn started() -> i64 {
    static AT: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *AT.get_or_init(|| {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
        now.as_millis() as i64 - 60_000
    })
}

fn arg(args: &str, name: &str) -> Option<String> {
    args.split('&').find_map(|a| a.strip_prefix(name)?.strip_prefix('=')).map(unescape)
}

fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let byte = s.get(i + 1..i + 3).filter(|_| b[i] == b'%').and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(byte.unwrap_or(b[i]));
        i += if byte.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}
