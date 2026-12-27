//! `osctl`: command-line tool for a running idealos system.
//!
//! ```text
//! osctl boot status                                  this Pi's root slot and tryboot state
//! osctl boot tryboot                                 make the next boot (only) boot tryboot.txt
//! osctl [--socket PATH] bus list                      services and connection count
//! osctl [--socket PATH] bus health                    how every service is: its build, memory, and whether it is behind
//! osctl [--socket PATH] bus hello                     this connection's number and identity
//! osctl [--socket PATH] bus call TO METHOD [JSON] [--timeout MS]
//! osctl [--socket PATH] bus stream TO METHOD [JSON] [--count N]   a streamed request; parts as JSON lines
//! osctl [--socket PATH] bus pub TOPIC [JSON]
//! osctl [--socket PATH] bus sub PATTERN               print publications as JSON lines
//! osctl [--socket PATH] bus tap                       print every message the broker sees
//! osctl [--socket PATH] bus echo NAME                 serve NAME, answering with the params
//! osctl [--socket PATH] bus bench [--seconds N] [--size BYTES]
//! osctl [--socket PATH] db create TYPE [JSON]         create a document; prints it
//! osctl [--socket PATH] db get ID
//! osctl [--socket PATH] db update ID JSON             apply a JSON merge patch
//! osctl [--socket PATH] db delete ID
//! osctl [--socket PATH] db query JSON                 e.g. '{"type": "Note", "where": {"done": false}}'
//! osctl [--socket PATH] db search WORDS... [--type TYPE] [--limit N] [--fields F,G]
//! osctl [--socket PATH] db find TEXT... [--types A,B] [--limit N] [--fields F,G]
//! osctl [--socket PATH] db history ID                 every change to a document
//! osctl [--socket PATH] db at ID CHANGE_SET           a document as it was then
//! osctl [--socket PATH] db changes [--limit N]        recent change sets
//! osctl [--socket PATH] db undo CHANGE_SET            revert a change set (undo an undo to redo)
//! osctl [--socket PATH] db watch JSON [--count N]     a live query: its result, then changes, as JSON lines
//! osctl [--socket PATH] db diff ID FROM TO            fields changed between two change sets (FROM 0: creation)
//! osctl [--socket PATH] db link ID FIELD TARGET        set FIELD of ID to a link to TARGET
//! osctl [--socket PATH] db links ID                    links out of and into a document
//! osctl [--socket PATH] db schemas                     the system types' JSON Schemas
//! osctl [--socket PATH] db restore-points              list restore points (all documents but mail), newest first
//! osctl [--socket PATH] db take-restore-point          take one now, if anything changed (dbd does hourly)
//! osctl [--socket PATH] db go-back TAKEN [ID...]       put everything, or those documents, back as it was in one
//! osctl [--socket PATH] db pin ID CHANGE_SET          keep a version through history compaction
//! osctl [--socket PATH] db unpin ID CHANGE_SET
//! osctl [--socket PATH] db compact                     compact history now (dbd does daily)
//! osctl [--socket PATH] db trim TYPE [WHERE] [--unset F,G] [--batch N]   drop matching documents' history (and fields F, G) for good
//! osctl [--socket PATH] db vacuum                      shrink the database file to what's in use (stops dbd meanwhile)
//! osctl [--socket PATH] db bodies [apart | together]    say where emails' text is kept, or move it: compressed on its own, or back
//! osctl [--socket PATH] db put-blob FILE               store a file as a blob; prints its hash
//! osctl [--socket PATH] db get-blob HASH [OUT]         write a blob to OUT (default: standard output)
//! osctl [--socket PATH] db blob-info HASH
//! osctl [--socket PATH] app install DIR [--watch]     build (if DIR is sources), install and launch an app
//! osctl [--socket PATH] app list                      installed apps, and which are running
//! osctl [--socket PATH] app launch ID                 (re)start an installed app through session
//! osctl [--socket PATH] app stop ID
//! osctl [--socket PATH] app open DOC                  show a document in the app that opens its type (a PDF in Reader)
//! osctl [--socket PATH] app logs ID [--follow yes]    what an app printed, kept by session; --follow waits for more
//! osctl [--socket PATH] perm list [APP]              grants: every app's, or one app's
//! osctl [--socket PATH] perm grant APP RULE...       e.g. '{"type": "Note", "access": ["read"]}' '{"capability": "network"}'; lasts until the app is next installed (at each start, for the image's apps)
//! osctl [--socket PATH] perm revoke ID...            remove grants by id
//! osctl [--socket PATH] perm revoke --app APP        remove every grant of an app
//! osctl [--socket PATH] perm audit [--limit N]       the audit log, newest first
//! osctl [--socket PATH] style get [TARGET]           a sheet's edits (TARGET: system, app:ID, or builtin)
//! osctl [--socket PATH] style set TARGET FILE         make FILE (- for standard input) TARGET's edits, listing what its mistakes leave out
//! osctl [--socket PATH] style check FILE              check a sheet; lists each mistake and where it is
//! osctl [--socket PATH] import drives                the USB drives plugged in, as usb:SERIAL sources
//! osctl [--socket PATH] import computers             computers sharing files on the local network (Bonjour)
//! osctl [--socket PATH] import shares HOST USER       the folders HOST shares with USER (signing in with the kept password)
//! osctl [--socket PATH] import login HOST USER        keep a share's password (read from standard input)
//! osctl [--socket PATH] import browse SOURCE [PATH]   list a folder of usb:SERIAL, smb://user@host[:port]/share (or dir:/path)
//! osctl [--socket PATH] import run SOURCE PATH...     import files and folders, following progress
//! osctl [--socket PATH] import status
//! osctl [--socket PATH] import refresh               fill in thumbnails and dates for pictures imported before
//! osctl [--socket PATH] import undo CHANGE_SET        take an import back
//! osctl [--socket PATH] pdf render DOC PAGES          have pdfd draw pages (3, 1-14 or 1,5) of a Document, written as page-N.png
//!                       [--width W[,W2...]] [--height H] [--out FILE.png] [--hold SECS] [--pause MS]   (1200 wide and as tall as the page, unless asked;
//!                       further widths resize each page as zooming does; --hold keeps them all attached that long,
//!                       and --pause waits after each page, as someone reading does)
//! osctl [--socket PATH] print DOC [--printer NAME|URI]   print a Document (on the default printer), following it to the end
//! osctl [--socket PATH] print jobs | cancel JOB      what's printing; cancel a job
//! osctl [--socket PATH] print default [NAME|none]    which printer is the default, or make it one
//! osctl printers                                      the printers on the network, and what they can do (needs no bus)
//! osctl [--socket PATH] style reset TARGET            remove TARGET's edits
//! osctl [--socket PATH] audio status                  what's playing, and the queue
//! osctl [--socket PATH] audio watch                   a line for each change
//! osctl [--socket PATH] audio play ID... [--start N]  play tracks (or --album NAME [--artist NAME])
//! osctl [--socket PATH] audio enqueue ID... [--next yes]
//! osctl [--socket PATH] audio pause|resume|toggle|stop|next|previous|clear
//! osctl [--socket PATH] audio jump N | remove N | seek SECS | volume V | shuffle on|off | repeat off|all|one
//! osctl [--socket PATH] bluetooth status | watch     the adapter and its devices
//! osctl [--socket PATH] bluetooth scan [--seconds N]  look for devices nearby (10 s)
//! osctl [--socket PATH] bluetooth pair|connect|disconnect|forget DEVICE   by address or name
//! osctl [--socket PATH] bluetooth power on|off
//! osctl [--socket PATH] backup forget-drives          no more reminders to back up to a USB drive
//! osctl [--socket PATH] backup status                 drives, and any backup or restore in progress
//! osctl [--socket PATH] backup setup DRIVE            make a drive (sda1) a backup drive
//! osctl [--socket PATH] backup now DRIVE              back up to it now
//! osctl [--socket PATH] backup list DRIVE             the backups on it, newest first
//! osctl [--socket PATH] backup restore DRIVE NAME     restore one (undoable, with db undo)
//! osctl [--socket PATH] backup offsite setup SERVER INVITE [NAME]   set up offsite backup; prints the recovery code, once
//! osctl [--socket PATH] backup offsite now            back up offsite now (only what changed goes up)
//! osctl [--socket PATH] backup offsite test [keep]    restore the newest offsite backup into a scratch directory and compare it with the live data
//! osctl [--socket PATH] backup offsite check-code     check the recovery code (typed, not shown), so it can also reset the password vault's passphrase
//! osctl [--socket PATH] backup offsite mail leave-out|include       mail in offsite backups (left out by default)
//! osctl [--socket PATH] backup offsite limit BYTES    upload rate, bytes a second (0: no limit)
//! osctl [--socket PATH] jellyfin status               the Jellyfin server signed in to, and how syncing goes
//! osctl [--socket PATH] jellyfin login ADDRESS USER   sign in (the password read from standard input)
//! osctl [--socket PATH] jellyfin sync                 sync the library now
//! osctl [--socket PATH] jellyfin logout               sign out, deleting the library's documents
//! osctl [--socket PATH] passwords status              whether the password vault is set up and unlocked
//! osctl [--socket PATH] passwords setup               give the vault its passphrase (read from standard input)
//! osctl [--socket PATH] passwords unlock | lock       unlock the vault (the passphrase read from standard input), or lock it
//! osctl [--socket PATH] passwords passphrase          change the vault's passphrase
//! osctl [--socket PATH] passwords reset               set a new passphrase with the backup recovery code
//! osctl [--socket PATH] passwords list                every login's title, username and sites; never a password
//! osctl [--socket PATH] mail status                   the account, and how syncing goes
//! osctl [--socket PATH] mail sync                     sync now
//! osctl [--socket PATH] mail login [--client FILE [--print yes]]   sign in to Gmail: on the device in Web, or with --client in this computer's browser (see mail.rs)
//! osctl [--socket PATH] mail connect                  sign in with login --print's JSON, from standard input
//! osctl [--socket PATH] mail disconnect               forget the sign-in (the mail stays)
//! osctl [--socket PATH] mail backfill on|off [--since YYYY-MM-DD | --days N]   fetch older mail (back to a date, or the last N days), or stop
//! osctl [--socket PATH] mail css                    how many emails use each CSS feature the renderer leaves out (counts only)
//! osctl [--socket PATH] inspect windows               app windows, frontmost first
//! osctl [--socket PATH] inspect background            the desktop background and what animating it costs
//! osctl [--socket PATH] inspect tree [--window N | --app ID]   a window's nodes and where layout put them
//! osctl [--socket PATH] inspect at X Y                the nodes under a point, outermost first
//! osctl [--socket PATH] inspect overlay [off | PART on|off ...]   the on-screen overlay: hover, outlines, flash
//! osctl [--socket PATH] inspect lint [--window N | --app ID]   layout mistakes, in one window or all of them
//! osctl [--socket PATH] inspect set NODE PROP=VALUE... [--window N | --app ID]   change how a node looks while it runs
//! osctl [--socket PATH] inspect reset [NODE [PROP...]] [--window N | --app ID]   put back the app's own props
//! ```
//!
//! Without `--socket`, osctl uses the bus connection session gave it, if it was
//! started as a `bus=` service, and otherwise the default socket.
//!
//! Exit status: 0 on success, 1 when the bus or a service answers with an error or
//! can't be reached (or `inspect lint` warns), 2 for bad usage.

mod apps;
mod audio;
mod bench;
mod bluetooth;
mod boot;
mod commands;
mod drive;
mod import;
mod inspect;
mod jellyfin;
mod lint;
mod mail;
mod passwords;
mod pdf;
mod print;
mod printers;
mod style;

use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use commands::Command;

const USAGE: &str = "usage: osctl [--socket PATH] bus (list | health | hello | call TO METHOD [JSON] [--timeout MS] \
| stream TO METHOD [JSON] [--count N] | pub TOPIC [JSON] \
| sub PATTERN | tap | echo NAME | bench [--seconds N] [--size BYTES])
       osctl [--socket PATH] db (create TYPE [JSON] | get ID | update ID JSON | delete ID | query JSON \
| search WORDS... [--type TYPE] [--limit N] | history ID | at ID CHANGE_SET | changes [--limit N] | undo CHANGE_SET \
| watch JSON [--count N] | diff ID FROM TO | link ID FIELD TARGET | links ID | schemas \
| restore-points | take-restore-point | go-back TAKEN [ID...] | pin ID CHANGE_SET | unpin ID CHANGE_SET | compact | trim TYPE [WHERE] [--unset F,G] [--batch N] \
| vacuum | bodies [apart|together] | put-blob FILE | get-blob HASH [OUT] | blob-info HASH)
       osctl [--socket PATH] app (install DIR [--watch] | list | launch ID | stop ID | open DOC | logs ID [--follow yes])
       osctl [--socket PATH] perm (list [APP] | grant APP RULE... | revoke ID... | revoke --app APP | audit [--limit N])
       osctl [--socket PATH] backup (status | setup DRIVE | now DRIVE | list DRIVE | restore DRIVE NAME | forget-drives)
       osctl [--socket PATH] backup offsite (status | setup SERVER INVITE [NAME] | now | test [keep] | check-code | mail leave-out|include | limit BYTES)
       osctl [--socket PATH] import (drives | computers | shares HOST USER | login HOST USER | browse SOURCE [PATH] | run SOURCE PATH... [--detach yes] | status | refresh [--detach yes] | undo CHANGE_SET)
       osctl [--socket PATH] pdf render DOC PAGES [--width W[,W2...]] [--height H] [--out FILE.png] [--hold SECS] [--pause MS]
       osctl [--socket PATH] print DOC [--printer NAME|ID|ipp://HOST/ipp/print] [--pages N[-M]] [--copies N] [--media NAME] \
[--sides one|long|short] [--color yes|no] [--dpi N] [--out FILE.pwg]
       osctl [--socket PATH] print (jobs | cancel JOB | default [NAME|none])
       osctl printers
       osctl [--socket PATH] style (get [TARGET] | set TARGET FILE | check FILE | reset TARGET)
       osctl [--socket PATH] audio (status | watch | outputs | play (ID... | --album NAME [--artist NAME]) [--start N] \
| enqueue (ID... | --album NAME) [--next yes] | pause | resume | toggle | stop | next | previous | clear \
| jump N | remove N | seek SECS | volume V | shuffle on|off | repeat off|all|one)
       osctl [--socket PATH] bluetooth (status | watch | scan [--seconds N] | power on|off \
| pair DEVICE | connect DEVICE | disconnect DEVICE | forget DEVICE)
       osctl [--socket PATH] passwords (status | setup | unlock | lock | passphrase | reset | list)
       osctl [--socket PATH] mail (status | sync | login [--client FILE [--print yes]] | connect | disconnect \
| backfill on|off [--since YYYY-MM-DD | --days N])
       osctl [--socket PATH] inspect (windows | (tree | lint) [--window N | --app ID] | at X Y | overlay [off | PART on|off ...] \
| set NODE PROP=VALUE... [--window N | --app ID] | reset [NODE [PROP...]] [--window N | --app ID]) [--json yes]
       osctl [--socket PATH] inspect (click (X Y | --node N | --text T) [--right yes] [--double yes] [--mods cmd,shift,...] \
| move (X Y | --node N | --text T) | type TEXT... | key KEY [--mods ...] | action ID | scroll DX DY [X Y | --node N | --text T] \
| drag X1 Y1 X2 Y2 [--steps N] [--pace MS]) [--window N | --app ID] [--settle MS]
       osctl [--socket PATH] screenshot OUT.png [--app ID] [--drawn]
       osctl boot (status | tryboot)";

fn main() {
    // The Pi's boot slots need no bus: tools/update-pi uses them around reboots.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("boot") {
        let mut out = std::io::stdout().lock();
        let result = match args.get(1).map(String::as_str) {
            Some("status") if args.len() == 2 => boot::status(&mut out),
            Some("tryboot") if args.len() == 2 => boot::tryboot(&mut out),
            _ => Err("boot takes status or tryboot".into()),
        };
        if let Err(e) = result {
            eprintln!("osctl: {e}");
            std::process::exit(1);
        }
        return;
    }
    // Nor does finding printers, which asks the network.
    if args == ["printers"] {
        if let Err(e) = printers::run(&mut std::io::stdout().lock()) {
            eprintln!("osctl: {e}");
            std::process::exit(1);
        }
        return;
    }
    let (socket, command) = match parse(args) {
        Ok(parsed) => parsed,
        Err(e) => {
            eprintln!("osctl: {e}\n{USAGE}");
            std::process::exit(2);
        }
    };
    // Signing in to print the result needs no bus (a computer without idealos).
    if let commands::Command::Mail(m) = &command
        && m.offline()
    {
        let commands::Command::Mail(m) = command else { unreachable!() };
        if let Err(e) = mail::run_offline(m, &mut std::io::stdout().lock()) {
            eprintln!("osctl: {e}");
            std::process::exit(1);
        }
        return;
    }
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
    let result = runtime.block_on(async {
        let bus = match &socket {
            Some(path) => bus_client::Client::connect(path).await,
            None => bus_client::Client::connect_default().await,
        }
        .map_err(|e| e.to_string())?;
        let path = socket.unwrap_or_else(protocol::bus::default_socket_path);
        let mut out = std::io::stdout().lock();
        commands::run(&bus, &path, command, &mut out).await
    });
    if let Err(e) = result {
        let _ = std::io::stdout().flush();
        eprintln!("osctl: {e}");
        std::process::exit(1);
    }
}

fn parse(args: Vec<String>) -> Result<(Option<PathBuf>, Command), String> {
    let mut args = args.into_iter().peekable();
    let mut socket = None;
    if args.peek().map(String::as_str) == Some("--socket") {
        args.next();
        socket = Some(args.next().ok_or("--socket needs a path")?.into());
    }
    if args.peek().map(String::as_str) == Some("screenshot") {
        args.next();
        let (mut out, mut app, mut drawn) = (None, None, false);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--drawn" => drawn = true,
                "--app" => app = Some(args.next().ok_or("--app needs an app id")?),
                a if a.starts_with("--") => return Err(format!("unknown flag {a}")),
                _ if out.is_some() => return Err("screenshot takes one file".into()),
                _ => out = Some(PathBuf::from(arg)),
            }
        }
        return Ok((
            socket,
            Command::Screenshot { out: out.ok_or("screenshot needs a file to write")?, app, drawn },
        ));
    }
    if args.peek().map(String::as_str) == Some("print") {
        args.next();
        return Ok((socket, Command::Print(print::parse(args)?)));
    }
    let group = match args.next() {
        Some(g)
            if [
                "bus",
                "db",
                "app",
                "perm",
                "backup",
                "import",
                "pdf",
                "style",
                "audio",
                "bluetooth",
                "mail",
                "jellyfin",
                "passwords",
                "inspect",
            ]
            .contains(&g.as_str()) =>
        {
            g
        }
        Some(other) => return Err(format!("unknown command {other}")),
        None => return Err("missing command".into()),
    };
    let sub = args.next().ok_or(format!("missing {group} subcommand"))?;
    // `--watch` is the one flag that takes no value.
    let rest: Vec<String> = args.collect();
    let watch = rest.iter().any(|a| a == "--watch");
    let mut args = rest.into_iter().filter(|a| a != "--watch");
    if watch && !(group == "app" && sub == "install") {
        return Err("only app install takes --watch".into());
    }
    // Split the rest into positionals and --flag value pairs.
    let mut positional = Vec::new();
    let mut flags = Vec::new();
    while let Some(arg) = args.next() {
        if let Some(flag) = arg.strip_prefix("--") {
            let value = args.next().ok_or(format!("--{flag} needs a value"))?;
            flags.push((flag.to_owned(), value));
        } else {
            positional.push(arg);
        }
    }
    let number = |name: &str, default: u64| -> Result<u64, String> {
        match flags.iter().find(|(f, _)| f == name) {
            Some((_, v)) => v.parse().map_err(|_| format!("--{name} must be a whole number, not {v}")),
            None => Ok(default),
        }
    };
    let allowed = |names: &[&str]| -> Result<(), String> {
        match flags.iter().find(|(f, _)| !names.contains(&f.as_str())) {
            Some((f, _)) => Err(format!("{group} {sub} has no --{f}")),
            None => Ok(()),
        }
    };
    let json = |text: Option<&String>| -> Result<serde_json::Value, String> {
        match text {
            None => Ok(serde_json::Value::Null),
            Some(t) => serde_json::from_str(t).map_err(|e| format!("not JSON: {t}: {e}")),
        }
    };
    let arity = |min: usize, max: usize| -> Result<(), String> {
        if positional.len() < min || positional.len() > max {
            Err(format!(
                "{group} {sub} takes {} argument(s)",
                if min == max { min.to_string() } else { format!("{min} to {max}") }
            ))
        } else {
            Ok(())
        }
    };
    let count = flags.iter().any(|(f, _)| f == "count").then(|| number("count", 0)).transpose()?;
    if group == "app" {
        allowed(if sub == "logs" { &["follow"] } else { &[] })?;
        let command = match sub.as_str() {
            "install" => {
                arity(1, 1)?;
                Command::AppInstall { dir: positional[0].clone().into(), watch }
            }
            "list" => {
                arity(0, 0)?;
                Command::AppList
            }
            "launch" | "stop" => {
                arity(1, 1)?;
                let method = if sub == "launch" {
                    protocol::session::method::LAUNCH
                } else {
                    protocol::session::method::STOP
                };
                Command::AppControl { method, id: positional[0].clone() }
            }
            "open" => {
                arity(1, 1)?;
                Command::AppOpen { doc: positional[0].clone() }
            }
            "logs" => {
                arity(1, 1)?;
                let follow = match flags.iter().find(|(f, _)| f == "follow").map(|(_, v)| v.as_str()) {
                    None | Some("no") => false,
                    Some("yes") => true,
                    Some(v) => return Err(format!("--follow is yes or no, not {v}")),
                };
                Command::AppLogs { id: positional[0].clone(), follow }
            }
            other => return Err(format!("unknown app subcommand {other}")),
        };
        return Ok((socket, command));
    }
    if group == "perm" {
        return Ok((socket, perm_command(&sub, &positional, &flags, arity, allowed, json)?));
    }
    if group == "style" {
        allowed(&[])?;
        let target = |t: &String| {
            if style::valid_target(t) || (sub == "get" && t == "builtin") {
                Ok(t.clone())
            } else {
                Err(format!("a style target is system or app:ID, not {t}"))
            }
        };
        let command = match sub.as_str() {
            "get" => {
                arity(0, 1)?;
                Command::StyleGet { target: positional.first().map_or(Ok("system".into()), target)? }
            }
            "set" => {
                arity(2, 2)?;
                Command::StyleSet { target: Some(target(&positional[0])?), file: positional[1].clone() }
            }
            "check" => {
                arity(1, 1)?;
                Command::StyleSet { target: None, file: positional[0].clone() }
            }
            "reset" => {
                arity(1, 1)?;
                Command::StyleSet { target: Some(target(&positional[0])?), file: String::new() }
            }
            other => return Err(format!("unknown style subcommand {other}")),
        };
        return Ok((socket, command));
    }
    if group == "import" {
        return Ok((socket, Command::Import(import::parse(&sub, &positional, &flags)?)));
    }
    if group == "pdf" {
        return Ok((socket, Command::Pdf(pdf::parse(&sub, &positional, &flags)?)));
    }
    if group == "mail" {
        return Ok((socket, Command::Mail(mail::parse(&sub, &positional, &flags)?)));
    }
    if group == "passwords" {
        return Ok((socket, Command::Passwords(passwords::parse(&sub, &positional, &flags)?)));
    }
    if group == "jellyfin" {
        return Ok((socket, Command::Jellyfin(jellyfin::parse(&sub, &positional, &flags)?)));
    }
    if group == "inspect" {
        return Ok((socket, Command::Inspect(inspect::parse(&sub, &positional, &flags)?)));
    }
    if group == "bluetooth" {
        return Ok((socket, Command::Bluetooth(bluetooth::parse(&sub, &positional, &flags)?)));
    }
    if group == "audio" {
        return Ok((socket, Command::Audio(audio::parse(&sub, &positional, &flags)?)));
    }
    if group == "backup" {
        allowed(&[])?;
        return Ok((socket, backup_command(&sub, &positional, arity)?));
    }
    if group == "db" && sub == "watch" {
        arity(1, 1)?;
        allowed(&["count"])?;
        let params = json(positional.first())?;
        if !params.is_object() {
            return Err("db watch takes a query: a JSON object".into());
        }
        let (to, method) = (protocol::db::SERVICE.into(), protocol::db::method::WATCH.into());
        return Ok((socket, Command::Stream { to, method, params, count }));
    }
    if group == "db" && (sub == "put-blob" || sub == "get-blob") {
        allowed(&[])?;
        let command = if sub == "put-blob" {
            arity(1, 1)?;
            Command::PutBlob { file: positional[0].clone().into() }
        } else {
            arity(1, 2)?;
            Command::GetBlob { hash: positional[0].clone(), out: positional.get(1).map(PathBuf::from) }
        };
        return Ok((socket, command));
    }
    if group == "db" {
        return Ok((socket, db_command(&sub, &positional, &flags, arity, allowed, json)?));
    }
    let command = match sub.as_str() {
        "list" => {
            arity(0, 0)?;
            allowed(&[])?;
            Command::List
        }
        "health" => {
            arity(0, 0)?;
            allowed(&[])?;
            Command::Health
        }
        "hello" => {
            arity(0, 0)?;
            allowed(&[])?;
            Command::Hello
        }
        "call" => {
            arity(2, 3)?;
            allowed(&["timeout"])?;
            let timeout =
                flags.iter().any(|(f, _)| f == "timeout").then(|| number("timeout", 0)).transpose()?;
            Command::Call {
                to: positional[0].clone(),
                method: positional[1].clone(),
                params: json(positional.get(2))?,
                timeout: timeout.map(Duration::from_millis),
            }
        }
        "stream" => {
            arity(2, 3)?;
            allowed(&["count"])?;
            Command::Stream {
                to: positional[0].clone(),
                method: positional[1].clone(),
                params: json(positional.get(2))?,
                count,
            }
        }
        "pub" => {
            arity(1, 2)?;
            allowed(&[])?;
            Command::Pub { topic: positional[0].clone(), data: json(positional.get(1))? }
        }
        "sub" => {
            arity(1, 1)?;
            allowed(&[])?;
            Command::Sub { pattern: positional[0].clone() }
        }
        "tap" => {
            arity(0, 0)?;
            allowed(&[])?;
            Command::Tap
        }
        "echo" => {
            arity(1, 1)?;
            allowed(&[])?;
            Command::Echo { name: positional[0].clone() }
        }
        "bench" => {
            arity(0, 0)?;
            allowed(&["seconds", "size"])?;
            Command::Bench { seconds: number("seconds", 2)?.max(1), size: number("size", 64)? as usize }
        }
        other => return Err(format!("unknown bus subcommand {other}")),
    };
    Ok((socket, command))
}

/// `osctl backup ...` is shorthand for a request to backupd. Backing up and
/// restoring wait up to an hour: the first backup copies every blob.
fn backup_command(
    sub: &str,
    positional: &[String],
    arity: impl Fn(usize, usize) -> Result<(), String>,
) -> Result<Command, String> {
    use protocol::backup::method;
    use serde_json::json;
    let long = Some(Duration::from_secs(60 * 60));
    let (method, params, timeout) = match sub {
        "status" => {
            arity(0, 0)?;
            (method::STATUS, json!({}), None)
        }
        "setup" | "now" | "list" => {
            arity(1, 1)?;
            let m = match sub {
                "setup" => method::SETUP,
                "now" => method::BACK_UP,
                _ => method::BACKUPS,
            };
            (m, json!({"drive": positional[0]}), if sub == "now" { long } else { None })
        }
        "forget-drives" => {
            arity(0, 0)?;
            (method::FORGET_DRIVES, json!({}), None)
        }
        "restore" => {
            arity(2, 2)?;
            (method::RESTORE, json!({"drive": positional[0], "name": positional[1]}), long)
        }
        "offsite" => {
            arity(1, 4)?;
            let rest = &positional[1..];
            let none = |n: usize| match rest.len() == n {
                true => Ok(()),
                false => Err(format!("backup offsite {} takes {n} more", positional[0])),
            };
            match positional[0].as_str() {
                "status" => {
                    none(0)?;
                    (method::STATUS, json!({}), None)
                }
                "setup" => {
                    if !(2..=3).contains(&rest.len()) {
                        return Err("usage: backup offsite setup SERVER INVITE [NAME]".into());
                    }
                    let mut params = json!({"server": rest[0], "invite": rest[1]});
                    if let Some(name) = rest.get(2) {
                        params["name"] = json!(name);
                    }
                    // Argon2 (about a second on a Pi 4) and a few requests.
                    (method::OFFSITE_SETUP, params, Some(Duration::from_secs(120)))
                }
                "now" => {
                    none(0)?;
                    // The first backup sends every blob: hours at a home connection's rate.
                    (method::OFFSITE_BACK_UP, json!({}), Some(Duration::from_secs(24 * 60 * 60)))
                }
                "test" => {
                    let keep = match rest {
                        [] => false,
                        [k] if k == "keep" => true,
                        _ => return Err("usage: backup offsite test [keep]".into()),
                    };
                    // Downloads the whole backup.
                    (method::OFFSITE_TEST, json!({"keep": keep}), Some(Duration::from_secs(24 * 60 * 60)))
                }
                "check-code" => {
                    none(0)?;
                    return Ok(Command::Passwords(passwords::Passwords::CheckCode));
                }
                "mail" => {
                    none(1)?;
                    let leave_out = match rest[0].as_str() {
                        "leave-out" => true,
                        "include" => false,
                        other => {
                            return Err(format!(
                                "backup offsite mail takes leave-out or include, not {other}"
                            ));
                        }
                    };
                    (method::OFFSITE_SETTINGS, json!({"leave_out_mail": leave_out}), None)
                }
                "limit" => {
                    none(1)?;
                    let limit: u64 =
                        rest[0].parse().map_err(|_| format!("a limit is bytes a second, not {}", rest[0]))?;
                    (method::OFFSITE_SETTINGS, json!({"limit": limit}), None)
                }
                other => return Err(format!("unknown backup offsite subcommand {other}")),
            }
        }
        other => return Err(format!("unknown backup subcommand {other}")),
    };
    Ok(Command::Call { to: protocol::backup::SERVICE.into(), method: method.into(), params, timeout })
}

fn change_set(text: &str) -> Result<i64, String> {
    text.parse().map_err(|_| format!("a change set is a number, not {text}"))
}

/// `osctl db ...` is shorthand for a request to the db service.
fn perm_command(
    sub: &str,
    positional: &[String],
    flags: &[(String, String)],
    arity: impl Fn(usize, usize) -> Result<(), String>,
    allowed: impl Fn(&[&str]) -> Result<(), String>,
    json: impl Fn(Option<&String>) -> Result<serde_json::Value, String>,
) -> Result<Command, String> {
    use protocol::perm::method;
    use serde_json::json;
    let flag = |name: &str| flags.iter().find(|(f, _)| f == name).map(|(_, v)| v.clone());
    let (method, params) = match sub {
        "list" => {
            arity(0, 1)?;
            allowed(&[])?;
            (method::GRANTS, positional.first().map_or(json!({}), |app| json!({"app": app})))
        }
        "grant" => {
            arity(2, usize::MAX)?;
            allowed(&[])?;
            let rules = positional[1..].iter().map(|r| json(Some(r))).collect::<Result<Vec<_>, _>>()?;
            if !rules.iter().all(serde_json::Value::is_object) {
                return Err("each rule is a JSON object".into());
            }
            (method::GRANT, json!({"app": positional[0], "rules": rules}))
        }
        "revoke" => {
            allowed(&["app"])?;
            let ids = positional
                .iter()
                .map(|id| id.parse::<i64>().map_err(|_| format!("a grant id is a number, not {id}")))
                .collect::<Result<Vec<_>, _>>()?;
            match (flag("app"), ids.is_empty()) {
                (None, true) => return Err("perm revoke takes grant ids or --app APP".into()),
                (Some(app), _) => (method::REVOKE, json!({"ids": ids, "app": app})),
                (None, false) => (method::REVOKE, json!({"ids": ids})),
            }
        }
        "audit" => {
            arity(0, 0)?;
            allowed(&["limit"])?;
            let limit = match flag("limit") {
                Some(v) => {
                    json!({"limit": v.parse::<u32>().map_err(|_| format!("--limit must be a whole number, not {v}"))?})
                }
                None => json!({}),
            };
            (method::AUDIT, limit)
        }
        other => return Err(format!("unknown perm subcommand {other}")),
    };
    Ok(Command::Call { to: protocol::perm::SERVICE.into(), method: method.into(), params, timeout: None })
}

/// How long `db vacuum` and `db compact` wait for dbd.
const VACUUM_TIMEOUT: Duration = Duration::from_secs(60 * 60);

fn db_command(
    sub: &str,
    positional: &[String],
    flags: &[(String, String)],
    arity: impl Fn(usize, usize) -> Result<(), String>,
    allowed: impl Fn(&[&str]) -> Result<(), String>,
    json: impl Fn(Option<&String>) -> Result<serde_json::Value, String>,
) -> Result<Command, String> {
    use protocol::db::method;
    use serde_json::json;
    let object = |text: Option<&String>| -> Result<serde_json::Value, String> {
        match json(text)? {
            serde_json::Value::Null => Ok(json!({})),
            v @ serde_json::Value::Object(_) => Ok(v),
            other => Err(format!("expected a JSON object, not {other}")),
        }
    };
    let (method, params) = match sub {
        "create" => {
            arity(1, 2)?;
            allowed(&[])?;
            (method::CREATE, json!({"type": positional[0], "data": object(positional.get(1))?}))
        }
        "get" | "delete" => {
            arity(1, 1)?;
            allowed(&[])?;
            (if sub == "get" { method::GET } else { method::DELETE }, json!({"id": positional[0]}))
        }
        "update" => {
            arity(2, 2)?;
            allowed(&[])?;
            (method::UPDATE, json!({"id": positional[0], "patch": object(positional.get(1))?}))
        }
        "query" => {
            arity(1, 1)?;
            allowed(&[])?;
            (method::QUERY, object(positional.first())?)
        }
        "search" => {
            if positional.is_empty() {
                return Err("db search needs words to look for".into());
            }
            allowed(&["type", "limit", "fields"])?;
            let mut params = json!({"text": positional.join(" ")});
            for (flag, value) in flags {
                params[flag.as_str()] = match flag.as_str() {
                    "limit" => json!(
                        value
                            .parse::<u32>()
                            .map_err(|_| format!("--limit must be a whole number, not {value}"))?
                    ),
                    "fields" => json!(value.split(',').filter(|s| !s.is_empty()).collect::<Vec<_>>()),
                    _ => json!(value),
                };
            }
            (method::SEARCH, params)
        }
        "find" => {
            if positional.is_empty() {
                return Err("db find needs text to look for".into());
            }
            allowed(&["types", "limit", "fields"])?;
            // Joined as typed, so a trailing space (a finished word) survives quoting.
            let mut params = json!({"text": positional.join(" ")});
            for (flag, value) in flags {
                params[flag.as_str()] = match flag.as_str() {
                    "limit" => json!(
                        value
                            .parse::<u32>()
                            .map_err(|_| format!("--limit must be a whole number, not {value}"))?
                    ),
                    _ => json!(value.split(',').filter(|s| !s.is_empty()).collect::<Vec<_>>()),
                };
            }
            (method::FIND, params)
        }
        "history" => {
            arity(1, 1)?;
            allowed(&[])?;
            (method::HISTORY, json!({"id": positional[0]}))
        }
        "at" => {
            arity(2, 2)?;
            allowed(&[])?;
            (method::AT, json!({"id": positional[0], "change_set": change_set(&positional[1])?}))
        }
        "changes" => {
            arity(0, 0)?;
            allowed(&["limit"])?;
            let mut params = json!({});
            if let Some((_, v)) = flags.iter().find(|(f, _)| f == "limit") {
                params["limit"] =
                    json!(v.parse::<u32>().map_err(|_| format!("--limit must be a whole number, not {v}"))?);
            }
            (method::CHANGES, params)
        }
        "undo" => {
            arity(1, 1)?;
            allowed(&[])?;
            (method::UNDO, json!({"change_set": change_set(&positional[0])?}))
        }
        "diff" => {
            arity(3, 3)?;
            allowed(&[])?;
            let (from, to) = (change_set(&positional[1])?, change_set(&positional[2])?);
            (method::DIFF, json!({"id": positional[0], "from": from, "to": to}))
        }
        "link" => {
            arity(3, 3)?;
            allowed(&[])?;
            // A dotted field becomes nested objects, as a merge patch needs.
            let mut patch = json!({"$link": positional[2]});
            for key in positional[1].rsplit('.') {
                patch = json!({ key: patch });
            }
            (method::UPDATE, json!({"id": positional[0], "patch": patch}))
        }
        "links" | "blob-info" => {
            arity(1, 1)?;
            allowed(&[])?;
            match sub {
                "links" => (method::LINKS, json!({"id": positional[0]})),
                _ => (method::BLOB_INFO, json!({"hash": positional[0]})),
            }
        }
        "compact" => {
            arity(0, 0)?;
            allowed(&[])?;
            // The first one after a lot of mail was deleted erases it all: minutes.
            return Ok(Command::Call {
                to: protocol::db::SERVICE.into(),
                method: method::COMPACT.into(),
                params: json!({}),
                timeout: Some(VACUUM_TIMEOUT),
            });
        }
        "schemas" | "restore-points" | "take-restore-point" => {
            arity(0, 0)?;
            allowed(&[])?;
            let m = match sub {
                "schemas" => method::SCHEMAS,
                "restore-points" => method::RESTORE_POINTS,
                _ => method::TAKE_RESTORE_POINT,
            };
            (m, json!({}))
        }
        "pin" | "unpin" => {
            arity(2, 2)?;
            allowed(&[])?;
            let set = change_set(&positional[1])?;
            (method::PIN, json!({"id": positional[0], "change_set": set, "pinned": sub == "pin"}))
        }
        "go-back" => {
            if positional.is_empty() {
                return Err("go-back takes a restore point, and documents' ids for only those".into());
            }
            allowed(&[])?;
            let taken: i64 = positional[0]
                .parse()
                .map_err(|_| format!("not a restore point (its `taken`): {}", positional[0]))?;
            let mut params = json!({"taken": taken});
            if positional.len() > 1 {
                params["docs"] = json!(positional[1..]);
            }
            (method::GO_BACK, params)
        }
        "trim" => {
            arity(1, 2)?;
            allowed(&["unset", "batch"])?;
            let mut params = json!({"type": positional[0], "where": object(positional.get(1))?});
            for (flag, value) in flags {
                if flag == "unset" {
                    params["unset"] = json!(value.split(',').filter(|f| !f.is_empty()).collect::<Vec<_>>());
                } else {
                    params["limit"] = json!(
                        value
                            .parse::<u32>()
                            .map_err(|_| format!("--batch must be a whole number, not {value}"))?
                    );
                }
            }
            return Ok(Command::DbTrim { params });
        }
        "bodies" => {
            arity(0, 1)?;
            allowed(&[])?;
            let params = match positional.first().map(|s| s.as_str()) {
                None => json!({}),
                Some("apart") => json!({"apart": true}),
                Some("together") => json!({"apart": false}),
                Some(other) => return Err(format!("bodies are kept apart or together, not {other}")),
            };
            (method::BODIES, params)
        }
        "vacuum" => {
            arity(0, 0)?;
            allowed(&[])?;
            // It rewrites the whole file: minutes for gigabytes on a Pi's SD card.
            return Ok(Command::Call {
                to: protocol::db::SERVICE.into(),
                method: method::VACUUM.into(),
                params: json!({}),
                timeout: Some(VACUUM_TIMEOUT),
            });
        }
        other => return Err(format!("unknown db subcommand {other}")),
    };
    Ok(Command::Call { to: protocol::db::SERVICE.into(), method: method.into(), params, timeout: None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse_str(line: &str) -> Result<(Option<PathBuf>, Command), String> {
        parse(line.split(' ').map(str::to_owned).collect())
    }

    #[test]
    fn parses_each_subcommand() {
        assert_eq!(parse_str("bus list").unwrap(), (None, Command::List));
        assert_eq!(parse_str("bus hello").unwrap().1, Command::Hello);
        assert_eq!(parse_str("bus health").unwrap().1, Command::Health);
        assert_eq!(
            parse_str("--socket /tmp/b.sock bus call db query {\"a\":1} --timeout 250").unwrap(),
            (
                Some("/tmp/b.sock".into()),
                Command::Call {
                    to: "db".into(),
                    method: "query".into(),
                    params: json!({"a": 1}),
                    timeout: Some(Duration::from_millis(250)),
                }
            )
        );
        assert_eq!(
            parse_str("bus call echo ping").unwrap().1,
            Command::Call { to: "echo".into(), method: "ping".into(), params: json!(null), timeout: None }
        );
        assert_eq!(
            parse_str("bus pub a.b 3").unwrap().1,
            Command::Pub { topic: "a.b".into(), data: json!(3) }
        );
        assert_eq!(parse_str("bus sub a.*").unwrap().1, Command::Sub { pattern: "a.*".into() });
        assert_eq!(parse_str("bus tap").unwrap().1, Command::Tap);
        assert_eq!(parse_str("bus echo e").unwrap().1, Command::Echo { name: "e".into() });
        assert_eq!(parse_str("bus bench --size 1024").unwrap().1, Command::Bench { seconds: 2, size: 1024 });
    }

    fn db(method: &str, params: serde_json::Value) -> Command {
        Command::Call { to: "db".into(), method: method.into(), params, timeout: None }
    }

    #[test]
    fn db_subcommands_are_requests_to_the_db_service() {
        assert_eq!(parse_str("db create Note").unwrap().1, db("create", json!({"type": "Note", "data": {}})));
        assert_eq!(
            parse_str("db create Note {\"t\":1}").unwrap().1,
            db("create", json!({"type": "Note", "data": {"t": 1}}))
        );
        assert_eq!(parse_str("db get abc").unwrap().1, db("get", json!({"id": "abc"})));
        assert_eq!(
            parse_str("db link a from.contact b").unwrap().1,
            db("update", json!({"id": "a", "patch": {"from": {"contact": {"$link": "b"}}}}))
        );
        assert_eq!(parse_str("db diff a 0 7").unwrap().1, db("diff", json!({"id": "a", "from": 0, "to": 7})));
        assert_eq!(parse_str("db links a").unwrap().1, db("links", json!({"id": "a"})));
        assert_eq!(parse_str("db restore-points").unwrap().1, db("restore_points", json!({})));
        assert_eq!(parse_str("db restore-points").unwrap().1, db("restore_points", json!({})));
        assert_eq!(parse_str("db go-back 12").unwrap().1, db("go_back", json!({"taken": 12})));
        assert_eq!(
            parse_str("db go-back 12 a b").unwrap().1,
            db("go_back", json!({"taken": 12, "docs": ["a", "b"]}))
        );
        assert!(parse_str("db go-back").is_err() && parse_str("db go-back yesterday").is_err());
        assert_eq!(
            parse_str("db compact").unwrap().1,
            Command::Call {
                to: "db".into(),
                method: "compact".into(),
                params: json!({}),
                timeout: Some(VACUUM_TIMEOUT)
            }
        );
        assert_eq!(
            parse_str("db trim Email").unwrap().1,
            Command::DbTrim { params: json!({"type": "Email", "where": {}}) }
        );
        assert_eq!(
            parse_str("db trim Email {\"date\":{\"$lt\":5}} --unset html,raw --batch 50").unwrap().1,
            Command::DbTrim {
                params: json!({"type": "Email", "where": {"date": {"$lt": 5}}, "unset": ["html", "raw"], "limit": 50})
            }
        );
        assert!(parse_str("db trim").is_err());
        assert!(parse_str("db trim Email --batch lots").is_err());
        assert!(parse_str("db trim Email --limit 5").is_err());
        for (line, params) in [
            ("db bodies", json!({})),
            ("db bodies apart", json!({"apart": true})),
            ("db bodies together", json!({"apart": false})),
        ] {
            let (to, method) = ("db".into(), "bodies".into());
            assert_eq!(parse_str(line).unwrap().1, Command::Call { to, method, params, timeout: None });
        }
        assert!(parse_str("db bodies elsewhere").is_err());
        assert_eq!(
            parse_str("db vacuum").unwrap().1,
            Command::Call {
                to: "db".into(),
                method: "vacuum".into(),
                params: json!({}),
                timeout: Some(VACUUM_TIMEOUT)
            }
        );
        assert_eq!(
            parse_str("db unpin abc 12").unwrap().1,
            db("pin", json!({"id": "abc", "change_set": 12, "pinned": false}))
        );
        assert_eq!(parse_str("db put-blob /tmp/x").unwrap().1, Command::PutBlob { file: "/tmp/x".into() });
        assert_eq!(
            parse_str("screenshot s.png --app org.idealos.editor").unwrap().1,
            Command::Screenshot { out: "s.png".into(), app: Some("org.idealos.editor".into()), drawn: false }
        );
        assert_eq!(
            parse_str("screenshot s.png --drawn").unwrap().1,
            Command::Screenshot { out: "s.png".into(), app: None, drawn: true }
        );
        assert!(parse_str("screenshot").is_err());
        assert!(parse_str("screenshot a.png b.png").is_err());
        assert_eq!(
            parse_str("app install apps/notes --watch").unwrap().1,
            Command::AppInstall { dir: "apps/notes".into(), watch: true }
        );
        assert_eq!(parse_str("app list").unwrap().1, Command::AppList);
        assert_eq!(
            parse_str("app stop org.idealos.notes").unwrap().1,
            Command::AppControl { method: "stop", id: "org.idealos.notes".into() }
        );
        assert_eq!(parse_str("app open d1").unwrap().1, Command::AppOpen { doc: "d1".into() });
        assert_eq!(
            parse_str("app logs org.idealos.notes").unwrap().1,
            Command::AppLogs { id: "org.idealos.notes".into(), follow: false }
        );
        assert_eq!(
            parse_str("app logs org.idealos.notes --follow yes").unwrap().1,
            Command::AppLogs { id: "org.idealos.notes".into(), follow: true }
        );
        assert!(parse_str("app logs a.b --follow maybe").is_err());
        assert!(parse_str("app list --follow yes").is_err(), "only logs follows");
        assert!(parse_str("app open").is_err());
        assert_eq!(
            parse_str("db get-blob abc out.bin").unwrap().1,
            Command::GetBlob { hash: "abc".into(), out: Some("out.bin".into()) }
        );
        let watch = |count| Command::Stream {
            to: "db".into(),
            method: "watch".into(),
            params: json!({"type": "Note"}),
            count,
        };
        assert_eq!(parse_str("db watch {\"type\":\"Note\"}").unwrap().1, watch(None));
        assert_eq!(parse_str("db watch {\"type\":\"Note\"} --count 2").unwrap().1, watch(Some(2)));
        assert_eq!(parse_str("bus stream db watch {\"type\":\"Note\"} --count 2").unwrap().1, watch(Some(2)));
        assert_eq!(parse_str("db delete abc").unwrap().1, db("delete", json!({"id": "abc"})));
        assert_eq!(
            parse_str("db update abc {\"t\":null}").unwrap().1,
            db("update", json!({"id": "abc", "patch": {"t": null}}))
        );
        assert_eq!(
            parse_str("db query {\"type\":\"Note\"}").unwrap().1,
            db("query", json!({"type": "Note"}))
        );
        assert_eq!(
            parse_str("db search quarterly report --type Email --limit 5").unwrap().1,
            db("search", json!({"text": "quarterly report", "type": "Email", "limit": 5}))
        );
        assert_eq!(
            parse_str("db search report --fields from,date").unwrap().1,
            db("search", json!({"text": "report", "fields": ["from", "date"]}))
        );
        assert_eq!(
            parse_str("db find dinner wi --types Email,Event --fields from --limit 5").unwrap().1,
            db(
                "find",
                json!({"text": "dinner wi", "types": ["Email", "Event"], "fields": ["from"], "limit": 5})
            )
        );
        for bad in [
            "db",
            "db get",
            "db update abc",
            "db create Note [1]",
            "db search",
            "db search x --limit y",
            "db find",
            "db find x --type Email",
            "db drop x",
            "db watch",
            "app install",
            "app list x",
            "app reboot",
            "db get a --watch",
            "db link a b",
            "db diff a b c",
            "db put-blob",
            "db get-blob",
            "db restore-points now",
            "db watch [1]",
            "db watch {} --count x",
            "db watch {} --limit 1",
            "bus stream db",
            "db get a --type x",
        ] {
            assert!(parse_str(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn parses_style_commands() {
        assert_eq!(parse_str("style get").unwrap().1, Command::StyleGet { target: "system".into() });
        assert_eq!(parse_str("style get builtin").unwrap().1, Command::StyleGet { target: "builtin".into() });
        assert_eq!(
            parse_str("style set app:org.idealos.notes -").unwrap().1,
            Command::StyleSet { target: Some("app:org.idealos.notes".into()), file: "-".into() }
        );
        assert_eq!(
            parse_str("style reset system").unwrap().1,
            Command::StyleSet { target: Some("system".into()), file: String::new() }
        );
        for bad in ["style set builtin x.css", "style set notes x.css", "style check", "style paint system"] {
            assert!(parse_str(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn parses_backup_commands() {
        let backup = |method: &str, params: serde_json::Value, timeout: Option<Duration>| Command::Call {
            to: "backup".into(),
            method: method.into(),
            params,
            timeout,
        };
        let hour = Some(Duration::from_secs(3600));
        assert_eq!(parse_str("backup status").unwrap().1, backup("status", json!({}), None));
        assert_eq!(
            parse_str("backup now sda1").unwrap().1,
            backup("back_up", json!({"drive": "sda1"}), hour)
        );
        assert_eq!(
            parse_str("backup restore sda1 0123456789abcdef/backup-1-2.db").unwrap().1,
            backup("restore", json!({"drive": "sda1", "name": "0123456789abcdef/backup-1-2.db"}), hour)
        );
        assert_eq!(
            parse_str("backup offsite setup https://backup.example.com ABCD-EFGH").unwrap().1,
            backup(
                "offsite_setup",
                json!({"server": "https://backup.example.com", "invite": "ABCD-EFGH"}),
                Some(Duration::from_secs(120))
            )
        );
        assert_eq!(
            parse_str("backup offsite setup https://b.example ABCD pi").unwrap().1,
            backup(
                "offsite_setup",
                json!({"server": "https://b.example", "invite": "ABCD", "name": "pi"}),
                Some(Duration::from_secs(120))
            )
        );
        assert_eq!(parse_str("backup forget-drives").unwrap().1, backup("forget_drives", json!({}), None));
        assert_eq!(
            parse_str("backup offsite now").unwrap().1,
            backup("offsite_back_up", json!({}), Some(Duration::from_secs(86400)))
        );
        for (text, keep) in [("backup offsite test", false), ("backup offsite test keep", true)] {
            assert_eq!(
                parse_str(text).unwrap().1,
                backup("offsite_test", json!({"keep": keep}), Some(Duration::from_secs(86400)))
            );
        }
        assert_eq!(
            parse_str("backup offsite mail include").unwrap().1,
            backup("offsite_settings", json!({"leave_out_mail": false}), None)
        );
        assert_eq!(
            parse_str("backup offsite limit 500000").unwrap().1,
            backup("offsite_settings", json!({"limit": 500000}), None)
        );
        for bad in [
            "backup now",
            "backup list a b",
            "backup eject sda1",
            "backup status --limit 2",
            "backup offsite",
            "backup offsite setup https://b.example",
            "backup offsite mail maybe",
            "backup offsite limit fast",
            "backup offsite now please",
            "backup offsite test twice",
            "backup offsite prune",
        ] {
            assert!(parse_str(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn parses_perm_commands() {
        let perm = |method: &str, params: serde_json::Value| Command::Call {
            to: "perm".into(),
            method: method.into(),
            params,
            timeout: None,
        };
        assert_eq!(parse_str("perm list").unwrap().1, perm("grants", json!({})));
        assert_eq!(parse_str("perm list org.x.a").unwrap().1, perm("grants", json!({"app": "org.x.a"})));
        assert_eq!(
            parse_str(
                "perm grant org.x.a {\"capability\":\"network\"} {\"type\":\"Note\",\"access\":[\"read\"]}"
            )
            .unwrap()
            .1,
            perm(
                "grant",
                json!({"app": "org.x.a", "rules": [{"capability": "network"}, {"type": "Note", "access": ["read"]}]})
            )
        );
        assert_eq!(parse_str("perm revoke 3 4").unwrap().1, perm("revoke", json!({"ids": [3, 4]})));
        assert_eq!(
            parse_str("perm revoke --app org.x.a").unwrap().1,
            perm("revoke", json!({"ids": [], "app": "org.x.a"}))
        );
        assert_eq!(parse_str("perm audit --limit 5").unwrap().1, perm("audit", json!({"limit": 5})));
        for bad in [
            "perm",
            "perm grant org.x.a",
            "perm grant org.x.a [1]",
            "perm revoke",
            "perm revoke x",
            "perm audit --limit x",
            "perm forget",
        ] {
            assert!(parse_str(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn rejects_bad_usage() {
        for bad in [
            "",
            "db list",
            "bus",
            "bus frobnicate",
            "bus list extra",
            "bus call db",
            "bus call db query {not json",
            "bus call db query --timeout soon",
            "bus list --timeout 5",
            "bus bench --seconds",
            "--socket",
        ] {
            assert!(parse_str(bad).is_err(), "{bad:?} should be refused");
        }
    }
}
