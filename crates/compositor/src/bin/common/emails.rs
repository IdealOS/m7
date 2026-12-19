//! The HTML email performance corpus (fixtures/html/perf, made by
//! simplehtml's tools/gen-email-corpus), for the benches: common shapes of real-world
//! HTML mail, from a builder's nested marketing tables to a long reply chain.

/// Each email's name and HTML, or its simplehtml tree as JSON (the ads).
pub const EMAILS: &[(&str, &str)] = &[
    ("marketing", include_str!("../../../../../fixtures/html/perf/marketing.html")),
    ("responsive", include_str!("../../../../../fixtures/html/perf/responsive.html")),
    ("reply-chain", include_str!("../../../../../fixtures/html/perf/reply-chain.html")),
    ("statement", include_str!("../../../../../fixtures/html/perf/statement.html")),
    ("digest", include_str!("../../../../../fixtures/html/perf/digest.html")),
    ("photos", include_str!("../../../../../fixtures/html/perf/photos.html")),
    ("mixed", include_str!("../../../../../fixtures/html/perf/mixed.html")),
    ("nested", include_str!("../../../../../fixtures/html/perf/nested.html")),
    ("stories-40", include_str!("../../../../../fixtures/html/perf/stories-40.html")),
    ("stories-400", include_str!("../../../../../fixtures/html/perf/stories-400.html")),
    // Real advertising mail, anonymized (simplehtml's tools/anonymize-email --tree): trees,
    // as maild keeps an email, not HTML.
    ("ad-01", include_str!("../../../../../fixtures/html/perf/ad-01.json")),
    ("ad-02", include_str!("../../../../../fixtures/html/perf/ad-02.json")),
    ("ad-03", include_str!("../../../../../fixtures/html/perf/ad-03.json")),
    ("ad-04", include_str!("../../../../../fixtures/html/perf/ad-04.json")),
    ("ad-05", include_str!("../../../../../fixtures/html/perf/ad-05.json")),
    ("ad-06", include_str!("../../../../../fixtures/html/perf/ad-06.json")),
    ("ad-07", include_str!("../../../../../fixtures/html/perf/ad-07.json")),
    ("ad-08", include_str!("../../../../../fixtures/html/perf/ad-08.json")),
    ("ad-09", include_str!("../../../../../fixtures/html/perf/ad-09.json")),
    ("ad-10", include_str!("../../../../../fixtures/html/perf/ad-10.json")),
    ("ad-11", include_str!("../../../../../fixtures/html/perf/ad-11.json")),
    ("ad-12", include_str!("../../../../../fixtures/html/perf/ad-12.json")),
    ("ad-13", include_str!("../../../../../fixtures/html/perf/ad-13.json")),
    ("ad-14", include_str!("../../../../../fixtures/html/perf/ad-14.json")),
    ("ad-15", include_str!("../../../../../fixtures/html/perf/ad-15.json")),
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
