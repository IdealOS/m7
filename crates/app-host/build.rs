//! Link app-host as a fixed-address (non-PIE) executable on Linux.
//!
//! ICU4X's compiled data (src/intl) is tens of thousands of pointers. In a PIE
//! the dynamic linker rewrites every one at each exec, in every app process:
//! about 30,000 relocations, +3 ms of startup and +0.9 MB of private dirty memory
//! on the Pi, even for apps that never touch `Intl`. Linked at a fixed address
//! they're resolved once, at link time, and the data stays clean pages shared by
//! all app processes. The cost: app-host's own image isn't randomized (ASLR still
//! moves its libraries, heap and stack). macOS requires PIE, so only Linux.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-link-arg-bin=app-host=-no-pie");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
