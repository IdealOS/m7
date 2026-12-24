//! `osctl passwords ...`: set up, unlock and lock the password vault, and list
//! its logins (never their passwords).
//!
//! Passphrases are read from standard input (not shown as they're typed), so they
//! never appear in the shell's history or the process list. This stands in for the
//! compositor's trusted prompt (#782) until it exists, and stays for testing.

use std::io::Write;

use bus_client::Client;
use protocol::backup;
use protocol::passwords::{LoginSummary, SERVICE, SavedLoginsResult, VaultStatus, method};
use serde_json::{Value, json};

/// What to do.
#[derive(Debug, PartialEq)]
pub enum Passwords {
    Status,
    Setup,
    Unlock,
    Lock,
    ChangePassphrase,
    Reset,
    /// `backup offsite check-code`: a request to backupd, but reading a secret.
    CheckCode,
    List,
}

/// `osctl passwords SUB`.
pub fn parse(sub: &str, positional: &[String], flags: &[(String, String)]) -> Result<Passwords, String> {
    if let Some((f, _)) = flags.first() {
        return Err(format!("passwords {sub} has no --{f}"));
    }
    let what = match sub {
        "status" => Passwords::Status,
        "setup" => Passwords::Setup,
        "unlock" => Passwords::Unlock,
        "lock" => Passwords::Lock,
        "passphrase" => Passwords::ChangePassphrase,
        "reset" => Passwords::Reset,
        "list" => Passwords::List,
        other => return Err(format!("unknown passwords subcommand {other}")),
    };
    if !positional.is_empty() {
        return Err(format!("passwords {sub} takes no arguments"));
    }
    Ok(what)
}

/// The vault's state, in a line.
pub fn status_line(s: &VaultStatus) -> &'static str {
    match (s.set_up, s.locked) {
        (false, _) => "not set up",
        (true, true) => "locked",
        (true, false) => "unlocked",
    }
}

/// One login, in a line: title, username and sites.
pub fn summary_line(s: &LoginSummary) -> String {
    format!("{}  {}  {}", s.title, s.username, s.origins.join(" "))
}

fn ask(prompt: &str) -> Result<String, String> {
    eprint!("{prompt}");
    let p = crate::import::read_password().map_err(|e| e.to_string())?;
    eprintln!();
    Ok(p)
}

/// A new passphrase, typed twice.
fn ask_new(prompt: &str) -> Result<String, String> {
    let p = ask(prompt)?;
    if ask("Again: ")? != p {
        return Err("the passphrases don't match".into());
    }
    Ok(p)
}

pub async fn run(bus: &Client, what: Passwords, out: &mut impl Write) -> Result<(), String> {
    let call = |m: &'static str, params: Value| async move {
        bus.request(SERVICE, m, params).await.map_err(|e| e.to_string())
    };
    let w = |e: std::io::Error| e.to_string();
    match what {
        Passwords::Status => {
            let s: VaultStatus = serde_json::from_value(call(method::STATUS, Value::Null).await?)
                .map_err(|e| e.to_string())?;
            writeln!(out, "{}", status_line(&s)).map_err(w)
        }
        Passwords::Setup => {
            let p = ask_new("New vault passphrase: ")?;
            call(method::SETUP, json!({"passphrase": p})).await?;
            writeln!(out, "set up and unlocked").map_err(w)
        }
        Passwords::Unlock => {
            let p = ask("Vault passphrase: ")?;
            call(method::UNLOCK, json!({"passphrase": p})).await?;
            writeln!(out, "unlocked").map_err(w)
        }
        Passwords::Lock => {
            call(method::LOCK, Value::Null).await?;
            writeln!(out, "locked").map_err(w)
        }
        Passwords::ChangePassphrase => {
            let old = ask("Current passphrase: ")?;
            let new = ask_new("New passphrase: ")?;
            call(method::CHANGE_PASSPHRASE, json!({"old": old, "new": new})).await?;
            writeln!(out, "passphrase changed").map_err(w)
        }
        Passwords::Reset => {
            let code = ask("Backup recovery code (12 words): ")?;
            let new = ask_new("New passphrase: ")?;
            call(method::RESET_PASSPHRASE, json!({"recovery_code": code, "new": new})).await?;
            writeln!(out, "passphrase reset").map_err(w)
        }
        Passwords::CheckCode => {
            let params = json!({"recovery_code": ask("Recovery code (12 words): ")?});
            // Argon2 (about a second on a Pi 4) and a request to the server.
            let (to, method) = (backup::SERVICE, backup::method::OFFSITE_CHECK_CODE);
            bus.request_timeout(to, method, params, std::time::Duration::from_secs(120))
                .await
                .map_err(|e| e.to_string())?;
            writeln!(out, "that's the recovery code; it can also reset the password vault's passphrase")
                .map_err(w)
        }
        Passwords::List => {
            let l: SavedLoginsResult =
                serde_json::from_value(call(method::LIST, Value::Null).await?).map_err(|e| e.to_string())?;
            for s in &l.entries {
                writeln!(out, "{}", summary_line(s)).map_err(w)?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_parses_and_describes() {
        assert_eq!(parse("unlock", &[], &[]), Ok(Passwords::Unlock));
        assert_eq!(parse("passphrase", &[], &[]), Ok(Passwords::ChangePassphrase));
        assert!(parse("get", &[], &[]).is_err(), "osctl never shows a password");
        assert!(parse("list", &["x".into()], &[]).is_err());
        assert!(parse("lock", &[], &[("x".into(), "y".into())]).is_err());
        assert_eq!(status_line(&VaultStatus { set_up: true, locked: true, can_reset: false }), "locked");
        assert_eq!(status_line(&VaultStatus { set_up: false, locked: true, can_reset: false }), "not set up");
        let s = LoginSummary {
            id: "a".into(),
            title: "Bluesky".into(),
            origins: vec!["https://bsky.app".into()],
            username: "josh".into(),
            modified: 0,
            last_used: None,
        };
        assert_eq!(summary_line(&s), "Bluesky  josh  https://bsky.app");
    }
}
