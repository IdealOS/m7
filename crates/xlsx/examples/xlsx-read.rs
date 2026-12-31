//! `cargo run -p xlsx --example xlsx-read -- file.xlsx [copy.xlsx]`: what's read from an
//! Excel file, and that written as another.

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("a file to read");
    match xlsx::read(&std::fs::read(&path).expect("a file to read")) {
        Ok(s) => {
            println!("{}", serde_json::to_string_pretty(&s).expect("plain data"));
            if let Some(to) = args.next() {
                std::fs::write(to, xlsx::write(&s)).expect("somewhere to write");
            }
        }
        Err(e) => println!("Can't read it: {e}"),
    }
}
