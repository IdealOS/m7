//! A small made-up archive, for tests and screenshots (app-shot): a few
//! articles about the solar system, linked as Kiwix's Wikipedia links them.

use std::path::Path;

use crate::zim::write::Writer;

/// The demo archive's file name.
pub const DEMO_ID: &str = "solar-system_en_demo.zim";

fn page(title: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{title}</title><link rel=\"stylesheet\" href=\"./-/style.css\"></head><body><h1>{title}</h1>{body}</body></html>"
    )
}

/// The demo archive's bytes.
pub fn demo() -> Vec<u8> {
    let mut w = Writer::new();
    w.metadata("Title", "Solar System")
        .metadata("Description", "A few articles about the Sun and its planets")
        .metadata("Language", "eng")
        .metadata("Date", "2026-12-01")
        .main("Solar_System");
    w.article(
        "Solar_System",
        "Solar System",
        &page(
            "Solar System",
            "<p>The <b>Solar System</b> is the <a href=\"Sun\">Sun</a> and everything that orbits it: eight planets, \
             their moons, and countless smaller bodies.</p>\
             <h2>Planets</h2><ul>\
             <li><a href=\"Mercury\">Mercury</a>, the smallest and closest to the Sun</li>\
             <li><a href=\"Earth\">Earth</a>, the only planet known to have life</li>\
             <li><a href=\"Mars\">Mars</a>, the red planet</li></ul>\
             <h2>See also</h2><p><a href=\"Moon\">The Moon</a> · <a href=\"Luna\">Luna</a></p>",
        ),
    );
    w.article(
        "Sun",
        "Sun",
        &page(
            "Sun",
            "<p>The <b>Sun</b> is the star at the centre of the <a href=\"Solar_System\">Solar System</a>. \
             Its light takes about eight minutes to reach <a href=\"Earth\">Earth</a>.</p>\
             <table><tr><th>Age</th><td>4.6 billion years</td></tr><tr><th>Surface</th><td>5,772 K</td></tr></table>",
        ),
    );
    w.article(
        "Mercury",
        "Mercury",
        &page("Mercury", "<p><b>Mercury</b> goes round the <a href=\"Sun\">Sun</a> every 88 days.</p>"),
    );
    w.article(
        "Earth",
        "Earth",
        &page(
            "Earth",
            "<p><b>Earth</b> is the third planet from the <a href=\"Sun\">Sun</a>. It has one natural satellite, \
             the <a href=\"Moon#Orbit\">Moon</a>.</p><h2 id=\"Oceans\">Oceans</h2><p>Water covers about 71% of its surface.</p>",
        ),
    );
    w.article(
        "Mars",
        "Mars",
        &page("Mars", "<p><b>Mars</b> is the fourth planet. Its red colour comes from iron oxide.</p>"),
    );
    w.article(
        "Moon",
        "Moon",
        &page(
            "Moon",
            "<p>The <b>Moon</b> is <a href=\"Earth\">Earth</a>'s only natural satellite.</p>\
             <h2 id=\"Orbit\">Orbit</h2><p>It goes round Earth about every 27 days.</p>",
        ),
    );
    w.redirect("Luna", "Luna", "Moon");
    w.bytes()
}

/// Write the demo archive into `dir`.
pub fn write_demo(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(DEMO_ID), demo())
}
