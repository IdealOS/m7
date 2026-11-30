//! `import-reader`: reads music tags and picture sizes for importd, and lists a
//! computer's shares over a connection importd opened, sandboxed.
//!
//! importd starts it with one end of a socket pair as its standard input and
//! sends it open files to read (see `importd::reader`). It opens nothing itself:
//! its sandbox lets it open no files and make no sockets, as a user that owns
//! nothing. It reads until importd closes the socket, then exits.

use std::os::fd::FromRawFd;
use std::os::unix::net::UnixStream;

fn main() {
    // SAFETY: importd made standard input a socket for this process alone.
    let sock = unsafe { UnixStream::from_raw_fd(0) };
    let mut message = vec![0u8; importd::reader::MAX_MESSAGE];
    loop {
        let (n, fd) = match importd::reader::recv_fd(&sock, &mut message) {
            Ok(Some(got)) => got,
            Ok(None) => return,
            Err(e) => {
                eprintln!("import-reader: {e}");
                std::process::exit(1);
            }
        };
        let (reply, artwork) = if message.first() == Some(&b's') {
            (importd::reader::answer_shares(&message[1..n], std::net::TcpStream::from(fd)), Vec::new())
        } else {
            importd::reader::answer(&message[..n], &mut std::fs::File::from(fd))
        };
        if let Err(e) = importd::reader::write_reply(&sock, &reply, &artwork) {
            eprintln!("import-reader: {e}");
            std::process::exit(1);
        }
    }
}
