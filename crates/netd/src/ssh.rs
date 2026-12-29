//! Signing in to this device over SSH: whether it's on, and turning it on and off.
//!
//! The image's `ssh-login` script does the work (it runs the server and keeps the
//! password's hash on `/data`; it starts SSH again at boot, desktop or not). netd makes
//! the password, a new one each time SSH is turned on, and never logs or keeps it:
//! whoever asked shows it once.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;

use protocol::net::{SshOnResult, SshState, SshStatus};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::Error;

/// Where the image keeps the script.
pub const SCRIPT: &str = "/usr/libexec/idealos/ssh-login";

/// The letters and digits of a password: none that look alike (0 o, 1 l i).
const ALPHABET: &[u8; 31] = b"abcdefghjkmnpqrstuvwxyz23456789";

/// How SSH is turned on and off.
pub enum Ssh {
    /// The image's script.
    Script(PathBuf),
    /// Pretend, for development and tests: whether it's on.
    Fake(Mutex<bool>),
    /// This system has no such script (a Mac).
    None,
}

impl Ssh {
    /// The script at `path`, if it's there.
    pub fn at(path: &Path) -> Ssh {
        if path.exists() { Ssh::Script(path.to_owned()) } else { Ssh::None }
    }

    pub async fn status(&self) -> Result<SshStatus, Error> {
        let state = match self {
            Ssh::Script(path) => match run(path, "status", None).await?.trim() {
                "on" => SshState::On,
                "off" => SshState::Off,
                "always" => SshState::Always,
                other => return Err(Error::unavailable(format!("ssh-login said {other:?}"))),
            },
            Ssh::Fake(on) if *on.lock().unwrap() => SshState::On,
            Ssh::Fake(_) => SshState::Off,
            Ssh::None => SshState::Unavailable,
        };
        Ok(SshStatus { state })
    }

    /// Turn it on with a new password. Anyone connected with the old one is put off.
    pub async fn on(&self) -> Result<SshOnResult, Error> {
        let password = match self {
            Ssh::Script(path) => {
                let password = password()?;
                run(path, "on", Some(&password)).await?;
                password
            }
            Ssh::Fake(on) => {
                *on.lock().unwrap() = true;
                // The same every time, for the screenshots.
                "k7mw-q2rt-x9fp-h4dn".into()
            }
            Ssh::None => return Err(unavailable()),
        };
        Ok(SshOnResult { user: "root".into(), password })
    }

    pub async fn off(&self) -> Result<(), Error> {
        match self {
            Ssh::Script(path) => run(path, "off", None).await.map(drop),
            Ssh::Fake(on) => {
                *on.lock().unwrap() = false;
                Ok(())
            }
            Ssh::None => Err(unavailable()),
        }
    }
}

fn unavailable() -> Error {
    Error::unavailable("this system has no SSH server")
}

/// Run the script's `command`, with `input` as its standard input; what it printed.
async fn run(script: &Path, command: &str, input: Option<&str>) -> Result<String, Error> {
    let failed = |e: std::io::Error| Error::unavailable(format!("ssh-login {command}: {e}"));
    let mut child = Command::new(script)
        .arg(command)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        // To the log: not a pipe, which the server it starts would hold open.
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(failed)?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        stdin.write_all(format!("{input}\n").as_bytes()).await.map_err(failed)?;
    }
    let out = child.wait_with_output().await.map_err(failed)?;
    if !out.status.success() {
        return Err(Error::unavailable(format!("SSH couldn't be turned {command}: see the system's log")));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A new password: four groups of four, about 79 bits, so guessing it over the
/// network is hopeless.
fn password() -> Result<String, Error> {
    let mut letters = Vec::with_capacity(16);
    while letters.len() < 16 {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(|e| Error::unavailable(format!("random bytes: {e}")))?;
        // Only bytes below the last multiple of 31, so each letter is as likely.
        letters.extend(bytes.iter().filter(|b| **b < 248).map(|b| ALPHABET[usize::from(b % 31)]));
    }
    letters.truncate(16);
    let groups: Vec<&str> = letters.chunks(4).map(|g| std::str::from_utf8(g).expect("ASCII")).collect();
    Ok(groups.join("-"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn passwords_are_new_each_time_and_easy_to_read_out() {
        let (a, b) = (password().unwrap(), password().unwrap());
        assert_ne!(a, b);
        assert_eq!(a.split('-').map(str::len).collect::<Vec<_>>(), [4, 4, 4, 4]);
        assert!(a.bytes().all(|c| c == b'-' || ALPHABET.contains(&c)), "{a}");
    }

    #[tokio::test]
    async fn the_script_gets_the_password_on_standard_input() {
        let dir = std::env::temp_dir().join(format!("netd-ssh-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("ssh-login");
        std::fs::write(
            &script,
            "#!/bin/sh\ncd \"$(dirname \"$0\")\"\ncase $1 in\nstatus) [ -f got ] && echo on || echo off;;\non) cat >got;;\noff) rm got;;\nesac\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ssh = Ssh::at(&script);
        assert_eq!(ssh.status().await.unwrap().state, SshState::Off);
        let on = ssh.on().await.unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("got")).unwrap(), format!("{}\n", on.password));
        assert_eq!(ssh.status().await.unwrap().state, SshState::On);
        ssh.off().await.unwrap();
        assert_eq!(ssh.status().await.unwrap().state, SshState::Off);
        assert!(ssh.off().await.is_err(), "a script that fails is an error");
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(Ssh::at(&script).status().await.unwrap().state, SshState::Unavailable);
    }
}
