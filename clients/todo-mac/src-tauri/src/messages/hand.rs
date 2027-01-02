//! Having the Mac's Messages app send a text, and whether macOS lets this app ask it to.

use std::ffi::c_void;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use serde::Serialize;

const MESSAGES: &str = "com.apple.MobileSMS";
/// How long the script may take. It gives up on Messages by itself before that.
const PATIENCE: Duration = Duration::from_secs(25);

/// It says `before` and an error's number if it got nowhere near sending. An error of the
/// sending itself is the script's own, as the text may have gone out all the same.
///
/// The text comes on the standard input: arguments are there for every user of the Mac to
/// see. It's never part of the script.
const SCRIPT: &str = r#"use framework "Foundation"
use scripting additions
on run argv
	set bytes to (current application's NSFileHandle's fileHandleWithStandardInput())'s readDataToEndOfFile()
	set said to (current application's NSString's alloc()'s initWithData:bytes encoding:4) as text
	with timeout of 10 seconds
		tell application id "com.apple.MobileSMS"
			try
				set there to chat id (item 1 of argv)
				set found to id of there
			on error number n
				return "before " & n
			end try
			send said to there
		end tell
	end timeout
	return "sent"
end run"#;

/// Whether macOS lets this app control Messages.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Permission {
    /// Messages isn't running, so there's no telling.
    #[default]
    Unknown,
    Unasked,
    Allowed,
    Refused,
}

/// Why a text wasn't sent, or may not have been.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// macOS doesn't let this app. It surely wasn't, as with the next two.
    Refused,
    /// Messages has no such chat.
    NoChat,
    NotStarted,
    /// Something went wrong when it may have been on its way.
    Unsure,
}

/// What sends texts: Messages, or a stand-in.
pub trait Hand: Send + Sync {
    /// With `ask`, macOS asks the user if it hasn't yet, and this returns once they've answered.
    fn permission(&self, ask: bool) -> Permission;
    /// Send `text` to the chat with the GUID `chat`. That it went well is only what Messages says.
    fn send(&self, chat: &str, text: &str) -> Result<(), Trouble>;
    /// How long after it's asked to send something that may take to be in the database.
    fn patience(&self) -> Duration {
        Duration::from_secs(45)
    }
}

/// Sends nothing: a trial's.
pub struct Still;

impl Hand for Still {
    fn permission(&self, _: bool) -> Permission {
        Permission::Refused
    }

    fn send(&self, _: &str, _: &str) -> Result<(), Trouble> {
        Err(Trouble::Refused)
    }
}

/// The Messages app, by way of a script.
pub struct MessagesApp {
    osascript: PathBuf,
    patience: Duration,
}

impl Default for MessagesApp {
    fn default() -> MessagesApp {
        MessagesApp { osascript: "/usr/bin/osascript".into(), patience: PATIENCE }
    }
}

impl Hand for MessagesApp {
    fn permission(&self, ask: bool) -> Permission {
        let mut now = permission(MESSAGES, ask);
        // Only an app that's running can be asked about.
        if ask && now == Permission::Unknown {
            let opened = Command::new("/usr/bin/open").args(["-g", "-j", "-b", MESSAGES]).status();
            if !opened.is_ok_and(|s| s.success()) {
                log::warn!("messages: couldn't open Messages");
                return now;
            }
            let start = Instant::now();
            while now == Permission::Unknown && start.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(200));
                now = permission(MESSAGES, ask);
            }
        }
        now
    }

    fn send(&self, chat: &str, text: &str) -> Result<(), Trouble> {
        let mut child = Command::new(&self.osascript)
            .args(["-e", SCRIPT, "--", chat])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // It may quote what it was given.
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                log::warn!("messages: osascript: {e}");
                Trouble::NotStarted
            })?;
        let mut input = child.stdin.take().expect("it's piped");
        // The longest text fits a pipe, so this doesn't wait for the script.
        if input.write_all(text.as_bytes()).is_err() {
            drop(input);
            let _ = child.kill();
            let _ = child.wait();
            return Err(Trouble::Unsure);
        }
        drop(input);
        let ended = wait(&mut child, self.patience);
        let Some(status) = ended else {
            log::warn!("messages: the script took too long");
            return Err(Trouble::Unsure);
        };
        let mut said = String::new();
        let _ = child.stdout.take().expect("it's piped").read_to_string(&mut said);
        match (status.success(), said.trim()) {
            (true, "sent") => Ok(()),
            (true, "before -1743" | "before -1744") => Err(Trouble::Refused),
            (true, "before -1728") => Err(Trouble::NoChat),
            (true, before) if before.starts_with("before ") => {
                log::warn!("messages: {before}");
                Err(Trouble::NotStarted)
            }
            _ => {
                log::warn!("messages: the script ended with {status}");
                Err(Trouble::Unsure)
            }
        }
    }
}

/// None if it took longer than `patience`, and was ended.
fn wait(child: &mut Child, patience: Duration) -> Option<ExitStatus> {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if start.elapsed() < patience => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Show the user where to allow it.
pub fn show_settings() {
    let pane = "x-apple.systempreferences:com.apple.preference.security?Privacy_Automation";
    if let Err(e) = Command::new("/usr/bin/open").arg(pane).status() {
        log::warn!("System Settings: {e}");
    }
}

/// Apple's `AEDesc`, which it packs.
#[repr(C, packed(2))]
struct Desc {
    kind: u32,
    data: *mut c_void,
}

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn AECreateDesc(kind: u32, data: *const c_void, size: isize, result: *mut Desc) -> i16;
    fn AEDisposeDesc(desc: *mut Desc) -> i16;
    fn AEDeterminePermissionToAutomateTarget(target: *const Desc, class: u32, id: u32, ask: u8) -> i32;
}

fn permission(app: &str, ask: bool) -> Permission {
    let any = u32::from_be_bytes(*b"****");
    let mut to = Desc { kind: 0, data: std::ptr::null_mut() };
    // SAFETY: `app` is there for as long as it says, and is copied. `to` is disposed of once,
    // and only if it was made.
    let answer = unsafe {
        let kind = u32::from_be_bytes(*b"bund");
        if AECreateDesc(kind, app.as_ptr().cast(), app.len() as isize, &mut to) != 0 {
            return Permission::Unknown;
        }
        let answer = AEDeterminePermissionToAutomateTarget(&to, any, any, u8::from(ask));
        AEDisposeDesc(&mut to);
        answer
    };
    match answer {
        0 => Permission::Allowed,
        -1743 => Permission::Refused,
        -1744 => Permission::Unasked,
        // Not running.
        -600 => Permission::Unknown,
        other => {
            log::warn!("messages: asking about {app}: {other}");
            Permission::Unknown
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// A stand-in for osascript that does `then` once it has kept what it was given.
    fn stand_in(name: &str, then: &str) -> (MessagesApp, PathBuf) {
        let dir = std::env::temp_dir().join(format!("companion-hand-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let osascript = dir.join("osascript");
        let d = dir.display();
        let script = format!("#!/bin/sh\nprintf '%s\\n' \"$@\" >'{d}/args'\ncat >'{d}/text'\n{then}\n");
        std::fs::write(&osascript, script).unwrap();
        std::fs::set_permissions(&osascript, std::fs::Permissions::from_mode(0o700)).unwrap();
        (MessagesApp { osascript, patience: Duration::from_secs(5) }, dir)
    }

    #[test]
    fn the_text_is_given_as_it_is_and_not_as_an_argument() {
        let (app, dir) = stand_in("text", "echo sent");
        let text = "-e \"quoted\" \\ & (do shell script \"x\")\nit's 👋🏽 é";
        assert_eq!(app.send("any;-;ada", text), Ok(()));
        assert_eq!(std::fs::read_to_string(dir.join("text")).unwrap(), text);
        let args = std::fs::read_to_string(dir.join("args")).unwrap();
        assert_eq!(args, format!("-e\n{SCRIPT}\n--\nany;-;ada\n"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_what_surely_wasnt_sent_is_said_not_to_be() {
        let ends = [
            ("echo before -1743", Trouble::Refused),
            ("echo before -1728", Trouble::NoChat),
            ("echo before -1712", Trouble::NotStarted),
            ("exit 1", Trouble::Unsure),
            ("echo before -1743; exit 1", Trouble::Unsure),
            ("true", Trouble::Unsure),
            ("exec sleep 30", Trouble::Unsure),
        ];
        for (i, (then, trouble)) in ends.into_iter().enumerate() {
            let (mut app, dir) = stand_in(&format!("end{i}"), then);
            if then.contains("sleep") {
                app.patience = Duration::from_millis(300);
            }
            assert_eq!(app.send("any;-;ada", "hi"), Err(trouble), "{then}");
            std::fs::remove_dir_all(dir).unwrap();
        }
        let none = MessagesApp { osascript: "/nowhere/osascript".into(), patience: PATIENCE };
        assert_eq!(none.send("any;-;ada", "hi"), Err(Trouble::NotStarted));
    }

    #[test]
    fn an_app_that_isnt_running_cant_be_asked_about() {
        assert_eq!(permission("org.moxon-os.there-is-no-such-app", false), Permission::Unknown);
    }
}
