//! `osctl jellyfin ...`: sign jellyfind in to a Jellyfin server, sync, sign out.
//!
//! `login ADDRESS USER` reads the password from standard input (not shown as
//! it's typed), so it never appears in the shell's history or the process list.

use std::io::Write;

use bus_client::Client;
use protocol::jellyfin::{SERVICE, Status, method};
use serde_json::{Value, json};

/// What to do.
#[derive(Debug, PartialEq)]
pub enum Jellyfin {
    Status,
    Sync,
    Login { address: String, user: String },
    Logout,
}

/// `osctl jellyfin SUB ARGS...`.
pub fn parse(sub: &str, positional: &[String], flags: &[(String, String)]) -> Result<Jellyfin, String> {
    if let Some((f, _)) = flags.first() {
        return Err(format!("jellyfin {sub} has no --{f}"));
    }
    match (sub, positional) {
        ("status", []) => Ok(Jellyfin::Status),
        ("sync", []) => Ok(Jellyfin::Sync),
        ("login", [address, user]) => Ok(Jellyfin::Login { address: address.clone(), user: user.clone() }),
        ("logout", []) => Ok(Jellyfin::Logout),
        ("status" | "sync" | "login" | "logout", _) => Err(format!("wrong arguments for jellyfin {sub}")),
        (other, _) => Err(format!("unknown jellyfin subcommand {other}")),
    }
}

/// Where jellyfind is, in a line.
pub fn line(s: &Status) -> String {
    if !s.signed_in {
        return "signed out".into();
    }
    let mut l = format!(
        "signed in to {} as {}",
        s.server_name.as_deref().filter(|n| !n.is_empty()).or(s.address.as_deref()).unwrap_or("?"),
        s.user.as_deref().unwrap_or("?")
    );
    if let Some(a) = &s.address {
        l.push_str(&format!(" ({a})"));
    }
    if s.syncing {
        l.push_str(", syncing");
    }
    if let Some(e) = &s.error {
        l.push_str(&format!("; {e}"));
    }
    l
}

pub async fn run(bus: &Client, what: Jellyfin, out: &mut impl Write) -> Result<(), String> {
    let (m, params) = match what {
        Jellyfin::Status => (method::STATUS, Value::Null),
        Jellyfin::Sync => (method::SYNC, Value::Null),
        Jellyfin::Logout => (method::LOGOUT, Value::Null),
        Jellyfin::Login { address, user } => {
            eprint!("Password for {user}: ");
            let password = crate::import::read_password().map_err(|e| e.to_string())?;
            eprintln!();
            (method::LOGIN, json!({"address": address, "user": user, "password": password}))
        }
    };
    let v = bus.request(SERVICE, m, params).await.map_err(|e| e.to_string())?;
    let s: Status = serde_json::from_value(v).map_err(|e| e.to_string())?;
    writeln!(out, "{}", line(&s)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_parses_and_says_where_it_is() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            parse("login", &args(&["tv.local:8096", "josh"]), &[]),
            Ok(Jellyfin::Login { address: "tv.local:8096".into(), user: "josh".into() })
        );
        assert!(parse("login", &args(&["tv.local"]), &[]).is_err());
        assert!(parse("sync", &[], &[("x".into(), "y".into())]).is_err());
        assert_eq!(line(&Status::default()), "signed out");
        let s = Status {
            signed_in: true,
            address: Some("http://tv.local:8096".into()),
            server_name: Some("Den".into()),
            user: Some("josh".into()),
            syncing: true,
            ..Status::default()
        };
        assert_eq!(line(&s), "signed in to Den as josh (http://tv.local:8096), syncing");
    }
}
