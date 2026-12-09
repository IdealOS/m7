//! The HTML email performance corpus (crates/simplehtml/tests/perf, made by
//! tools/gen-email-corpus), for the benches: common shapes of real-world
//! HTML mail, from a builder's nested marketing tables to a long reply chain.

/// Each email's name and HTML.
pub const EMAILS: &[(&str, &str)] = &[
    ("marketing", include_str!("../../../../simplehtml/tests/perf/marketing.html")),
    ("responsive", include_str!("../../../../simplehtml/tests/perf/responsive.html")),
    ("reply-chain", include_str!("../../../../simplehtml/tests/perf/reply-chain.html")),
    ("statement", include_str!("../../../../simplehtml/tests/perf/statement.html")),
    ("digest", include_str!("../../../../simplehtml/tests/perf/digest.html")),
    ("photos", include_str!("../../../../simplehtml/tests/perf/photos.html")),
    ("mixed", include_str!("../../../../simplehtml/tests/perf/mixed.html")),
    ("nested", include_str!("../../../../simplehtml/tests/perf/nested.html")),
    ("stories-40", include_str!("../../../../simplehtml/tests/perf/stories-40.html")),
    ("stories-400", include_str!("../../../../simplehtml/tests/perf/stories-400.html")),
];

/// The email called `name`.
#[allow(dead_code)]
pub fn email(name: &str) -> Option<&'static str> {
    EMAILS.iter().find(|(n, _)| *n == name).map(|(_, html)| *html)
}

/// The emails' names, for a usage line.
#[allow(dead_code)]
pub fn names() -> String {
    EMAILS.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")
}
