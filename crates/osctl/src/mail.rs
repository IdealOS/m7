//! `osctl mail ...`: drive maild, and sign in to Gmail.
//!
//! `login` runs Google's sign-in for an installed app on this computer: it opens
//! the browser at Google's consent page, takes the answer on a loopback port
//! (`http://127.0.0.1:PORT`), exchanges the code for a refresh token (with PKCE,
//! so the code is no use to anyone who sees it), and hands the client and token
//! to maild, which keeps them in secretsd. With `--print yes` it prints them as
//! JSON instead, for a device without a browser:
//!
//! ```text
//! osctl mail login --client client.json --print yes | ssh root@pi osctl mail connect
//! ```
//!
//! The client file is the JSON Google Cloud gives for an OAuth client of type
//! "Desktop app".

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::time::Duration;

use bus_client::Client;
use protocol::mail::{ConnectParams, MailStatus, SERVICE, method};
use protocol::sha256::Sha256;
use serde_json::Value;

const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
/// Gmail (read, label, archive, trash, send), the contacts (read and write) and the calendars,
/// as maild uses them (`maild::google::SCOPE`).
const SCOPE: &str = "https://www.googleapis.com/auth/gmail.modify https://www.googleapis.com/auth/contacts \
                     https://www.googleapis.com/auth/calendar";

/// What to do.
#[derive(Debug, PartialEq)]
pub enum Mail {
    Status,
    Sync,
    /// Sign in with the OAuth client in `client`; print the result, or connect.
    Login {
        client: String,
        print: bool,
    },
    /// Connect with a client and token read from standard input (`login --print`'s output).
    Connect,
    Disconnect,
    /// Fetch older mail (back to `since`, ms since the epoch, or the last `days`
    /// days), or stop.
    Backfill {
        on: bool,
        since: Option<i64>,
        days: Option<u32>,
    },
}

impl Mail {
    /// Whether it runs without the bus (signing in to print the result).
    pub fn offline(&self) -> bool {
        matches!(self, Mail::Login { print: true, .. })
    }
}

/// `osctl mail SUB ARGS...`.
pub fn parse(sub: &str, positional: &[String], flags: &[(String, String)]) -> Result<Mail, String> {
    let flag = |name: &str| flags.iter().find(|(f, _)| f == name).map(|(_, v)| v.clone());
    let allowed: &[&str] = match sub {
        "login" => &["client", "print"],
        "backfill" => &["since", "days"],
        _ => &[],
    };
    if let Some((f, _)) = flags.iter().find(|(f, _)| !allowed.contains(&f.as_str())) {
        return Err(format!("mail {sub} has no --{f}"));
    }
    if sub == "backfill" {
        let on = match positional {
            [v] if v == "on" => true,
            [v] if v == "off" => false,
            _ => return Err("mail backfill takes on or off".into()),
        };
        let since = flag("since").map(|d| day(&d)).transpose()?;
        let days = match flag("days") {
            Some(d) => Some(d.parse::<u32>().ok().filter(|n| *n > 0).ok_or("--days takes a number of days")?),
            None => None,
        };
        if since.is_some() && days.is_some() {
            return Err("mail backfill takes --since or --days, not both".into());
        }
        return Ok(Mail::Backfill { on, since, days });
    }
    if !positional.is_empty() {
        return Err(format!("mail {sub} takes no arguments"));
    }
    Ok(match sub {
        "status" => Mail::Status,
        "sync" => Mail::Sync,
        "login" => Mail::Login {
            client: flag("client")
                .ok_or("mail login needs --client FILE (a Desktop app OAuth client's JSON)")?,
            print: flag("print").is_some_and(|v| v == "yes" || v == "true"),
        },
        "connect" => Mail::Connect,
        "disconnect" => Mail::Disconnect,
        other => return Err(format!("unknown mail subcommand {other}")),
    })
}

/// Midnight UTC at the start of `date` (YYYY-MM-DD), in ms since the epoch.
pub fn day(date: &str) -> Result<i64, String> {
    let bad = || format!("{date} isn't a date (YYYY-MM-DD)");
    let parts: Vec<i64> = date.split('-').map(|p| p.parse().map_err(|_| bad())).collect::<Result<_, _>>()?;
    let [y, m, d] = parts[..] else { return Err(bad()) };
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return Err(bad());
    }
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Ok((era * 146_097 + doe - 719_468) * 86_400_000)
}

/// A size in bytes, briefly: "184 MB".
fn size(bytes: u64) -> String {
    match bytes {
        b if b < 1024 => format!("{b} B"),
        b if b < 1024 * 1024 => format!("{} KB", b / 1024),
        b if b < 1024 * 1024 * 1024 => format!("{:.0} MB", b as f64 / 1048576.0),
        b => format!("{:.1} GB", b as f64 / 1073741824.0),
    }
}

/// The date of `ms` (since the epoch, UTC): "2026-10-29".
fn date(ms: i64) -> String {
    let z = ms.div_euclid(86_400_000) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// What the account's document says is stored, and how far back: a line, or
/// none before a sync.
pub fn stored_line(account: &Value) -> Option<String> {
    let data = account.get("data")?;
    let stored = data.get("stored")?;
    let emails = stored.get("emails")?.as_u64()?;
    let bytes = stored.get("bytes").and_then(Value::as_u64).unwrap_or(0);
    let b = data.get("backfill");
    let flag = |k: &str| b.and_then(|b| b.get(k)) == Some(&Value::Bool(true));
    let back = match b.and_then(|b| b.get("before")).and_then(Value::as_i64) {
        Some(t) if flag("done") => format!("back to {}, all of it", date(t)),
        Some(t) if flag("off") => format!("back to {}; older mail isn't fetched", date(t)),
        Some(t) => format!("back to {}, fetching older mail", date(t)),
        None => String::new(),
    };
    Some(format!("{emails} emails stored, {}{}{back}", size(bytes), if back.is_empty() { "" } else { ", " }))
}

/// The client id and secret in Google's client file (`{"installed": {...}}`).
pub fn client_from(json: &str) -> Result<(String, String), String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("the client file isn't JSON: {e}"))?;
    let c = v.get("installed").or_else(|| v.get("web")).unwrap_or(&v);
    let get = |k: &str| c.get(k).and_then(Value::as_str).map(str::to_owned);
    match (get("client_id"), get("client_secret")) {
        (Some(id), Some(secret)) => Ok((id, secret)),
        _ => Err("the client file has no client_id and client_secret".into()),
    }
}

/// `text` for a URL: everything but letters, digits and `-._~` as `%XX`.
fn enc(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// A URL query value decoded: `%XX` and `+`.
fn dec(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Base64, URL-safe, without padding.
fn b64url(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..=chunk.len() {
            out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

/// PKCE's challenge for `verifier`: its SHA-256, in URL-safe base64.
pub fn challenge(verifier: &str) -> String {
    let mut h = Sha256::default();
    h.update(verifier.as_bytes());
    b64url(&h.digest())
}

/// Google's consent page for `client_id`, answering to `redirect`.
pub fn auth_url(client_id: &str, redirect: &str, verifier: &str, state: &str) -> String {
    let params = [
        ("client_id", client_id),
        ("redirect_uri", redirect),
        ("response_type", "code"),
        ("scope", SCOPE),
        ("access_type", "offline"),
        ("prompt", "consent"),
        ("code_challenge", &challenge(verifier)),
        ("code_challenge_method", "S256"),
        ("state", state),
    ];
    let query: Vec<String> = params.iter().map(|(k, v)| format!("{k}={}", enc(v))).collect();
    format!("{AUTH_URL}?{}", query.join("&"))
}

/// What a request to the loopback port says: `Ok(Some(code))` for Google's
/// answer with `state`, `Ok(None)` for anything else (the browser asking for an
/// icon), `Err` for a refusal or the wrong state.
pub fn redirect_code(request_line: &str, state: &str) -> Result<Option<String>, String> {
    let target = request_line.split_whitespace().nth(1).unwrap_or("");
    let Some((path, query)) = target.split_once('?') else { return Ok(None) };
    if path != "/" {
        return Ok(None);
    }
    let get = |key: &str| {
        query.split('&').find_map(|kv| kv.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| dec(v)))
    };
    if let Some(e) = get("error") {
        return Err(format!("Google said no: {e}"));
    }
    if get("state").as_deref() != Some(state) {
        return Err("the answer isn't to this sign-in (its state differs)".into());
    }
    get("code").map(Some).ok_or_else(|| "Google's answer has no code".into())
}

fn random(n: usize) -> Result<Vec<u8>, String> {
    let mut bytes = vec![0; n];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|e| format!("no randomness: {e}"))?;
    Ok(bytes)
}

/// Sign in with the client in file `client`: the client and a refresh token.
fn login(client: &str) -> Result<ConnectParams, String> {
    let text = std::fs::read_to_string(client).map_err(|e| format!("{client}: {e}"))?;
    let (client_id, client_secret) = client_from(&text)?;
    let verifier = b64url(&random(48)?);
    let state = b64url(&random(16)?);
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("no loopback port: {e}"))?;
    let redirect = format!("http://127.0.0.1:{}", listener.local_addr().map_err(|e| e.to_string())?.port());
    let url = auth_url(&client_id, &redirect, &verifier, &state);
    eprintln!("Opening Google's sign-in in your browser. If it doesn't open, visit:\n\n{url}\n");
    let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let _ = std::process::Command::new(opener).arg(&url).spawn();

    let code = loop {
        let (mut stream, _) = listener.accept().map_err(|e| e.to_string())?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let mut line = String::new();
        let _ = BufReader::new(&stream).read_line(&mut line);
        let answer = redirect_code(&line, &state);
        let page = match &answer {
            Ok(Some(_)) => "Signed in. You can close this tab and go back to the terminal.",
            Ok(None) => "",
            Err(_) => "Signing in didn't work; the terminal says why.",
        };
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n\
             <!doctype html><title>idealos</title><p style=\"font: 16px sans-serif\">{page}</p>"
        );
        match answer {
            Ok(Some(code)) => break code,
            Ok(None) => continue,
            Err(e) => return Err(e),
        }
    };

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(60)))
        .build()
        .into();
    let form = [
        ("code", code.as_str()),
        ("client_id", client_id.as_str()),
        ("client_secret", client_secret.as_str()),
        ("redirect_uri", redirect.as_str()),
        ("grant_type", "authorization_code"),
        ("code_verifier", verifier.as_str()),
    ];
    let mut resp = agent.post(TOKEN_URL).send_form(form).map_err(|e| format!("can't reach Google: {e}"))?;
    let status = resp.status().as_u16();
    let body = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    if status != 200 {
        let why = v
            .get("error_description")
            .or(v.get("error"))
            .and_then(Value::as_str)
            .unwrap_or("no reason given");
        return Err(format!("Google wouldn't give a token ({status}): {why}"));
    }
    let refresh_token = v.get("refresh_token").and_then(Value::as_str).ok_or(
        "Google gave no refresh token. Remove the app at myaccount.google.com/permissions and sign in again",
    )?;
    Ok(ConnectParams { client_id, client_secret, refresh_token: refresh_token.into() })
}

/// What a status says, on one line.
fn line(s: &MailStatus) -> String {
    let account = s.account.as_deref().unwrap_or("no account");
    match s.state {
        protocol::mail::MailState::SignedOut => "signed out (osctl mail login signs in)".into(),
        protocol::mail::MailState::Syncing => match &s.progress {
            Some(p) => match p.total {
                Some(total) => format!("{account}: syncing, {} of {total}", p.done),
                None => format!("{account}: syncing, {}", p.done),
            },
            None => format!("{account}: syncing"),
        },
        protocol::mail::MailState::Idle => format!("{account}: up to date"),
        protocol::mail::MailState::Error => {
            format!("{account}: the last sync failed: {}", s.message.as_deref().unwrap_or("?"))
        }
    }
}

/// Run what needs no bus: sign in and print the client and token.
pub fn run_offline(what: Mail, out: &mut impl Write) -> Result<(), String> {
    let Mail::Login { client, .. } = what else { return Err("that needs the bus".into()) };
    let tokens = login(&client)?;
    writeln!(out, "{}", serde_json::to_string(&tokens).expect("serializes")).map_err(|e| e.to_string())
}

pub async fn run(bus: &Client, what: Mail, out: &mut impl Write) -> Result<(), String> {
    let w = |e: std::io::Error| e.to_string();
    let call =
        async |m: &str, params: Value| bus.request(SERVICE, m, params).await.map_err(|e| e.to_string());
    let connect = async |tokens: ConnectParams| -> Result<MailStatus, String> {
        let v = call(method::CONNECT, serde_json::to_value(tokens).expect("serializes")).await?;
        serde_json::from_value(v).map_err(|e| e.to_string())
    };
    match what {
        Mail::Status => {
            let s: MailStatus = serde_json::from_value(call(method::STATUS, Value::Null).await?)
                .map_err(|e| e.to_string())?;
            writeln!(out, "{}", line(&s)).map_err(w)?;
            // How much is stored: in the account's document, which apps read too.
            let q = serde_json::json!({"type": "MailAccount", "limit": 1});
            let docs = bus
                .request(protocol::db::SERVICE, protocol::db::method::QUERY, q)
                .await
                .map_err(|e| e.to_string())?;
            if let Some(l) = docs.get("docs").and_then(|d| d.get(0)).and_then(stored_line) {
                writeln!(out, "{l}").map_err(w)?;
            }
            Ok(())
        }
        Mail::Backfill { on, since, days } => {
            call(method::BACKFILL, serde_json::json!({"on": on, "since": since, "days": days})).await?;
            let to = match (since, days) {
                (Some(t), _) => format!("back to {}", date(t)),
                (None, Some(d)) => format!("keeping the last {d} days"),
                (None, None) => "all of it".into(),
            };
            writeln!(
                out,
                "{}",
                if on { format!("fetching older mail, {to}") } else { "not fetching older mail".into() }
            )
            .map_err(w)
        }
        Mail::Sync => {
            call(method::SYNC, Value::Null).await?;
            writeln!(out, "syncing").map_err(w)
        }
        Mail::Login { client, print } => {
            let tokens = login(&client)?;
            if print {
                return writeln!(out, "{}", serde_json::to_string(&tokens).expect("serializes")).map_err(w);
            }
            let s = connect(tokens).await?;
            writeln!(out, "signed in; {}", line(&s)).map_err(w)
        }
        Mail::Connect => {
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text).map_err(w)?;
            let tokens: ConnectParams = serde_json::from_str(text.trim())
                .map_err(|e| format!("standard input isn't osctl mail login's JSON: {e}"))?;
            let s = connect(tokens).await?;
            writeln!(out, "connected; {}", line(&s)).map_err(w)
        }
        Mail::Disconnect => {
            call(method::DISCONNECT, Value::Null).await?;
            writeln!(out, "signed out").map_err(w)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mail_commands_parse() {
        let flags =
            |f: &[(&str, &str)]| f.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        assert_eq!(parse("status", &[], &[]), Ok(Mail::Status));
        assert_eq!(
            parse("login", &[], &flags(&[("client", "c.json"), ("print", "yes")])),
            Ok(Mail::Login { client: "c.json".into(), print: true })
        );
        assert!(parse("login", &[], &[]).unwrap_err().contains("--client"));
        assert!(parse("sync", &[], &flags(&[("client", "x")])).is_err());
        assert!(parse("fly", &[], &[]).is_err());
        assert!(Mail::Login { client: String::new(), print: true }.offline());
        assert!(!Mail::Status.offline());
    }

    #[test]
    fn backfill_and_the_stored_line() {
        let flags =
            |f: &[(&str, &str)]| f.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        assert_eq!(
            parse("backfill", &["on".into()], &flags(&[("since", "2024-01-01")])),
            Ok(Mail::Backfill { on: true, since: Some(1_704_067_200_000), days: None })
        );
        assert_eq!(
            parse("backfill", &["off".into()], &[]),
            Ok(Mail::Backfill { on: false, since: None, days: None })
        );
        assert_eq!(
            parse("backfill", &["on".into()], &flags(&[("days", "365")])),
            Ok(Mail::Backfill { on: true, since: None, days: Some(365) })
        );
        assert!(parse("backfill", &["on".into()], &flags(&[("days", "0")])).is_err());
        assert!(
            parse("backfill", &["on".into()], &flags(&[("days", "30"), ("since", "2024-01-01")])).is_err()
        );
        assert!(parse("backfill", &[], &[]).is_err());
        assert!(day("2024-13-01").is_err() && day("soon").is_err());
        assert_eq!(date(day("2026-10-29").unwrap()), "2026-10-29");

        let account = |backfill: Value| serde_json::json!({"data": {"stored": {"emails": 2000, "bytes": 193_000_000u64}, "backfill": backfill}});
        let t = day("2026-10-29").unwrap();
        assert_eq!(
            stored_line(&account(serde_json::json!({"before": t}))).unwrap(),
            "2000 emails stored, 184 MB, back to 2026-10-29, fetching older mail"
        );
        assert_eq!(
            stored_line(&account(serde_json::json!({"before": t, "done": true}))).unwrap(),
            "2000 emails stored, 184 MB, back to 2026-10-29, all of it"
        );
        assert_eq!(stored_line(&serde_json::json!({"data": {}})), None);
    }

    #[test]
    fn the_client_file_and_googles_answer_are_read() {
        let file = r#"{"installed": {"client_id": "123.apps.googleusercontent.com", "client_secret": "GOCSPX-x",
                       "redirect_uris": ["http://localhost"]}}"#;
        assert_eq!(client_from(file), Ok(("123.apps.googleusercontent.com".into(), "GOCSPX-x".into())));
        assert!(client_from(r#"{"installed": {}}"#).is_err());

        let line = |q: &str| format!("GET /?{q} HTTP/1.1");
        assert_eq!(redirect_code(&line("state=s1&code=4%2F0Ab&scope=x"), "s1"), Ok(Some("4/0Ab".into())));
        assert_eq!(redirect_code("GET /favicon.ico HTTP/1.1", "s1"), Ok(None));
        assert!(redirect_code(&line("state=other&code=c"), "s1").unwrap_err().contains("state"));
        assert_eq!(
            redirect_code(&line("error=access_denied&state=s1"), "s1"),
            Err("Google said no: access_denied".into())
        );
    }

    #[test]
    fn the_consent_page_asks_with_pkce() {
        // RFC 7636's example: this verifier's S256 challenge.
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let url = auth_url("cid", "http://127.0.0.1:5000", "v", "st");
        assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?client_id=cid&redirect_uri=http%3A%2F%2F127.0.0.1%3A5000&"), "{url}");
        assert!(url.contains("scope=https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fgmail.modify"));
        assert!(
            url.contains("&access_type=offline&prompt=consent&")
                && url.contains("&code_challenge_method=S256&state=st")
        );
        assert_eq!(dec("a%20b+c%2"), "a b c%2");
    }
}
