//! `osctl import ...`: drive importd. A source is a USB drive, `usb:SERIAL` (as
//! `osctl import drives` lists them), `smb://user@host[:port]/share` or, where
//! importd allows folders, `dir:/path`. `osctl import refresh` reads the pictures
//! already imported without a thumbnail or a date again, and fills those in.

use std::io::{BufRead, Write};
use std::time::Duration;

use bus_client::Client;
use protocol::import::{BrowseResult, DrivesResult, ImportStatus, Kind, SERVICE, Source, method};
use serde_json::{Value, json};

/// What to do.
#[derive(Debug, PartialEq)]
pub enum Import {
    /// The USB drives plugged in.
    Drives,
    /// Computers sharing files on the local network.
    Computers,
    /// The shares a computer offers a user (with the password kept for them).
    Shares {
        host: String,
        user: String,
    },
    /// Keep a password, read from standard input, for `user` on `host`.
    Login {
        host: String,
        user: String,
    },
    Browse {
        source: Source,
        path: String,
    },
    /// Start importing, then follow it to the end unless `detach`.
    Run {
        source: Source,
        paths: Vec<String>,
        detach: bool,
    },
    Status,
    /// Fill in thumbnails and dates for pictures imported before importd made
    /// them, then follow it to the end unless `detach`.
    Refresh {
        detach: bool,
    },
    /// Take an import back: its change set.
    Undo {
        change_set: i64,
    },
}

/// `osctl import SUB ARGS...`.
pub fn parse(sub: &str, positional: &[String], flags: &[(String, String)]) -> Result<Import, String> {
    let source = |s: &String| Source::parse(s);
    let detach = match flags.iter().find(|(f, _)| f == "detach") {
        Some((_, v)) => v == "yes" || v == "true",
        None => false,
    };
    let detachable = matches!(sub, "run" | "refresh");
    if let Some((f, _)) = flags.iter().find(|(f, _)| !(detachable && f == "detach")) {
        return Err(format!("import {sub} has no --{f}"));
    }
    match (sub, positional) {
        ("drives", []) => Ok(Import::Drives),
        ("computers", []) => Ok(Import::Computers),
        ("shares", [host, user]) => Ok(Import::Shares { host: host.clone(), user: user.clone() }),
        ("login", [host, user]) => Ok(Import::Login { host: host.clone(), user: user.clone() }),
        ("browse", [s]) => Ok(Import::Browse { source: source(s)?, path: String::new() }),
        ("browse", [s, path]) => Ok(Import::Browse { source: source(s)?, path: path.clone() }),
        ("run", [s, paths @ ..]) if !paths.is_empty() => {
            Ok(Import::Run { source: source(s)?, paths: paths.to_vec(), detach })
        }
        ("status", []) => Ok(Import::Status),
        ("refresh", []) => Ok(Import::Refresh { detach }),
        ("undo", [n]) => n
            .parse()
            .map(|change_set| Import::Undo { change_set })
            .map_err(|_| format!("a change set is a number, not {n}")),
        (
            "drives" | "computers" | "shares" | "login" | "browse" | "run" | "status" | "refresh" | "undo",
            _,
        ) => Err(format!("wrong arguments for import {sub}")),
        (other, _) => Err(format!("unknown import subcommand {other}")),
    }
}

async fn call(bus: &Client, m: &str, params: Value) -> Result<Value, String> {
    bus.request(SERVICE, m, params).await.map_err(|e| e.to_string())
}

pub async fn run(bus: &Client, what: Import, out: &mut impl Write) -> Result<(), String> {
    let w = |e: std::io::Error| e.to_string();
    match what {
        Import::Computers => {
            let v = call(bus, method::COMPUTERS, Value::Null).await?;
            let r: protocol::import::ComputersResult =
                serde_json::from_value(v).map_err(|e| e.to_string())?;
            if r.computers.is_empty() {
                return writeln!(out, "no computers sharing files answered").map_err(w);
            }
            for c in r.computers {
                let at = c.address.as_deref().unwrap_or("no address");
                writeln!(out, "{}  {}:{}  {at}", c.name, c.host, c.port).map_err(w)?;
            }
            Ok(())
        }
        Import::Shares { host, user } => {
            let v = call(bus, method::SHARES, serde_json::json!({"host": host, "user": user})).await?;
            let r: protocol::import::SharesResult = serde_json::from_value(v).map_err(|e| e.to_string())?;
            if r.shares.is_empty() {
                return writeln!(out, "{host} shares no folders with {user}").map_err(w);
            }
            for s in r.shares {
                writeln!(out, "smb://{user}@{host}/{}  {}", s.name, s.comment.unwrap_or_default())
                    .map_err(w)?;
            }
            Ok(())
        }
        Import::Drives => {
            let r: DrivesResult = serde_json::from_value(call(bus, method::DRIVES, Value::Null).await?)
                .map_err(|e| e.to_string())?;
            if r.drives.is_empty() {
                return writeln!(out, "no USB drives plugged in").map_err(w);
            }
            for d in r.drives {
                let source = Source::Drive { serial: d.serial };
                let label = d.label.unwrap_or_else(|| "(no name)".into());
                writeln!(out, "{}  {label}  {}", source.name(), size(d.bytes)).map_err(w)?;
            }
            Ok(())
        }
        Import::Login { host, user } => {
            eprint!("Password for {user} on {host}: ");
            let password = read_password().map_err(w)?;
            eprintln!();
            call(bus, method::LOGIN, json!({"host": host, "user": user, "password": password})).await?;
            writeln!(out, "kept for {user} on {host}").map_err(w)
        }
        Import::Browse { source, path } => {
            let v = call(bus, method::BROWSE, json!({"source": source, "path": path})).await?;
            let found: BrowseResult = serde_json::from_value(v).map_err(|e| e.to_string())?;
            for e in &found.entries {
                let size = if e.kind == Kind::Folder { String::new() } else { size(e.size) };
                writeln!(out, "{:<7} {:>9}  {}", kind(e.kind), size, e.name).map_err(w)?;
            }
            Ok(())
        }
        Import::Run { source, paths, detach } => {
            let v = call(bus, method::IMPORT, json!({"source": source, "paths": paths})).await?;
            let started: ImportStatus = serde_json::from_value(v).map_err(|e| e.to_string())?;
            writeln!(out, "importing {} files from {}", started.total, source.name()).map_err(w)?;
            if detach {
                return Ok(());
            }
            follow(bus, out, line).await
        }
        Import::Refresh { detach } => {
            let started: ImportStatus =
                serde_json::from_value(call(bus, method::REFRESH, Value::Null).await?)
                    .map_err(|e| e.to_string())?;
            writeln!(out, "refreshing {} pictures without a thumbnail or a date", started.total)
                .map_err(w)?;
            if detach {
                return Ok(());
            }
            follow(bus, out, refresh_line).await
        }
        Import::Undo { change_set } => {
            let v = call(bus, method::UNDO, json!({"change_set": change_set})).await?;
            writeln!(out, "{v}").map_err(w)
        }
        Import::Status => {
            let s: ImportStatus = serde_json::from_value(call(bus, method::STATUS, Value::Null).await?)
                .map_err(|e| e.to_string())?;
            writeln!(out, "{}", json!(s)).map_err(w)
        }
    }
}

/// Follow an import or refresh to its end, a progress line (`line`) each time
/// it moves, then its failures and change set.
async fn follow(bus: &Client, out: &mut impl Write, line: fn(&ImportStatus) -> String) -> Result<(), String> {
    let w = |e: std::io::Error| e.to_string();
    let mut last = 0;
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let s: ImportStatus = serde_json::from_value(call(bus, method::STATUS, Value::Null).await?)
            .map_err(|e| e.to_string())?;
        if s.done != last || !s.running {
            last = s.done;
            writeln!(out, "{}", line(&s)).map_err(w)?;
            out.flush().map_err(w)?;
        }
        if !s.running {
            for e in &s.errors {
                writeln!(out, "  failed: {e}").map_err(w)?;
            }
            if let Some(set) = s.change_set {
                writeln!(out, "change set {set} (osctl import undo {set} takes it back)").map_err(w)?;
            }
            return Ok(());
        }
    }
}

/// A line from standard input, not shown as it's typed when it's a terminal.
pub fn read_password() -> std::io::Result<String> {
    let fd = libc::STDIN_FILENO;
    let mut was: libc::termios = unsafe { std::mem::zeroed() };
    // SAFETY: `was` is a valid termios to fill; a failure just means not a terminal.
    let tty = unsafe { libc::tcgetattr(fd, &mut was) } == 0;
    if tty {
        let mut quiet = was;
        quiet.c_lflag &= !libc::ECHO;
        // SAFETY: a termios read from the same descriptor, with echo off.
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &quiet) };
    }
    let mut line = String::new();
    let read = std::io::stdin().lock().read_line(&mut line);
    if tty {
        // SAFETY: putting back what tcgetattr gave.
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &was) };
    }
    read?;
    Ok(line.trim_end_matches(['\r', '\n']).to_owned())
}

/// One progress line.
pub fn line(s: &ImportStatus) -> String {
    let mut l = format!(
        "{}/{}: {} imported, {} already there, {} failed, {} not imported",
        s.done, s.total, s.imported, s.skipped, s.failed, s.ignored
    );
    if let Some(c) = &s.current {
        l.push_str(&format!(" ({c})"));
    }
    l
}

/// One progress line of a refresh.
pub fn refresh_line(s: &ImportStatus) -> String {
    let mut l = format!(
        "{}/{}: {} filled in, {} with nothing new, {} failed",
        s.done, s.total, s.imported, s.skipped, s.failed
    );
    if let Some(c) = &s.current {
        l.push_str(&format!(" ({c})"));
    }
    l
}

fn kind(k: Kind) -> &'static str {
    match k {
        Kind::Folder => "folder",
        Kind::Text => "text",
        Kind::Table => "table",
        Kind::Image => "image",
        Kind::Audio => "audio",
        Kind::Pdf => "pdf",
        Kind::Word => "word",
        Kind::Excel => "excel",
        Kind::Video => "video",
        Kind::Other => "other",
    }
}

fn size(bytes: u64) -> String {
    match bytes {
        b if b < 1024 => format!("{b} B"),
        b if b < 1024 * 1024 => format!("{:.1} KB", b as f64 / 1024.0),
        b if b < 1024 * 1024 * 1024 => format!("{:.1} MB", b as f64 / 1048576.0),
        b => format!("{:.1} GB", b as f64 / 1073741824.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &[&str]) -> Vec<String> {
        s.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn import_commands_parse() {
        let share =
            Source::Share { host: "10.0.2.2".into(), share: "Music".into(), user: "me".into(), port: None };
        assert_eq!(
            parse("browse", &args(&["smb://me@10.0.2.2/Music", "Albums"]), &[]),
            Ok(Import::Browse { source: share.clone(), path: "Albums".into() })
        );
        assert_eq!(
            parse("run", &args(&["smb://me@10.0.2.2/Music", "a", "b"]), &[("detach".into(), "yes".into())]),
            Ok(Import::Run { source: share, paths: args(&["a", "b"]), detach: true })
        );
        assert_eq!(
            parse("login", &args(&["10.0.2.2", "me"]), &[]),
            Ok(Import::Login { host: "10.0.2.2".into(), user: "me".into() })
        );
        assert!(parse("run", &args(&["smb://me@10.0.2.2/Music"]), &[]).is_err(), "nothing to import");
        assert!(parse("browse", &args(&["smb://nobody/x"]), &[]).is_err());
        assert!(parse("status", &[], &[("detach".into(), "yes".into())]).is_err());
        assert_eq!(parse("undo", &args(&["42"]), &[]), Ok(Import::Undo { change_set: 42 }));
        assert_eq!(parse("drives", &[], &[]), Ok(Import::Drives));
        assert!(parse("drives", &args(&["x"]), &[]).is_err());
        assert_eq!(
            parse("browse", &args(&["usb:1A2B-3C4D"]), &[]),
            Ok(Import::Browse { source: Source::Drive { serial: "1A2B-3C4D".into() }, path: String::new() })
        );
        assert!(parse("undo", &args(&["x"]), &[]).is_err());
        assert_eq!(parse("refresh", &[], &[]), Ok(Import::Refresh { detach: false }));
        assert_eq!(
            parse("refresh", &[], &[("detach".into(), "yes".into())]),
            Ok(Import::Refresh { detach: true })
        );
        assert!(parse("refresh", &args(&["x"]), &[]).is_err());
        let s = ImportStatus { total: 3, done: 2, imported: 1, skipped: 1, ..ImportStatus::default() };
        assert_eq!(refresh_line(&s), "2/3: 1 filled in, 1 with nothing new, 0 failed");
        assert_eq!(size(1536), "1.5 KB");
    }
}
