//! `pdf-worker`: reads one PDF for pdfd and draws its pages, sandboxed.
//!
//! pdfd starts it with one end of a socket pair as its standard input and sends
//! it the document's bytes as a descriptor (see `pdfd::worker`). It opens
//! nothing itself: its sandbox lets it open no files and make no sockets, as a
//! user that owns nothing, with a cap on its memory. It draws pages until pdfd
//! closes the socket, then exits.

use std::os::fd::FromRawFd;
use std::os::unix::net::UnixStream;

fn main() {
    // SAFETY: pdfd made standard input a socket for this process alone.
    let sock = unsafe { UnixStream::from_raw_fd(0) };
    if let Err(e) = pdfd::worker::serve(&sock) {
        eprintln!("pdf-worker: {e}");
        std::process::exit(1);
    }
}
