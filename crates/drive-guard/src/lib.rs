//! After a computer wakes, whether the drive Moxon runs from is still there. A USB drive
//! may not be back in time: the kernel waits 2 s for it, and after that it's a new drive,
//! while everything mounted from the old one fails for good. The desktop goes on drawing
//! from memory, but nothing can be opened, saved or signed in to, and it looks frozen
//! (#1785).
//!
//! A drive that's there can fail too: the kernel refuses to read one that says it's
//! removable, as most USB drives do, until it's opened again (see `drive`).
//!
//! So before each sleep session starts a helper ([`Helper`], which runs [`run`]). It opens
//! what it will need and locks all of itself in memory. After the wake it opens the drive
//! again, reads it past the kernel's cache, and gives it [`watch::WAIT`]. If the drive
//! answers, the helper says so and ends. If not, it stops every other program, takes the
//! screen and the input from the compositor, and shows a message with a button that
//! restarts. By then nothing may need the drive: not a program, a font or a library.
//! With the lid closed the computer's own screen stays dark until it's opened. On the
//! charger it waits for that; on battery it turns off after [`watch::CLOSED`].
//!
//! - [`watch`] decides, from what's read: whether to go on, tell the user or turn off.
//! - `drive` reads the drive, on a thread of its own, as a read may never return.
//! - [`kernel_log`] picks what the kernel said about it, without serial numbers.
//! - [`facts`] makes sentences of it that may tell a bad drive from a bad port.
//! - [`message`] draws, into memory; `screen` puts that on the display.
//! - [`input`] makes presses and moves of the kernel's input events.
//! - `power` restarts and turns off, and reads the lid and the battery.

pub mod facts;
pub mod input;
pub mod kernel_log;
pub mod message;
pub mod watch;

#[cfg(target_os = "linux")]
mod drive;
#[cfg(target_os = "linux")]
mod helper;
#[cfg(target_os = "linux")]
mod power;
#[cfg(target_os = "linux")]
mod screen;

mod start;
pub use start::Helper;

/// The argument that makes session's program the helper. After it comes the compositor's
/// process id, or 0, and then what the helpers before it said, each an argument.
pub const ARGUMENT: &str = "--drive-guard";

/// Be the helper, for the compositor with process id `compositor`. `before` is what
/// [`Helper::woke`] returned at each wake since the computer started.
pub fn run(compositor: Option<u32>, before: Vec<String>) {
    #[cfg(target_os = "linux")]
    helper::run(compositor, before);
    #[cfg(not(target_os = "linux"))]
    let _ = (compositor, before);
}
