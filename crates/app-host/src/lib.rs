//! `app-host`: one app's process. It runs the app in QuickJS ([`runtime`]) with
//! the bus, from its TypeScript sources ([`modules`]) or a JavaScript bundle, and
//! installs apps ([`install`]).

pub mod install;
pub mod intl;
pub mod logline;
pub mod modules;
pub mod runtime;
pub mod temporal;
