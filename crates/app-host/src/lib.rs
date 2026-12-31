//! `app-host`: one app's process. It runs the app ([`runtime`]) with
//! the bus, from its TypeScript sources ([`modules`]) or a JavaScript bundle, and
//! installs apps ([`install`]).

mod host;
pub mod install;
pub mod intl;
mod js;
pub mod logline;
pub mod modules;
pub mod runtime;
mod sound;
mod surface;
pub mod temporal;
mod wasm;
mod workers;
