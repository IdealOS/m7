//! `remote-helper`: speaks SSH and SFTP for remoted, in a sandbox. Its
//! standard input is the TCP connection to the server, which remoted opened;
//! its standard output is a Unix socket to remoted, which asks it what to do
//! (see `remoted::wire`). It holds no private key: remoted signs its login.

use std::os::fd::{FromRawFd, OwnedFd};

fn main() {
    // SAFETY: remoted starts this program with these two descriptors, and
    // nothing else here uses them.
    let (tcp, control) = unsafe { (OwnedFd::from_raw_fd(0), OwnedFd::from_raw_fd(1)) };
    let tcp = std::net::TcpStream::from(tcp);
    let control = std::os::unix::net::UnixStream::from(control);
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build();
    let result = runtime.map_err(|e| e.to_string()).and_then(|rt| {
        rt.block_on(async {
            tcp.set_nonblocking(true)?;
            control.set_nonblocking(true)?;
            let tcp = tokio::net::TcpStream::from_std(tcp)?;
            let control = tokio::net::UnixStream::from_std(control)?;
            remoted::helper::run(tcp, control).await
        })
        .map_err(|e| e.to_string())
    });
    if let Err(e) = result {
        eprintln!("remote-helper: {e}");
        std::process::exit(1);
    }
}
