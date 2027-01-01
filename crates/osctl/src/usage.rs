//! Every osctl command, written once.
//!
//! The usage text, `osctl help`, and the check that the parser takes each of
//! them are all made from [`COMMANDS`]. Before, a command was written three
//! times (the doc at the top of `main.rs`, the usage text, the parser) and the
//! first two had drifted apart: each listed commands the other didn't (#1436).
//!
//! A command's form uses these marks, which [`sample`] also reads:
//! `WORD` in capitals stands for a value, `WORD...` for one or more, `[...]` is
//! optional, `a|b` is a choice of words, and `(A | B)` a choice of forms.

/// Each command: its form after `osctl [--socket PATH]`, and what it does.
pub const COMMANDS: &[(&str, &str)] = &[
    ("boot status", "this Pi's root slot and tryboot state"),
    ("boot tryboot", "make the next boot (only) boot tryboot.txt"),
    ("boot again", "on an EFI PC, make the next boot (only) the entry this one came from"),
    ("bus list", "services and connection count"),
    ("bus health", "how every service is: its build, memory, and whether it is behind"),
    ("bus hello", "this connection's number and identity"),
    ("bus call TO METHOD [JSON] [--timeout MS]", ""),
    ("bus stream TO METHOD [JSON] [--count N]", "a streamed request; parts as JSON lines"),
    ("bus pub TOPIC [JSON]", ""),
    ("bus sub PATTERN", "print publications as JSON lines"),
    ("bus tap", "print every message the broker sees"),
    ("bus echo NAME", "serve NAME, answering with the params"),
    ("bus bench [--seconds N] [--size BYTES]", ""),
    ("db create TYPE [JSON]", "create a document; prints it"),
    ("db get ID", ""),
    ("db update ID JSON", "apply a JSON merge patch"),
    ("db delete ID", ""),
    ("db query JSON", "e.g. '{\"type\": \"Note\", \"where\": {\"done\": false}}'"),
    ("db search WORDS... [--type TYPE] [--limit N] [--fields F,G]", ""),
    ("db find TEXT... [--types A,B] [--limit N] [--fields F,G]", ""),
    ("db history ID", "every change to a document"),
    ("db at ID CHANGE_SET", "a document as it was then"),
    ("db changes [--limit N]", "recent change sets"),
    ("db undo CHANGE_SET", "revert a change set (undo an undo to redo)"),
    ("db watch JSON [--count N]", "a live query: its result, then changes, as JSON lines"),
    ("db diff ID FROM TO", "fields changed between two change sets (FROM 0: creation)"),
    ("db link ID FIELD TARGET", "set FIELD of ID to a link to TARGET"),
    ("db links ID", "links out of and into a document"),
    ("db schemas", "the system types' JSON Schemas"),
    ("db restore-points", "list restore points (all documents but mail), newest first"),
    ("db take-restore-point", "take one now, if anything changed (dbd does hourly)"),
    ("db go-back TAKEN [ID...]", "put everything, or those documents, back as it was in one"),
    ("db pin ID CHANGE_SET", "keep a version through history compaction"),
    ("db unpin ID CHANGE_SET", ""),
    ("db compact", "compact history now (dbd does daily)"),
    (
        "db trim TYPE [WHERE] [--unset F,G] [--batch N]",
        "drop matching documents' history (and fields F, G) for good",
    ),
    ("db vacuum", "shrink the database file to what's in use (stops dbd meanwhile)"),
    (
        "db bodies [apart | together]",
        "say where emails' text is kept, or move it: compressed on its own, or back",
    ),
    ("db put-blob FILE", "store a file as a blob; prints its hash"),
    ("db get-blob HASH [OUT]", "write a blob to OUT (default: standard output)"),
    ("db blob-info HASH", ""),
    ("app install DIR [--watch]", "build (if DIR is sources), install and launch an app"),
    ("app list", "installed apps, and which are running"),
    ("app launch ID", "(re)start an installed app through session"),
    ("app stop ID", ""),
    (
        "app uninstall ID [--yes yes]",
        "say what removing an app would take away; with --yes, stop it and remove it (its documents stay)",
    ),
    ("app open DOC", "show a document in the app that opens its type (a PDF in Reader)"),
    ("app logs ID [--follow yes]", "what an app printed, kept by session; --follow waits for more"),
    ("perm list [APP]", "grants: every app's, or one app's"),
    (
        "perm grant APP RULE...",
        "e.g. '{\"type\": \"Note\", \"access\": [\"read\"]}' '{\"capability\": \"network\"}'; lasts until the app is next installed (at each start, for the image's apps)",
    ),
    ("perm revoke ID...", "remove grants by id"),
    ("perm revoke --app APP", "remove every grant of an app"),
    ("perm audit [--limit N]", "the audit log, newest first"),
    ("style get [TARGET]", "a sheet's edits (TARGET: system, app:ID, or builtin)"),
    (
        "style set TARGET FILE",
        "make FILE (- for standard input) TARGET's edits, listing what its mistakes leave out",
    ),
    ("style check FILE", "check a sheet; lists each mistake and where it is"),
    ("import drives", "the USB drives plugged in, as usb:SERIAL sources"),
    ("import computers", "computers sharing files on the local network (Bonjour)"),
    ("import shares HOST USER", "the folders HOST shares with USER (signing in with the kept password)"),
    ("import login HOST USER", "keep a share's password (read from standard input)"),
    (
        "import browse SOURCE [PATH]",
        "list a folder of usb:SERIAL, smb://user@host[:port]/share (or dir:/path)",
    ),
    ("import run SOURCE PATH...", "import files and folders, following progress"),
    ("import status", ""),
    ("import refresh", "fill in thumbnails and dates for pictures imported before"),
    ("import undo CHANGE_SET", "take an import back"),
    (
        "pdf render DOC PAGES [--width W[,W2...]] [--height H] [--out FILE.png] [--hold SECS] [--pause MS]",
        "have pdfd draw pages (3, 1-14 or 1,5) of a Document, written as page-N.png: 1200 wide and as tall as the page, unless asked; further widths resize each page as zooming does; --hold keeps them all attached that long, and --pause waits after each page, as someone reading does",
    ),
    (
        "print DOC [--printer NAME|ID|ipp://HOST/ipp/print] [--pages N[-M]] [--copies N] [--media NAME] [--sides one|long|short] [--color yes|no] [--dpi N] [--out FILE.pwg]",
        "print a Document (on the default printer), following it to the end",
    ),
    ("print jobs", "what's printing"),
    ("print cancel JOB", "cancel a job"),
    ("print default [NAME|none]", "which printer is the default, or make it one"),
    ("printers", "the printers on the network, and what they can do (needs no bus)"),
    ("style reset TARGET", "remove TARGET's edits"),
    ("audio status", "what's playing, and the queue"),
    ("audio watch", "a line for each change"),
    ("audio outputs", "where sound can go"),
    ("audio inputs", "the microphones"),
    (
        "audio record FILE [--seconds N] [--rate HZ]",
        "record the microphone to a WAV file (5 s, 16000 Hz), and say how loud it was",
    ),
    ("audio play ID... [--start N]", "play tracks"),
    ("audio play --album NAME [--artist NAME] [--start N]", "play an album"),
    ("audio enqueue ID... [--next yes]", "add tracks to the queue, or next in it"),
    ("audio enqueue --album NAME [--next yes]", "add an album"),
    ("audio pause", ""),
    ("audio resume", ""),
    ("audio toggle", "pause or resume"),
    ("audio stop", ""),
    ("audio next", ""),
    ("audio previous", ""),
    ("audio clear", "empty the queue"),
    ("audio jump N", "play the queue from its Nth track"),
    ("audio remove N", "take the Nth track out of the queue"),
    ("audio seek SECS", ""),
    ("audio volume V", "0 to 1"),
    ("audio shuffle on|off", ""),
    ("audio repeat off|all|one", ""),
    ("battery", "how full the battery is, whether it's charging, the time left and its health"),
    ("bluetooth status", "the adapter and its devices"),
    ("bluetooth watch", "a line for each change"),
    ("bluetooth scan [--seconds N]", "look for devices nearby (10 s)"),
    ("bluetooth pair DEVICE", "by address or name"),
    ("bluetooth connect DEVICE", "by address or name"),
    ("bluetooth disconnect DEVICE", "by address or name"),
    ("bluetooth forget DEVICE", "by address or name"),
    ("bluetooth power on|off", ""),
    ("backup forget-drives", "no more reminders to back up to a USB drive"),
    ("backup status", "drives, and any backup or restore in progress"),
    ("backup setup DRIVE", "make a drive (sda1) a backup drive"),
    ("backup now DRIVE", "back up to it now"),
    ("backup list DRIVE", "the backups on it, newest first"),
    ("backup restore DRIVE NAME", "restore one (undoable, with db undo)"),
    ("backup offsite status", "whether offsite backup is set up, and how the last one went"),
    ("backup offsite setup SERVER INVITE [NAME]", "set up offsite backup; prints the recovery code, once"),
    ("backup offsite now", "back up offsite now (only what changed goes up)"),
    (
        "backup offsite test [keep]",
        "restore the newest offsite backup into a scratch directory and compare it with the live data",
    ),
    (
        "backup offsite check-code",
        "check the recovery code (typed, not shown), so it can also reset the password vault's passphrase",
    ),
    ("backup offsite mail leave-out|include", "mail in offsite backups (left out by default)"),
    ("backup offsite limit BYTES", "upload rate, bytes a second (0: no limit)"),
    ("jellyfin status", "the Jellyfin server signed in to, and how syncing goes"),
    ("jellyfin login ADDRESS USER", "sign in (the password read from standard input)"),
    ("jellyfin sync", "sync the library now"),
    ("jellyfin logout", "sign out, deleting the library's documents"),
    ("passwords status", "whether the password vault is set up and unlocked"),
    ("passwords setup", "give the vault its passphrase (read from standard input)"),
    ("passwords unlock", "unlock the vault (the passphrase read from standard input)"),
    ("passwords lock", "lock the vault"),
    ("passwords passphrase", "change the vault's passphrase"),
    ("passwords reset", "set a new passphrase with the backup recovery code"),
    ("passwords list", "every login's title, username and sites; never a password"),
    ("mail status", "the account, and how syncing goes"),
    ("mail sync", "sync now"),
    (
        "mail login [--client FILE [--print yes]]",
        "sign in to Gmail: on the device in Web, or with --client in this computer's browser (see mail.rs)",
    ),
    ("mail connect", "sign in with login --print's JSON, from standard input"),
    ("mail disconnect", "forget the sign-in (the mail stays)"),
    (
        "mail backfill on|off [--since YYYY-MM-DD | --days N]",
        "fetch older mail (back to a date, or the last N days), or stop",
    ),
    ("mail css", "how many emails use each CSS feature the renderer leaves out (counts only)"),
    ("inspect windows", "app windows, frontmost first"),
    ("inspect background", "the desktop background and what animating it costs"),
    ("inspect tree [--window N | --app ID] [--json yes]", "a window's nodes and where layout put them"),
    ("inspect at X Y", "the nodes under a point, outermost first"),
    ("inspect overlay [off | PART on|off ...]", "the on-screen overlay: hover, outlines, flash"),
    ("inspect lint [--window N | --app ID]", "layout mistakes, in one window or all of them"),
    ("inspect set NODE PROP=VALUE... [--window N | --app ID]", "change how a node looks while it runs"),
    ("inspect reset [NODE [PROP...]] [--window N | --app ID]", "put back the app's own props"),
    (
        "inspect click (X Y | --node N | --text T) [--right yes] [--double yes] [--mods cmd,shift,...] [--window N | --app ID] [--settle MS]",
        "click, as a person would",
    ),
    ("inspect move (X Y | --node N | --text T) [--window N | --app ID] [--settle MS]", "move the pointer"),
    ("inspect type TEXT... [--window N | --app ID] [--settle MS]", "type text"),
    ("inspect key KEY [--mods cmd,shift,...] [--window N | --app ID] [--settle MS]", "press a key"),
    ("inspect action ID [--window N | --app ID] [--settle MS]", "run a menu action"),
    (
        "inspect scroll DX DY [X Y | --node N | --text T] [--window N | --app ID] [--settle MS]",
        "turn the wheel",
    ),
    (
        "inspect drag X1 Y1 X2 Y2 [--steps N] [--pace MS] [--window N | --app ID] [--settle MS]",
        "press, move and let go",
    ),
    ("screenshot OUT.png [--app ID] [--drawn]", "a picture of the screen, or of one app's window"),
];

/// The commands that need no bus, and so take no `--socket`.
const NO_BUS: &[&str] = &["boot", "printers"];

/// A command's group: its first word.
pub fn group(form: &str) -> &str {
    form.split(' ').next().unwrap_or(form)
}

/// The groups, in the order they first appear.
pub fn groups() -> Vec<&'static str> {
    let mut groups: Vec<&str> = Vec::new();
    for (form, _) in COMMANDS {
        if !groups.contains(&group(form)) {
            groups.push(group(form));
        }
    }
    groups
}

/// One command, as a line of help.
fn line(form: &str, help: &str) -> String {
    let socket = if NO_BUS.contains(&group(form)) { "" } else { "[--socket PATH] " };
    let command = format!("osctl {socket}{form}");
    if help.is_empty() { command } else { format!("{command}\n      {help}") }
}

/// The help for one group, or for every command.
pub fn help(only: Option<&str>) -> String {
    let lines: Vec<String> = COMMANDS
        .iter()
        .filter(|(form, _)| only.is_none_or(|g| group(form) == g))
        .map(|(form, help)| line(form, help))
        .collect();
    lines.join("\n")
}

/// What to say after a mistake on the command line that started with `first`:
/// that group's commands when it is one, and otherwise the groups there are.
pub fn after_mistake(first: Option<&str>) -> String {
    match first.filter(|g| groups().contains(g)) {
        Some(g) => format!("usage:\n{}", help(Some(g))),
        None => format!(
            "usage: osctl [--socket PATH] COMMAND ..., where COMMAND is one of: {}\n       osctl help [COMMAND] lists them",
            groups().join(", ")
        ),
    }
}

/// A command line that fits `form`, for checking the parser against the table:
/// values filled in, optional parts left out, the first of each choice taken.
#[cfg(test)]
pub fn sample(form: &str) -> Vec<String> {
    // Optional parts go, innermost first.
    let mut text = form.to_owned();
    while let Some(open) = text.rfind('[') {
        let close = open + text[open..].find(']').expect("a ] for each [");
        text.replace_range(open..=close, "");
    }
    // The first of a choice of forms.
    while let Some(open) = text.rfind('(') {
        let close = open + text[open..].find(')').expect("a ) for each (");
        let first = text[open + 1..close].split(" | ").next().unwrap_or("").to_owned();
        text.replace_range(open..=close, &first);
    }
    text.split_whitespace().map(|word| value(word.split('|').next().unwrap_or(word))).collect()
}

/// A value for a placeholder; any other word is itself.
#[cfg(test)]
fn value(word: &str) -> String {
    let name = word.trim_end_matches("...");
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') {
        return match word {
            "OUT.png" => "/tmp/out.png".into(),
            "PROP=VALUE..." => "gap=4".into(),
            other => other.into(),
        };
    }
    match name {
        "JSON" | "WHERE" => "{}",
        "RULE" => r#"{"capability": "network"}"#,
        "N" | "M" | "X" | "Y" | "X1" | "Y1" | "X2" | "Y2" | "DX" | "DY" | "SECS" | "MS" | "BYTES" | "JOB" => {
            "1"
        }
        "CHANGE_SET" | "FROM" | "TO" | "TAKEN" | "NODE" | "ID" => "7",
        "V" => "0.5",
        "PAGES" => "1-2",
        "FILE" | "DIR" | "OUT" | "PATH" => "/tmp/x",
        "SOURCE" => "dir:/tmp",
        "TARGET" => "system",
        "ADDRESS" | "SERVER" => "https://example.com",
        _ => "x",
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sample_fits_its_form() {
        assert_eq!(sample("db get ID"), ["db", "get", "7"]);
        assert_eq!(sample("bus call TO METHOD [JSON] [--timeout MS]"), ["bus", "call", "7", "x"]);
        assert_eq!(sample("audio shuffle on|off"), ["audio", "shuffle", "on"]);
        assert_eq!(
            sample("inspect click (X Y | --node N | --text T) [--right yes]"),
            ["inspect", "click", "1", "1"]
        );
        assert_eq!(sample("inspect reset [NODE [PROP...]] [--window N | --app ID]"), ["inspect", "reset"]);
        assert_eq!(sample("perm grant APP RULE..."), ["perm", "grant", "x", r#"{"capability": "network"}"#]);
    }

    #[test]
    fn help_is_for_one_group_or_all() {
        let bus = help(Some("bus"));
        assert!(
            bus.starts_with("osctl [--socket PATH] bus list\n      services and connection count"),
            "{bus}"
        );
        assert!(!bus.contains("osctl [--socket PATH] db "));
        assert!(help(None).contains("osctl printers\n"), "no --socket for what needs no bus");
        assert_eq!(help(None).lines().filter(|l| l.starts_with("osctl ")).count(), COMMANDS.len());
        assert!(after_mistake(Some("db")).starts_with("usage:\nosctl [--socket PATH] db create"));
        let lost = after_mistake(Some("nonsense"));
        assert!(lost.contains("one of: boot, bus, db, app, perm"), "{lost}");
        assert_eq!(after_mistake(None), lost);
    }

    #[test]
    fn no_command_is_listed_twice() {
        for (i, (form, _)) in COMMANDS.iter().enumerate() {
            assert!(!COMMANDS[..i].iter().any(|(other, _)| other == form), "{form}");
        }
    }
}
