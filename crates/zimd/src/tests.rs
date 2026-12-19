use super::*;
use serde_json::json;

fn zimd() -> (tempdir::Dir, Zimd) {
    let dir = tempdir::Dir::new();
    fake::write_demo(dir.path()).unwrap();
    let tree: Tree = Arc::new(|html| serde_json::to_value(worker::work(html)).map_err(|e| e.to_string()));
    let z = Zimd::new(dir.path().to_owned(), tree);
    (dir, z)
}

/// A folder of its own, removed after.
mod tempdir {
    pub struct Dir(std::path::PathBuf);
    impl Dir {
        pub fn new() -> Dir {
            use std::sync::atomic::{AtomicU32, Ordering};
            static N: AtomicU32 = AtomicU32::new(0);
            let p = std::env::temp_dir().join(format!(
                "zimd-test-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&p).unwrap();
            Dir(p)
        }
        pub fn path(&self) -> &std::path::Path {
            &self.0
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

fn run<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
}

fn texts(tree: &Value) -> String {
    tree["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| n["kind"]["Text"].as_str())
        .collect::<Vec<_>>()
        .join("")
}

#[test]
fn lists_the_archives_in_the_folder() {
    let (dir, z) = zimd();
    std::fs::write(dir.path().join("broken.zim"), b"not a zim").unwrap();
    std::fs::write(dir.path().join("notes.txt"), b"hi").unwrap();
    let r = run(z.handle(method::ARCHIVES, Value::Null)).unwrap();
    let r: ArchivesResult = serde_json::from_value(r).unwrap();
    assert_eq!(r.archives.len(), 1, "the broken one and the text file are left out");
    let a = &r.archives[0];
    assert_eq!((a.id.as_str(), a.title.as_str()), (fake::DEMO_ID, "Solar System"));
    assert_eq!(a.language.as_deref(), Some("eng"));
    assert_eq!(a.articles, 7);
}

#[test]
fn finds_titles_ignoring_case_shortest_first() {
    let (_dir, z) = zimd();
    let r = run(z.handle(method::SEARCH, json!({"archive": fake::DEMO_ID, "text": "m"}))).unwrap();
    let r: ZimSearchResult = serde_json::from_value(r).unwrap();
    let titles: Vec<&str> = r.hits.iter().map(|h| h.title.as_str()).collect();
    assert_eq!(titles, ["Mars", "Moon", "Mercury"]);
    let r = run(z.handle(method::SEARCH, json!({"archive": fake::DEMO_ID, "text": "SOLAR s", "limit": 1})))
        .unwrap();
    assert_eq!(r["hits"], json!([{"title": "Solar System", "path": "Solar_System"}]));
    let empty = run(z.handle(method::SEARCH, json!({"archive": fake::DEMO_ID, "text": " "})));
    assert_eq!(empty.unwrap_err().code, bus_code::BAD_REQUEST);
}

#[test]
fn gives_the_main_page_and_follows_links_and_redirects() {
    let (_dir, z) = zimd();
    let main: Article =
        serde_json::from_value(run(z.handle(method::ARTICLE, json!({"archive": fake::DEMO_ID}))).unwrap())
            .unwrap();
    assert_eq!((main.path.as_str(), main.title.as_str()), ("Solar_System", "Solar System"));
    assert!(texts(&main.html_tree).contains("eight planets"));
    assert!(main.html_tree["links"].as_array().unwrap().contains(&json!("Sun")));

    let moon = run(
        z.handle(method::ARTICLE, json!({"archive": fake::DEMO_ID, "path": "Luna", "from": "Solar_System"}))
    )
    .unwrap();
    assert_eq!(moon["path"], "Moon", "a redirect is followed");
    let orbit = run(
        z.handle(method::ARTICLE, json!({"archive": fake::DEMO_ID, "path": "Moon#Orbit", "from": "Earth"}))
    )
    .unwrap();
    assert_eq!((orbit["path"].as_str(), orbit["fragment"].as_str()), (Some("Moon"), Some("Orbit")));
}

#[test]
fn says_what_isnt_there() {
    let (_dir, z) = zimd();
    let e = run(z.handle(method::ARTICLE, json!({"archive": fake::DEMO_ID, "path": "Pluto"}))).unwrap_err();
    assert_eq!(e.code, code::NOT_FOUND);
    for id in ["nope.zim", "../secret.zim", "/etc/passwd", "solar.txt"] {
        let e = run(z.handle(method::ARTICLE, json!({"archive": id}))).unwrap_err();
        assert_eq!(e.code, code::NOT_FOUND, "{id}");
    }
}

#[test]
fn a_random_article_is_an_article() {
    let (_dir, z) = zimd();
    for _ in 0..20 {
        let hit = run(z.handle(method::RANDOM, json!({"archive": fake::DEMO_ID}))).unwrap();
        assert_ne!(hit["path"], "Luna", "never a redirect");
    }
}

#[test]
fn links_resolve_against_the_page_they_are_on() {
    assert_eq!(resolve("Moon", Some("Earth")), ("Moon".into(), None));
    assert_eq!(resolve("Caf%C3%A9#Hist%C3%B3ria", Some("Earth")), ("Café".into(), Some("História".into())));
    assert_eq!(resolve("../I/m/x.png", Some("A/Earth")), ("I/m/x.png".into(), None));
    assert_eq!(resolve("Paris", Some("A/Earth")), ("A/Paris".into(), None));
    assert_eq!(resolve("./AC/DC", Some("Bands/List")), ("Bands/AC/DC".into(), None));
    assert_eq!(resolve("#Oceans", Some("Earth")), ("Earth".into(), Some("Oceans".into())));
    assert_eq!(resolve("../../../../etc", Some("Earth")), ("etc".into(), None));
    assert_eq!(resolve("100%", None), ("100%".into(), None));
}

#[test]
fn archive_ids_are_file_names() {
    assert!(valid_id("wikipedia_en_all_nopic_2026-09.zim"));
    assert!(valid_id("Wiki.ZIM"));
    for bad in ["", ".zim", "a/b.zim", "../b.zim", "b.txt", ".hidden.zim"] {
        assert!(!valid_id(bad), "{bad:?}");
    }
}
