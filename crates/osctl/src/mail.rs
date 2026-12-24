//! `osctl mail ...`: drive maild, and sign in to Gmail.
//!
//! `login` with no `--client` asks maild to sign in on the device: it opens
//! Google's sign-in in the device's Web app and waits for the user there.
//!
//! `login --client FILE` runs Google's sign-in for an installed app on this computer: it opens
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
use protocol::google_oauth::{
    TOKEN_URL, answer_page, auth_url, b64url, client_from, random, redirect_code, refresh_token, token_form,
};
use protocol::mail::{ConnectParams, MailStatus, SERVICE, method};
use serde_json::Value;

/// What to do.
#[derive(Debug, PartialEq)]
pub enum Mail {
    Status,
    Sync,
    /// Sign in with the OAuth client in `client` here, in this computer's
    /// browser; print the result, or connect. With no client, maild signs in on
    /// the device, in its Web app.
    Login {
        client: Option<String>,
        print: bool,
    },
    /// Connect with a client and token read from standard input (`login --print`'s output).
    Connect,
    Disconnect,
    /// How many emails use each CSS feature the renderer leaves out (maild's
    /// counts-only tally).
    Css,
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
        "login" => {
            let client = flag("client");
            let print = flag("print").is_some_and(|v| v == "yes" || v == "true");
            if print && client.is_none() {
                return Err(
                    "mail login --print needs --client FILE (a Desktop app OAuth client's JSON)".into()
                );
            }
            Mail::Login { client, print }
        }
        "connect" => Mail::Connect,
        "disconnect" => Mail::Disconnect,
        "css" => Mail::Css,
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
        let _ = stream.write_all(answer_page(page).as_bytes());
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
    let form = token_form(&code, &client_id, &client_secret, &redirect, &verifier);
    let mut resp = agent.post(TOKEN_URL).send_form(form).map_err(|e| format!("can't reach Google: {e}"))?;
    let status = resp.status().as_u16();
    let body = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let refresh_token = refresh_token(status, &body)?;
    Ok(ConnectParams { client_id, client_secret, refresh_token })
}

/// What a status says, on one line.
fn line(s: &MailStatus) -> String {
    // The address is known from the first sync on; before that, it's
    // signed in all the same.
    let account = s.account.as_deref().unwrap_or("mail");
    match s.state {
        protocol::mail::MailState::SignedOut => "signed out (osctl mail login, or Settings, signs in)".into(),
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
    let Mail::Login { client: Some(client), .. } = what else { return Err("that needs the bus".into()) };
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
        Mail::Login { client: None, .. } => {
            writeln!(out, "Opening Google's sign-in in the Web app on the device; sign in there.")
                .map_err(w)?;
            out.flush().map_err(w)?;
            let wait = std::time::Duration::from_secs(protocol::mail::LOGIN_TIMEOUT_SECS + 30);
            let v = bus
                .request_timeout(SERVICE, method::LOGIN, serde_json::json!({}), wait)
                .await
                .map_err(|e| e.to_string())?;
            let s: MailStatus = serde_json::from_value(v).map_err(|e| e.to_string())?;
            writeln!(out, "signed in; {}", line(&s)).map_err(w)
        }
        Mail::Login { client: Some(client), print } => {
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
        Mail::Css => {
            let q = serde_json::json!({"type": "MailCssTally", "limit": 1});
            let docs = bus
                .request(protocol::db::SERVICE, protocol::db::method::QUERY, q)
                .await
                .map_err(|e| e.to_string())?;
            let tally = docs.get("docs").and_then(|d| d.get(0)).and_then(|d| d.get("data"));
            for l in tally_lines(tally) {
                writeln!(out, "{l}").map_err(w)?;
            }
            Ok(())
        }
    }
}

/// The CSS tally's document (its data) as lines: since when, how many
/// emails, then each feature, the most used first, with its count and share.
pub fn tally_lines(tally: Option<&Value>) -> Vec<String> {
    let Some(t) = tally else {
        return vec!["no emails counted yet (maild counts each new email with HTML)".into()];
    };
    let emails = t.get("emails").and_then(Value::as_u64).unwrap_or(0);
    let since = t.get("since").and_then(Value::as_i64).map(date).unwrap_or_else(|| "?".into());
    let mut out = vec![format!("{emails} emails with HTML since {since}"), String::new()];
    let mut rows: Vec<(u64, &str)> = t
        .get("features")
        .and_then(Value::as_object)
        .map(|m| m.iter().filter_map(|(k, v)| Some((v.as_u64()?, k.as_str()))).collect())
        .unwrap_or_default();
    rows.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    // Properties that change nothing in a mail reader go last, apart.
    let (none, drawn): (Vec<_>, Vec<_>) =
        rows.into_iter().partition(|(_, f)| protocol::mail::css_no_effect(f));
    let row = |(n, f): (u64, &str)| {
        let share = if emails > 0 { n as f64 * 100.0 / emails as f64 } else { 0.0 };
        format!("{n:>7}  {share:>4.0}%  {f}")
    };
    out.push(format!("{:>7}  {:>5}  feature left out", "emails", "share"));
    out.extend(drawn.into_iter().map(row));
    if !none.is_empty() {
        out.push(String::new());
        out.push(format!("{:>7}  {:>5}  no effect in a mail reader", "emails", "share"));
        out.extend(none.into_iter().map(row));
    }
    out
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
            Ok(Mail::Login { client: Some("c.json".into()), print: true })
        );
        assert_eq!(parse("login", &[], &[]), Ok(Mail::Login { client: None, print: false }));
        assert!(parse("login", &[], &flags(&[("print", "yes")])).unwrap_err().contains("--client"));
        assert!(parse("sync", &[], &flags(&[("client", "x")])).is_err());
        assert!(parse("fly", &[], &[]).is_err());
        assert!(Mail::Login { client: Some(String::new()), print: true }.offline());
        assert!(!Mail::Status.offline());
    }

    #[test]
    fn the_css_tally_reads_most_used_first() {
        assert_eq!(parse("css", &[], &[]), Ok(Mail::Css));
        assert!(parse("css", &["x".into()], &[]).is_err());
        assert!(tally_lines(None)[0].contains("no emails counted yet"));
        let t = serde_json::json!({
            "since": 1_765_497_600_000_i64,
            "emails": 40,
            "features": {"property `text-shadow`": 4, "property `box-shadow`": 10, "value `width: calc()`": 4,
                "property `-webkit-text-size-adjust`": 30, "property `mso-hide`": 12}
        });
        let lines = tally_lines(Some(&t));
        assert_eq!(lines[0], "40 emails with HTML since 2025-12-12");
        assert_eq!(
            &lines[3..],
            [
                "     10    25%  property `box-shadow`",
                "      4    10%  property `text-shadow`",
                "      4    10%  value `width: calc()`",
                "",
                " emails  share  no effect in a mail reader",
                "     30    75%  property `-webkit-text-size-adjust`",
                "     12    30%  property `mso-hide`",
            ]
        );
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
}
