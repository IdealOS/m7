//! List the computers sharing files on the local network, as importd's
//! `computers` finds them: `cargo run -p importd --example smb-browse`.

fn main() {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
    match rt.block_on(importd::mdns::browse(std::time::Duration::from_millis(1500))) {
        Ok(found) if found.is_empty() => println!("no computers sharing files answered"),
        Ok(found) => {
            for f in found {
                let at = f.address.map_or("no address".to_string(), |a| a.to_string());
                println!("{}  {}:{}  {at}", f.name, f.host, f.port);
            }
        }
        Err(e) => eprintln!("smb-browse: {e}"),
    }
}
