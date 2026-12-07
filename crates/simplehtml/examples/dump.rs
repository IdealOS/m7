//! Prints the simple HTML tree of a file: `cargo run -p simplehtml --example dump FILE [BAND]`.
fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("a file");
    let band: usize = args.next().map(|b| b.parse().expect("a band number")).unwrap_or(0);
    let doc = simplehtml::normalize(&std::fs::read_to_string(path).expect("readable"));
    print!("{}", doc.dump(band));
}
