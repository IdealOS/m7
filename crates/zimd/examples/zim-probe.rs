//! `cargo run --release -p zimd --example zim-probe -- FILE.zim [TEXT]`: what
//! an archive is, how long opening, a title search and its first article take,
//! and how big that article's tree is (made here, unsandboxed).

use std::time::Instant;

use zimd::zim::Archive;

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(path) = args.next() else {
        eprintln!("usage: zim-probe FILE.zim [TEXT]");
        std::process::exit(2);
    };
    let text = args.next().unwrap_or_else(|| "Moon".into());
    let t = Instant::now();
    let a = Archive::open(&path).expect("open");
    println!("open: {:?} ({:?} layout, {} articles)", t.elapsed(), a.layout(), a.article_count().unwrap());
    println!("metadata: {:?}", a.metadata().unwrap());
    let t = Instant::now();
    let hits = a.search_titles(&text, 10).expect("search");
    println!("search {text:?}: {:?}, {:?}", t.elapsed(), hits.iter().map(|h| &h.title).collect::<Vec<_>>());
    let path = hits.first().map(|h| h.path.clone());
    let entry = match path {
        Some(p) => a.get_by_path(&p).unwrap().unwrap(),
        None => a.main_entry().unwrap().expect("a main page"),
    };
    let t = Instant::now();
    let (html, mime) = a.read_content(&entry).expect("read");
    println!("read {:?}: {:?}, {} bytes of {mime}", entry.title, t.elapsed(), html.len());
    let t = Instant::now();
    let doc = zimd::worker::work(&html);
    let json = serde_json::to_vec(&doc).unwrap();
    println!(
        "tree: {:?}, {} nodes, {} links, {} bytes of JSON, truncated {}",
        t.elapsed(),
        doc.nodes.len(),
        doc.links.len(),
        json.len(),
        doc.truncated
    );
    if std::env::var_os("ZIM_HTML").is_some() {
        println!("{}", String::from_utf8_lossy(&html));
    }
}
