//! `cargo run -p docx --example docx-read -- file.docx [copy.docx]`: what's read from a
//! Word file, and that written as another.

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("a file to read");
    match docx::read(&std::fs::read(&path).expect("a file to read")) {
        Ok(w) => {
            println!("{}", serde_json::to_string_pretty(&w).expect("plain data"));
            if let Some(to) = args.next() {
                std::fs::write(to, docx::write(&w)).expect("somewhere to write");
            }
        }
        Err(e) => println!("Can't read it: {e}"),
    }
}
