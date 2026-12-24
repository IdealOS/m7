//! `page-worker`: makes a PDF of one page for printd, sandboxed (see `pages::worker`).

use std::os::fd::FromRawFd;
use std::os::unix::net::UnixStream;

fn main() {
    // SAFETY: printd made standard input a socket for this process alone.
    let sock = unsafe { UnixStream::from_raw_fd(0) };
    if let Err(e) = pages::worker::serve(&sock) {
        eprintln!("page-worker: {e}");
        std::process::exit(1);
    }
}
