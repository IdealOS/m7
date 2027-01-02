//! The server over real HTTP: each test starts one on a free port with its own data
//! directory, enrols keys through invite codes, and talks to it as a device would.

use backup_server::auth;
use backup_server::registry::{self, Invite, RegistryFile, Role, Vault};
use backup_server::server::{self, Config, Server};
use ed25519_dalek::SigningKey;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct TestServer {
    addr: String,
    data: PathBuf,
    agent: ureq::Agent,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

struct Reply {
    status: u16,
    length: Option<u64>,
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|_| panic!("not JSON: {}", String::from_utf8_lossy(&self.body)))
    }
}

impl TestServer {
    fn start() -> TestServer {
        Self::start_with(|_| {})
    }

    fn start_with(configure: impl FnOnce(&mut Config)) -> TestServer {
        let data = std::env::temp_dir().join(format!("backup-server-test-{}", registry::new_id()));
        let mut config = Config::new(data.clone());
        config.max_object = 1 << 20;
        config.max_manifest = 64 << 10;
        configure(&mut config);
        let server = Arc::new(Server::open(config).unwrap());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let thread = std::thread::spawn(move || {
            let runtime =
                tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
            runtime.block_on(async {
                let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                server::run(listener, server, async {
                    let _ = stopped.await;
                })
                .await;
            });
        });
        let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
        TestServer { addr, data, agent, stop: Some(stop), thread: Some(thread) }
    }

    fn registry(&self) -> RegistryFile {
        RegistryFile::new(&self.data)
    }

    fn vault(&self, quota: u64) -> String {
        let id = registry::new_id();
        self.registry()
            .update(backup_server::now(), |r| {
                r.vaults.insert(id.clone(), Vault { name: "test".into(), quota, created: 0 });
                Ok(())
            })
            .unwrap();
        id
    }

    /// An invite code, as `backup-server invite` makes one.
    fn invite(&self, vault: &str, role: Role, lifetime: u64) -> String {
        let code = registry::new_code();
        self.registry()
            .update(backup_server::now(), |r| {
                r.invites.push(Invite {
                    code_sha256: registry::code_sha256(&code),
                    vault: vault.into(),
                    role,
                    name: role.as_str().into(),
                    expires: backup_server::now() + lifetime,
                });
                Ok(())
            })
            .unwrap();
        code
    }

    /// A new key, enrolled in `vault` with `role`.
    fn enrolled(&self, vault: &str, role: Role) -> SigningKey {
        let key = new_key();
        let code = self.invite(vault, role, 3600);
        let reply = self.enrol(&key, &code, "a device");
        assert_eq!(reply.status, 201, "{}", String::from_utf8_lossy(&reply.body));
        key
    }

    fn enrol(&self, key: &SigningKey, code: &str, name: &str) -> Reply {
        let body = serde_json::json!({"code": code, "name": name}).to_string();
        self.send(Some(key), "POST", "/v1/enrol", Some(body.as_bytes()))
    }

    /// A signed request (unsigned without a key).
    fn send(&self, key: Option<&SigningKey>, method: &str, path: &str, body: Option<&[u8]>) -> Reply {
        let hash = body.map(protocol::sha256::hex).unwrap_or_default();
        self.send_declaring(key, method, path, body, &hash)
    }

    /// A signed request whose signature declares `hash` for the body, right or not.
    fn send_declaring(
        &self,
        key: Option<&SigningKey>,
        method: &str,
        path: &str,
        body: Option<&[u8]>,
        hash: &str,
    ) -> Reply {
        let mut request =
            ureq::http::Request::builder().method(method).uri(format!("http://{}{path}", self.addr));
        if let Some(key) = key {
            for (name, value) in auth::sign(key, method, path, backup_server::now(), hash) {
                request = request.header(name, value);
            }
        }
        let response = match body {
            Some(body) => self.agent.run(request.body(body).unwrap()),
            None => self.agent.run(request.body(()).unwrap()),
        };
        let mut response = response.unwrap();
        let length = response
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok());
        let status = response.status().as_u16();
        let body = if method == "HEAD" { Vec::new() } else { response.body_mut().read_to_vec().unwrap() };
        Reply { status, length, body }
    }

    fn put(&self, key: &SigningKey, kind: &str, name: &str, body: &[u8]) -> Reply {
        self.send(Some(key), "PUT", &format!("/v1/{kind}/{name}"), Some(body))
    }

    fn get(&self, key: &SigningKey, path: &str) -> Reply {
        self.send(Some(key), "GET", path, None)
    }

    fn audit(&self) -> Vec<serde_json::Value> {
        std::fs::read_to_string(self.data.join("audit.log"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn tmp_is_empty(&self) -> bool {
        std::fs::read_dir(self.data.join("tmp")).unwrap().next().is_none()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

fn new_key() -> SigningKey {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).unwrap();
    SigningKey::from_bytes(&seed)
}

/// An object name: the shape of the device's keyed hash.
fn name(n: u8) -> String {
    protocol::sha256::hex(&[n])
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(5), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn status_needs_no_signature_and_everything_else_does() {
    let server = TestServer::start();
    let status = server.send(None, "GET", "/v1/status", None);
    assert_eq!(status.status, 200);
    assert_eq!(status.json()["service"], "backup-server");

    assert_eq!(server.send(None, "GET", "/v1/vault", None).status, 401);
    // Signed, but by a key that was never enrolled.
    assert_eq!(server.get(&new_key(), "/v1/vault").status, 401);
}

#[test]
fn an_invite_code_enrols_one_key_once() {
    let server = TestServer::start();
    let vault = server.vault(1 << 30);
    let code = server.invite(&vault, Role::Device, 3600);
    let key = new_key();

    // Typed in lower case with spaces: still the code.
    let reply = server.enrol(&key, &code.to_lowercase().replace('-', " "), "kitchen pi");
    assert_eq!(reply.status, 201);
    assert_eq!(reply.json()["vault"], vault.as_str());
    assert_eq!(reply.json()["role"], "device");

    let info = server.get(&key, "/v1/vault");
    assert_eq!(info.status, 200);
    assert_eq!(info.json()["credential"]["name"], "kitchen pi");
    assert_eq!(info.json()["quota"], 1u64 << 30);

    // The code is used up, and the key is enrolled already.
    assert_eq!(server.enrol(&new_key(), &code, "x").status, 403);
    let again = server.invite(&vault, Role::Device, 3600);
    assert_eq!(server.enrol(&key, &again, "x").status, 409);
    // Wrong and expired codes.
    assert_eq!(server.enrol(&new_key(), &registry::new_code(), "x").status, 403);
    let expired = server.invite(&vault, Role::Device, 0);
    assert_eq!(server.enrol(&new_key(), &expired, "x").status, 403);

    let enrolments: Vec<_> = server.audit().into_iter().filter(|e| e["action"] == "enrol").collect();
    assert_eq!(enrolments.len(), 5);
    assert_eq!(enrolments.iter().filter(|e| e.get("refused").is_none()).count(), 1);
}

#[test]
fn objects_go_up_and_come_back_and_are_never_overwritten() {
    let server = TestServer::start();
    let vault = server.vault(1 << 30);
    let key = server.enrolled(&vault, Role::Device);
    let path = format!("/v1/objects/{}", name(1));
    let bytes: Vec<u8> = (0..300_000u32).map(|i| (i * 7) as u8).collect();

    let head = server.send(Some(&key), "HEAD", &path, None);
    assert_eq!(head.status, 404);

    let put = server.put(&key, "objects", &name(1), &bytes);
    assert_eq!(put.status, 201, "{}", String::from_utf8_lossy(&put.body));
    assert_eq!(put.json()["stored"], true);

    let head = server.send(Some(&key), "HEAD", &path, None);
    assert_eq!((head.status, head.length), (200, Some(bytes.len() as u64)));
    let got = server.get(&key, &path);
    assert_eq!(got.status, 200);
    assert!(got.body == bytes, "the bytes came back changed");

    // The same name again, with other bytes: accepted as already there, not replaced.
    let again = server.put(&key, "objects", &name(1), b"something else");
    assert_eq!((again.status, again.json()["stored"].as_bool()), (200, Some(false)));
    assert!(server.get(&key, &path).body == bytes);

    let info = server.get(&key, "/v1/vault").json();
    assert_eq!((info["used"].as_u64(), info["objects"].as_u64()), (Some(bytes.len() as u64), Some(1)));

    let stored: Vec<_> = server.audit().into_iter().filter(|e| e["action"] == "put").collect();
    assert_eq!(stored[0]["outcome"], "stored");
    assert_eq!(stored[0]["key"], hex::encode(key.verifying_key().as_bytes()));
    assert_eq!(stored[1]["outcome"], "exists");
}

#[test]
fn a_body_that_doesnt_match_its_hash_is_not_kept() {
    let server = TestServer::start();
    let vault = server.vault(1 << 30);
    let key = server.enrolled(&vault, Role::Device);
    let path = format!("/v1/objects/{}", name(2));

    let reply = server.send_declaring(
        Some(&key),
        "PUT",
        &path,
        Some(b"the real bytes"),
        &protocol::sha256::hex(b"other"),
    );
    assert_eq!(reply.status, 422);
    assert_eq!(server.send(Some(&key), "HEAD", &path, None).status, 404);
    assert!(server.tmp_is_empty());
    assert_eq!(server.get(&key, "/v1/vault").json()["used"], 0);

    // An upload must declare a hash at all.
    let reply = server.send_declaring(Some(&key), "PUT", &path, Some(b"x"), "");
    assert_eq!(reply.status, 400);
}

#[test]
fn an_interrupted_upload_leaves_nothing() {
    let server = TestServer::start();
    let vault = server.vault(2000);
    let key = server.enrolled(&vault, Role::Device);
    let path = format!("/v1/objects/{}", name(3));
    let bytes = vec![7u8; 1000];

    // Send the headers and half the body, then drop the connection.
    let mut stream = TcpStream::connect(&server.addr).unwrap();
    let mut head = format!("PUT {path} HTTP/1.1\r\nHost: {}\r\nContent-Length: 1000\r\n", server.addr);
    for (name, value) in auth::sign(&key, "PUT", &path, backup_server::now(), &protocol::sha256::hex(&bytes))
    {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).unwrap();
    stream.write_all(&bytes[..500]).unwrap();
    stream.flush().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    drop(stream);

    wait_until("the interrupted upload to be recorded", || {
        server.audit().iter().any(|e| e["outcome"] == "interrupted")
    });
    // The temporary file goes as the handler returns, just after the audit line.
    wait_until("the temporary file to go", || server.tmp_is_empty());
    assert_eq!(server.send(Some(&key), "HEAD", &path, None).status, 404);
    // Its reservation was given back: the whole upload fits in the 2000-byte quota.
    assert_eq!(server.put(&key, "objects", &name(3), &bytes).status, 201);
    assert_eq!(server.put(&key, "objects", &name(4), &bytes).status, 201);
}

#[test]
fn quota_size_and_length_limits() {
    let server = TestServer::start();
    let vault = server.vault(1500);
    let key = server.enrolled(&vault, Role::Device);

    assert_eq!(server.put(&key, "objects", &name(5), &[1u8; 1000]).status, 201);
    let over = server.put(&key, "objects", &name(6), &[2u8; 600]);
    assert_eq!(over.status, 507);
    assert_eq!(over.json()["used"], 1000);
    assert_eq!(server.put(&key, "objects", &name(6), &[2u8; 500]).status, 201);

    let big_vault = server.vault(1 << 30);
    let big_key = server.enrolled(&big_vault, Role::Device);

    // Too big: refused from the headers alone. A client that sends `Expect:
    // 100-continue` hears so before sending a byte of the body.
    let too_big = (1u64 << 20) + 1;
    let path = format!("/v1/objects/{}", name(7));
    let hash = protocol::sha256::hex(b"never sent");
    let response = raw(
        &server,
        &big_key,
        &path,
        &hash,
        &format!("Content-Length: {too_big}\r\nExpect: 100-continue"),
        b"",
    );
    assert!(response.starts_with("HTTP/1.1 413"), "{response}");
    let response = raw(
        &server,
        &big_key,
        "/v1/manifests/big",
        &hash,
        "Content-Length: 70000\r\nExpect: 100-continue",
        b"",
    );
    assert!(response.starts_with("HTTP/1.1 413"), "{response}");
    // One that fits is told to go on.
    let body = vec![3u8; 5000];
    let response = raw(
        &server,
        &big_key,
        &path,
        &protocol::sha256::hex(&body),
        "Content-Length: 5000\r\nExpect: 100-continue",
        &body,
    );
    assert!(response.starts_with("HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 201"), "{response}");

    // Chunked uploads (no Content-Length) are refused from the headers alone. (The
    // body isn't sent: unread bytes at close make TCP reset, racing the answer.)
    let path = format!("/v1/objects/{}", name(8));
    let response =
        raw(&server, &big_key, &path, &protocol::sha256::hex(b"abc"), "Transfer-Encoding: chunked", b"");
    assert!(response.starts_with("HTTP/1.1 411"), "{response}");
}

/// A signed PUT written by hand: `headers` are extra header lines. With `Expect:
/// 100-continue`, `body` goes only once the server says to. Returns all it answered.
fn raw(server: &TestServer, key: &SigningKey, path: &str, hash: &str, headers: &str, body: &[u8]) -> String {
    let mut stream = TcpStream::connect(&server.addr).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut head = format!("PUT {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n{headers}\r\n");
    for (name, value) in auth::sign(key, "PUT", path, backup_server::now(), hash) {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).unwrap();
    let mut response = Vec::new();
    if headers.contains("100-continue") {
        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).unwrap();
        response.extend_from_slice(&buf[..n]);
        if !response.starts_with(b"HTTP/1.1 100") {
            return String::from_utf8_lossy(&response).into_owned(); // refused: the body never goes
        }
    }
    stream.write_all(body).unwrap();
    stream.read_to_end(&mut response).unwrap();
    String::from_utf8_lossy(&response).into_owned()
}

#[test]
fn devices_cannot_delete_and_admins_can() {
    let server = TestServer::start();
    let vault = server.vault(1 << 30);
    let device = server.enrolled(&vault, Role::Device);
    let admin = server.enrolled(&vault, Role::Admin);
    let path = format!("/v1/objects/{}", name(9));
    assert_eq!(server.put(&device, "objects", &name(9), b"keep me").status, 201);
    assert_eq!(server.put(&device, "manifests", "2026-12-06", b"pages").status, 201);

    assert_eq!(server.send(Some(&device), "DELETE", &path, None).status, 403);
    assert_eq!(server.send(Some(&device), "DELETE", "/v1/manifests/2026-12-06", None).status, 403);
    assert_eq!(server.get(&device, &path).body, b"keep me");

    // The admin reads the device's uploads (same vault) and deletes them.
    assert_eq!(server.send(Some(&admin), "DELETE", &path, None).status, 204);
    assert_eq!(server.send(Some(&admin), "DELETE", &path, None).status, 404);
    assert_eq!(server.send(Some(&device), "HEAD", &path, None).status, 404);
    assert_eq!(server.get(&admin, "/v1/vault").json()["used"], 5);

    let deletes: Vec<_> = server.audit().into_iter().filter(|e| e["action"] == "delete").collect();
    let outcomes: Vec<_> = deletes.iter().map(|e| e["outcome"].as_str().unwrap()).collect();
    assert_eq!(outcomes, ["refused", "refused", "deleted"]);
    assert_eq!(deletes[2]["key"], hex::encode(admin.verifying_key().as_bytes()));
}

#[test]
fn a_revoked_key_is_refused_at_once() {
    let server = TestServer::start();
    let vault = server.vault(1 << 30);
    let key = server.enrolled(&vault, Role::Device);
    assert_eq!(server.get(&key, "/v1/vault").status, 200);

    // As `backup-server revoke` does it, from another process, while the server runs.
    let id = hex::encode(key.verifying_key().as_bytes());
    server
        .registry()
        .update(backup_server::now(), |r| {
            r.credentials.get_mut(&id).unwrap().revoked = Some(1);
            Ok(())
        })
        .unwrap();
    assert_eq!(server.get(&key, "/v1/vault").status, 401);
}

#[test]
fn vaults_are_kept_apart() {
    let server = TestServer::start();
    let mine = server.enrolled(&server.vault(1 << 30), Role::Device);
    let theirs = server.enrolled(&server.vault(1 << 30), Role::Admin);
    assert_eq!(server.put(&mine, "objects", &name(10), b"mine").status, 201);

    let path = format!("/v1/objects/{}", name(10));
    assert_eq!(server.get(&theirs, &path).status, 404);
    assert_eq!(server.send(Some(&theirs), "DELETE", &path, None).status, 404);
    assert_eq!(server.get(&theirs, "/v1/objects").json()["entries"], serde_json::json!([]));
    assert_eq!(server.get(&mine, &path).body, b"mine");
}

#[test]
fn listings_come_in_order_a_page_at_a_time() {
    let server = TestServer::start();
    let key = server.enrolled(&server.vault(1 << 30), Role::Device);
    let mut names: Vec<String> = (20..25).map(name).collect();
    for n in &names {
        assert_eq!(server.put(&key, "objects", n, n.as_bytes()).status, 201);
    }
    names.sort();

    let first = server.get(&key, "/v1/objects?limit=3").json();
    let listed: Vec<&str> =
        first["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
    assert_eq!(listed, names[..3]);
    assert_eq!(first["entries"][0]["size"], 64);
    let next = first["next"].as_str().unwrap();
    let rest = server.get(&key, &format!("/v1/objects?after={next}&limit=3")).json();
    let listed: Vec<&str> =
        rest["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
    assert_eq!(listed, names[3..]);
    assert!(rest["next"].is_null());

    for manifest in ["b", "a", "c"] {
        assert_eq!(server.put(&key, "manifests", manifest, b"{}").status, 201);
    }
    let manifests = server.get(&key, "/v1/manifests").json();
    let listed: Vec<&str> =
        manifests["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
    assert_eq!(listed, ["a", "b", "c"]);
    assert_eq!(server.get(&key, "/v1/objects?limit=0").status, 400);
}

#[test]
fn names_that_could_escape_the_vault_are_refused() {
    let server = TestServer::start();
    let key = server.enrolled(&server.vault(1 << 30), Role::Device);
    for path in
        ["/v1/manifests/..%2F..%2Fregistry.json", "/v1/manifests/.hidden", "/v1/objects/ABC", "/v1/objects/x"]
    {
        let reply = server.send(Some(&key), "GET", path, None);
        assert_eq!(reply.status, 400, "{path}");
    }
    assert_eq!(server.get(&key, "/v1/nothing").status, 404);
}

#[test]
fn many_requests_at_once_are_slowed() {
    let server = TestServer::start_with(|config| {
        config.rate = 0.001;
        config.burst = 3.0;
    });
    let key = server.enrolled(&server.vault(1 << 30), Role::Device);
    let statuses: Vec<u16> = (0..4).map(|_| server.get(&key, "/v1/vault").status).collect();
    assert_eq!(statuses, [200, 200, 200, 429]);
}

#[test]
fn a_restart_counts_what_is_stored_and_clears_half_uploads() {
    let server = TestServer::start();
    let vault = server.vault(1 << 30);
    let key = server.enrolled(&vault, Role::Device);
    assert_eq!(server.put(&key, "objects", &name(30), &[1u8; 100]).status, 201);
    assert_eq!(server.put(&key, "manifests", "m", &[1u8; 10]).status, 201);
    std::fs::write(server.data.join("tmp").join("half-written"), b"junk").unwrap();

    let reopened = backup_server::store::Store::open(&server.data).unwrap();
    let usage = reopened.usage(&vault);
    assert_eq!((usage.bytes, usage.objects, usage.manifests), (110, 1, 1));
    assert!(server.tmp_is_empty());
}

// The device's whole path, with backup-crypto doing what backupd will (#144, #146).

/// Argon2 settings for tests; the real ones take about a second.
const FAST_KDF: backup_crypto::KdfParams =
    backup_crypto::KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };

/// Set a device up as backupd will: a recovery code, a vault key wrapped under it in the
/// key file on the server, and the code's signing key enrolled. Returns the code's words.
fn set_up_device(server: &TestServer, vault: &str) -> (String, backup_crypto::VaultKey) {
    let code = backup_crypto::RecoveryCode::generate();
    let vault_key = backup_crypto::VaultKey::generate();
    let key = code.signing_key();
    let invite = server.invite(vault, Role::Device, 3600);
    assert_eq!(server.enrol(&key, &invite, "pi").status, 201);
    let key_file = backup_crypto::KeyFile::seal(&vault_key, &code, FAST_KDF, backup_server::now()).to_json();
    assert_eq!(server.put(&key, "manifests", &code.key_file_name(), &key_file).status, 201);
    (code.words().join(" "), vault_key)
}

/// Encrypt and upload a blob as a device does; returns its object name.
fn upload_blob(
    server: &TestServer,
    key: &SigningKey,
    vault_key: &backup_crypto::VaultKey,
    blob: &[u8],
) -> String {
    use backup_crypto::{ObjectKind, encrypt, encrypted_len, object_name};
    let mut hasher = protocol::sha256::Sha256::default();
    hasher.update(blob);
    let name = object_name(vault_key, ObjectKind::Blob, &hasher.digest());
    let mut sealed = Vec::new();
    encrypt(vault_key, ObjectKind::Blob, &name, blob, &mut sealed).unwrap();
    assert_eq!(sealed.len() as u64, encrypted_len(blob.len() as u64));
    assert_eq!(server.put(key, "objects", &name, &sealed).status, 201);
    name
}

/// What a fresh card does with the words: sign in, fetch and open the key file.
fn restore_vault_key(server: &TestServer, words: &str) -> Result<(SigningKey, backup_crypto::VaultKey), u16> {
    let code = backup_crypto::RecoveryCode::parse(words).unwrap();
    let key = code.signing_key();
    let reply = server.get(&key, &format!("/v1/manifests/{}", code.key_file_name()));
    if reply.status != 200 {
        return Err(reply.status);
    }
    let vault_key = backup_crypto::KeyFile::from_json(&reply.body).unwrap().open(&code).unwrap();
    Ok((key, vault_key))
}

fn download_blob(
    server: &TestServer,
    key: &SigningKey,
    vault_key: &backup_crypto::VaultKey,
    name: &str,
) -> Vec<u8> {
    let reply = server.get(key, &format!("/v1/objects/{name}"));
    assert_eq!(reply.status, 200);
    let mut plain = Vec::new();
    backup_crypto::decrypt(vault_key, backup_crypto::ObjectKind::Blob, name, &reply.body[..], &mut plain)
        .unwrap();
    plain
}

#[test]
fn a_fresh_card_restores_with_only_the_words_and_the_address() {
    let server = TestServer::start_with(|config| config.max_object = 8 << 20);
    let vault = server.vault(10 << 30);
    let (words, vault_key) = set_up_device(&server, &vault);
    // Three 1 MiB chunks and a bit.
    let blob: Vec<u8> = (0..3_200_000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
    let device_key = backup_crypto::RecoveryCode::parse(&words).unwrap().signing_key();
    let name = upload_blob(&server, &device_key, &vault_key, &blob);

    // What the server holds isn't the blob, nor named after it.
    let stored =
        std::fs::read(server.data.join("vaults").join(&vault).join("objects").join(&name[..2]).join(&name))
            .unwrap();
    assert!(!stored.windows(32).any(|w| w == &blob[100_000..100_032]), "plaintext on the server");
    assert_ne!(name, protocol::sha256::hex(&blob));

    // A new card: nothing but the words (typed loosely) and the server.
    let typed = words.split(' ').map(|w| w[..w.len().min(4)].to_uppercase()).collect::<Vec<_>>().join("  ");
    let (key, restored) = restore_vault_key(&server, &typed).unwrap();
    assert!(download_blob(&server, &key, &restored, &name) == blob, "the blob came back changed");

    // The wrong words open nothing: their key was never enrolled.
    let stranger = backup_crypto::RecoveryCode::generate().words().join(" ");
    assert_eq!(restore_vault_key(&server, &stranger).err(), Some(401));
}

#[test]
fn a_new_recovery_code_keeps_the_data_and_retires_the_old_one() {
    let server = TestServer::start();
    let vault = server.vault(10 << 30);
    let (old_words, vault_key) = set_up_device(&server, &vault);
    let old_key = backup_crypto::RecoveryCode::parse(&old_words).unwrap().signing_key();
    let name = upload_blob(&server, &old_key, &vault_key, b"a photo, say");

    // Change the code: wrap the same vault key under the new one, upload that key
    // file, then move the credential to the new code's key.
    let new_code = backup_crypto::RecoveryCode::generate();
    let next_key = new_code.signing_key();
    let key_file =
        backup_crypto::KeyFile::seal(&vault_key, &new_code, FAST_KDF, backup_server::now()).to_json();
    assert_eq!(server.put(&old_key, "manifests", &new_code.key_file_name(), &key_file).status, 201);

    // A proof signed by some other key is refused.
    let other = auth::rotation_body(&old_key.verifying_key(), &new_key());
    let other: serde_json::Value = serde_json::from_slice(&other).unwrap();
    let forged = serde_json::json!({"new_key": hex::encode(next_key.verifying_key().as_bytes()), "proof": other["proof"]});
    let reply = server.send(Some(&old_key), "POST", "/v1/rotate", Some(forged.to_string().as_bytes()));
    assert_eq!(reply.status, 403);

    let body = auth::rotation_body(&old_key.verifying_key(), &next_key);
    let reply = server.send(Some(&old_key), "POST", "/v1/rotate", Some(&body));
    assert_eq!(reply.status, 200, "{}", String::from_utf8_lossy(&reply.body));

    // The old code's key is retired: it can't even fetch its own key file now.
    assert_eq!(server.get(&old_key, "/v1/vault").status, 401);
    assert_eq!(restore_vault_key(&server, &old_words).err(), Some(401));
    // The new code restores everything, uploaded before the change.
    let (key, restored) = restore_vault_key(&server, &new_code.words().join(" ")).unwrap();
    assert_eq!(download_blob(&server, &key, &restored, &name), b"a photo, say");
    let info = server.get(&key, "/v1/vault").json();
    assert_eq!(
        (info["vault"].as_str(), info["credential"]["role"].as_str()),
        (Some(vault.as_str()), Some("device"))
    );

    // Rotating onto a key that's already enrolled is refused.
    let admin = server.enrolled(&vault, Role::Admin);
    let body = auth::rotation_body(&next_key.verifying_key(), &admin);
    assert_eq!(server.send(Some(&next_key), "POST", "/v1/rotate", Some(&body)).status, 409);
}

#[test]
fn a_device_leaves_and_its_key_is_refused() {
    let server = TestServer::start();
    let vault = server.vault(1 << 30);
    let (phone, pi) = (server.enrolled(&vault, Role::Device), server.enrolled(&vault, Role::Device));
    assert_eq!(server.put(&phone, "objects", &name(3), b"from the phone").status, 201);
    assert_eq!(server.send(Some(&phone), "POST", "/v1/leave", Some(b"")).status, 200);
    assert_eq!(server.get(&phone, "/v1/vault").status, 401);
    assert_eq!(server.send(Some(&phone), "POST", "/v1/leave", Some(b"")).status, 401);
    // Only itself: the others stay, and have what it stored.
    assert_eq!(server.get(&pi, &format!("/v1/objects/{}", name(3))).body, b"from the phone");
}

#[test]
fn a_connection_stays_usable_after_an_upload_of_a_name_already_there() {
    // The server answers "already there" without the body. A client that sends the
    // body late, as a loaded CI runner's can, must still find the connection open
    // for its next request, which ureq's pool reuses.
    let server = TestServer::start();
    let vault = server.vault(1 << 30);
    let key = server.enrolled(&vault, Role::Device);
    let bytes = b"first bytes".to_vec();
    assert_eq!(server.put(&key, "objects", &name(7), &bytes).status, 201);

    let path = format!("/v1/objects/{}", name(7));
    let again = b"other bytes";
    let mut stream = TcpStream::connect(&server.addr).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut head =
        format!("PUT {path} HTTP/1.1\r\nHost: {}\r\nContent-Length: {}\r\n", server.addr, again.len());
    for (name, value) in auth::sign(&key, "PUT", &path, backup_server::now(), &protocol::sha256::hex(again)) {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    stream.write_all(again).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let get = format!("GET /v1/status HTTP/1.1\r\nHost: {}\r\n\r\n", server.addr);
    let _ = stream.write_all(get.as_bytes());
    let mut seen = Vec::new();
    let mut buf = [0u8; 4096];
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => seen.extend_from_slice(&buf[..n]),
        }
        if String::from_utf8_lossy(&seen).matches("HTTP/1.1 ").count() >= 2 {
            break;
        }
    }
    let text = String::from_utf8_lossy(&seen);
    let replies = text.matches("HTTP/1.1 ").count();
    let closes = text.to_ascii_lowercase().contains("connection: close");
    assert!(replies == 2 || closes, "the connection closed after the first reply without saying so:\n{text}");
}

/// Ask for object `n` to go.
fn ask(server: &TestServer, key: &SigningKey, n: u8) -> Reply {
    server.send(Some(key), "PUT", &format!("/v1/removals/{}", name(n)), Some(b""))
}

/// Ask for `body` to take object `n`'s place, made from the replacement `over`.
fn replace(server: &TestServer, key: &SigningKey, n: u8, body: &[u8], over: &[u8]) -> Reply {
    let over = if over.is_empty() { String::new() } else { protocol::sha256::hex(over) };
    server.send(Some(key), "PUT", &format!("/v1/removals/{}?over={over}", name(n)), Some(body))
}

fn object(server: &TestServer, key: &SigningKey, n: u8) -> Option<Vec<u8>> {
    let got = server.get(key, &format!("/v1/objects/{}", name(n)));
    (got.status == 200).then_some(got.body)
}

fn removal(server: &TestServer, key: &SigningKey, n: u8) -> serde_json::Value {
    server.get(key, &format!("/v1/removals/{}", name(n))).json()
}

#[test]
fn an_object_a_device_asks_to_remove_stays_30_days() {
    let server = TestServer::start_with(|c| c.sweep_every = Duration::from_millis(50));
    let vault = server.vault(1 << 30);
    let key = server.enrolled(&vault, Role::Device);
    server.put(&key, "objects", &name(1), b"a video");

    let asked = ask(&server, &key, 1).json();
    let days = (asked["due"].as_u64().unwrap() - backup_server::now()) as f64 / 86_400.0;
    assert!((29.9..=30.0).contains(&days), "{days}");
    assert_eq!(ask(&server, &key, 1).json()["due"], asked["due"], "asking again changes nothing");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(object(&server, &key, 1).unwrap(), b"a video", "still there, after some sweeps");

    // It's still no way to delete at once, or to touch a manifest or another vault.
    let path = format!("/v1/objects/{}", name(1));
    assert_eq!(server.send(Some(&key), "DELETE", &path, None).status, 403);
    server.put(&key, "manifests", "backup-1", b"list");
    assert_eq!(server.send(Some(&key), "PUT", "/v1/removals/backup-1", Some(b"")).status, 400);
    let stranger = server.enrolled(&server.vault(1 << 30), Role::Device);
    assert_eq!(ask(&server, &stranger, 1).json()["stored"], false);
    assert_eq!(ask(&server, &key, 9).json()["stored"], false);
    assert!(server.audit().iter().any(|e| e["action"] == "ask-removal" && e["outcome"] == "delete"));
}

#[test]
fn when_the_wait_is_over_it_goes_and_uploading_it_again_brings_it_back() {
    let server = TestServer::start_with(|c| {
        c.sweep_every = Duration::from_millis(50);
        c.removal_wait = Duration::from_secs(1);
    });
    let vault = server.vault(1 << 30);
    let key = server.enrolled(&vault, Role::Device);
    let other = server.enrolled(&vault, Role::Device);
    for n in [1, 2] {
        server.put(&key, "objects", &name(n), b"a video");
        ask(&server, &key, n);
    }
    // Another device still needs the second.
    assert_eq!(server.put(&other, "objects", &name(2), b"a video").json()["stored"], false);
    assert_eq!(removal(&server, &key, 2)["pending"], serde_json::json!([]));

    wait_until("the first to go", || object(&server, &key, 1).is_none());
    std::thread::sleep(Duration::from_millis(1200));
    assert!(object(&server, &key, 2).is_some(), "the second stays");
    wait_until("it to be listed", || removal(&server, &key, 1)["removed"]["replaced"] == false);
    assert_eq!(server.get(&key, "/v1/vault").json()["used"], 7, "its room is free");
    assert!(server.audit().iter().any(|e| e["action"] == "remove" && e["outcome"] == "deleted"));

    assert_eq!(server.put(&key, "objects", &name(1), b"a video").status, 201);
    assert!(removal(&server, &key, 1).get("removed").is_none());
}

#[test]
fn replacements_wait_in_line_and_build_on_each_other() {
    let server = TestServer::start_with(|c| {
        c.sweep_every = Duration::from_millis(50);
        c.removal_wait = Duration::from_secs(2);
    });
    let vault = server.vault(40);
    let key = server.enrolled(&vault, Role::Device);
    server.put(&key, "objects", &name(1), b"one two three");
    assert_eq!(replace(&server, &key, 1, b"too short", b"").status, 400);
    assert_eq!(replace(&server, &key, 1, b"one ___ three", b"").status, 200);
    let waiting = format!("/v1/removals/{}/replacement", name(1));
    assert_eq!(server.get(&key, &waiting).body, b"one ___ three");

    // One made without the first would undo it.
    assert_eq!(replace(&server, &key, 1, b"___ two three", b"").status, 409);
    assert_eq!(replace(&server, &key, 1, b"___ ___ three", b"one ___ three").status, 200);
    assert_eq!(replace(&server, &key, 1, b"___ ___ _____", b"___ ___ three").status, 507, "over quota");
    assert_eq!(object(&server, &key, 1).unwrap(), b"one two three");

    wait_until("both to be done", || object(&server, &key, 1).unwrap() == b"___ ___ three");
    wait_until("it to be listed", || removal(&server, &key, 1)["removed"]["replaced"] == true);
    assert_eq!(server.get(&key, &waiting).status, 404);
    assert!(server.tmp_is_empty());
}

#[test]
fn revoking_a_device_calls_off_what_it_asked_for() {
    let server = TestServer::start();
    let vault = server.vault(1 << 30);
    let (stolen, mine) = (server.enrolled(&vault, Role::Device), server.enrolled(&vault, Role::Device));
    for n in 1..=4 {
        server.put(&mine, "objects", &name(n), b"abc");
    }
    ask(&server, &stolen, 1);
    ask(&server, &mine, 2);
    replace(&server, &mine, 3, b"ab_", b"");
    replace(&server, &stolen, 3, b"a__", b"ab_");
    ask(&server, &stolen, 4);

    let command = |args: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_backup-server"))
            .arg("--data")
            .arg(&server.data)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };
    assert!(command(&["removals", &vault]).contains("4 objects to go"));
    let said = command(&["revoke", &hex::encode(stolen.verifying_key().as_bytes())]);
    assert!(said.contains("3 objects it asked to have removed stay"), "{said}");
    let pending = |n| removal(&server, &mine, n)["pending"].as_array().unwrap().len();
    assert_eq!([pending(1), pending(2), pending(3), pending(4)], [0, 1, 1, 0]);

    assert!(command(&["keep", &vault, "all"]).contains("2 objects stay"));
    assert!(command(&["removals", &vault]).contains("0 objects to go"));
}
