//! List a computer's shares the way import-reader does, without a sandbox:
//! `cargo run -p importd --example smb-shares -- HOST USER [PORT]`, with the
//! password in SMB_PASSWORD (none if unset).

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [host, user, rest @ ..] = args.as_slice() else {
        eprintln!("usage: smb-shares HOST USER [PORT]   (password in SMB_PASSWORD)");
        std::process::exit(2);
    };
    let port: u16 = rest.first().and_then(|p| p.parse().ok()).unwrap_or(445);
    let password = std::env::var("SMB_PASSWORD").unwrap_or_default();
    let stream = std::net::TcpStream::connect((host.as_str(), port)).expect("connect");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
    match importd::smb::list_shares(stream, host, user, &password) {
        Ok(shares) => {
            for s in shares {
                println!("{}  {}", s.name, s.comment);
            }
        }
        Err(e) => {
            eprintln!("smb-shares: {e}");
            std::process::exit(1);
        }
    }
}
