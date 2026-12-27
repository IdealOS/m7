//! A service's command line, from a declared list of what it takes.
//!
//! Every service takes `--socket PATH`. Beyond that it declares its flags and its
//! options with a value, and anything else on the command line is an error that
//! prints the usage line and exits 2. `--help` prints the usage line.
//!
//! ```no_run
//! use bus_client::args::{Args, Spec};
//! let args = Args::from_env(&Spec { program: "feedd", flags: &["--fake"], values: &[("--state", "DIR")] });
//! let (socket, fake, state) = (args.socket(), args.flag("--fake"), args.path("--state"));
//! ```

use std::path::PathBuf;

/// What a service's command line may hold, besides `--socket PATH`.
pub struct Spec {
    pub program: &'static str,
    /// Options that are there or not, such as `--fake`.
    pub flags: &'static [&'static str],
    /// Options that take a value, with what the usage line calls it: `("--state", "DIR")`.
    pub values: &'static [(&'static str, &'static str)],
}

const SOCKET: (&str, &str) = ("--socket", "PATH");

impl Spec {
    /// `usage: feedd [--socket PATH] [--state DIR] [--fake]`
    pub fn usage(&self) -> String {
        let mut usage = format!("usage: {}", self.program);
        for (name, what) in std::iter::once(&SOCKET).chain(self.values) {
            usage.push_str(&format!(" [{name} {what}]"));
        }
        for flag in self.flags {
            usage.push_str(&format!(" [{flag}]"));
        }
        usage
    }
}

/// A command line read against its [`Spec`].
#[derive(Debug)]
pub struct Args {
    program: &'static str,
    usage: String,
    flags: Vec<&'static str>,
    values: Vec<(&'static str, String)>,
}

impl Args {
    /// This process's command line. One that doesn't fit the spec ends the process
    /// with the problem and the usage line (exit 2); `--help` prints the usage line.
    pub fn from_env(spec: &Spec) -> Args {
        match Args::parse(spec, std::env::args().skip(1)) {
            Ok(Some(args)) => args,
            Ok(None) => {
                println!("{}", spec.usage());
                std::process::exit(0);
            }
            Err(problem) => crate::service::usage_error(spec.program, &problem, &spec.usage()),
        }
    }

    /// `args` against `spec`: `None` for `--help`. An option given twice keeps the
    /// last value.
    pub fn parse(spec: &Spec, args: impl IntoIterator<Item = String>) -> Result<Option<Args>, String> {
        let mut found =
            Args { program: spec.program, usage: spec.usage(), flags: Vec::new(), values: Vec::new() };
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            if arg == "--help" || arg == "-h" {
                return Ok(None);
            }
            if let Some(flag) = spec.flags.iter().find(|f| **f == arg) {
                found.flags.push(flag);
            } else if let Some((name, what)) =
                std::iter::once(&SOCKET).chain(spec.values).find(|(n, _)| *n == arg)
            {
                let value = args.next().ok_or_else(|| format!("{name} needs a {}", what.to_lowercase()))?;
                found.values.retain(|(n, _)| n != name);
                found.values.push((name, value));
            } else {
                return Err(format!("unknown argument {arg}"));
            }
        }
        Ok(Some(found))
    }

    /// Whether the flag `name` was given.
    pub fn flag(&self, name: &str) -> bool {
        self.flags.contains(&name)
    }

    /// The value given for the option `name`.
    pub fn value(&self, name: &str) -> Option<&str> {
        self.values.iter().find(|(n, _)| *n == name).map(|(_, v)| v.as_str())
    }

    /// The value given for the option `name`, as a path.
    pub fn path(&self, name: &str) -> Option<PathBuf> {
        self.value(name).map(PathBuf::from)
    }

    /// The bus socket to connect to, if one was named (see
    /// [`crate::service::connect_and_claim`]).
    pub fn socket(&self) -> Option<PathBuf> {
        self.path(SOCKET.0)
    }

    /// End the process over something wrong that the command line could have put
    /// right: the problem and the usage line, exit 2.
    pub fn fail(&self, problem: &str) -> ! {
        crate::service::usage_error(self.program, problem, &self.usage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: Spec = Spec { program: "feedd", flags: &["--fake"], values: &[("--state", "DIR")] };

    fn parse(args: &[&str]) -> Result<Option<Args>, String> {
        Args::parse(&SPEC, args.iter().map(|a| (*a).to_owned()))
    }

    #[test]
    fn the_usage_line_lists_the_socket_then_what_was_declared() {
        assert_eq!(SPEC.usage(), "usage: feedd [--socket PATH] [--state DIR] [--fake]");
        let bare = Spec { program: "netd", flags: &[], values: &[] };
        assert_eq!(bare.usage(), "usage: netd [--socket PATH]");
    }

    #[test]
    fn declared_options_are_read_in_any_order_and_the_last_value_wins() {
        let args =
            parse(&["--state", "/a", "--fake", "--socket", "/run/bus", "--state", "/b"]).unwrap().unwrap();
        assert!(args.flag("--fake"));
        assert_eq!(args.value("--state"), Some("/b"));
        assert_eq!(args.path("--state"), Some(PathBuf::from("/b")));
        assert_eq!(args.socket(), Some(PathBuf::from("/run/bus")));
        let none = parse(&[]).unwrap().unwrap();
        assert!(!none.flag("--fake"));
        assert_eq!((none.value("--state"), none.socket()), (None, None));
    }

    #[test]
    fn anything_else_is_an_error_and_help_is_not() {
        assert_eq!(parse(&["--stat", "/a"]).unwrap_err(), "unknown argument --stat");
        assert_eq!(parse(&["extra"]).unwrap_err(), "unknown argument extra");
        assert_eq!(parse(&["--state"]).unwrap_err(), "--state needs a dir");
        assert_eq!(parse(&["--socket"]).unwrap_err(), "--socket needs a path");
        assert!(parse(&["--fake", "--help"]).unwrap().is_none());
        assert!(parse(&["-h"]).unwrap().is_none());
    }
}
