//! The menu bar clock finds the `time.zone` setting's zone even where the
//! system's zoneinfo hides it. In a test binary of its own, since it sets an
//! environment variable.

use std::time::{Duration, UNIX_EPOCH};

use compositor::shell::{clock_text, zone_named};

#[test]
fn the_clock_finds_zones_the_systems_zoneinfo_hides() {
    // A zoneinfo laid out like the Pi image's: `Europe` is a symlink to
    // `posix/Europe`, which jiff's zoneinfo reader takes for a file, so it finds
    // no `Europe/Paris` there (and doesn't fall back to its bundled copy).
    let zoneinfo = std::env::temp_dir().join(format!("compositor-zoneinfo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&zoneinfo);
    for (region, city) in [("Europe", "Paris"), ("America", "Los_Angeles"), ("Asia", "Tokyo")] {
        let posix = format!("posix/{region}");
        std::fs::create_dir_all(zoneinfo.join(&posix)).unwrap();
        std::fs::write(zoneinfo.join(&posix).join(city), b"not used").unwrap();
        std::os::unix::fs::symlink(&posix, zoneinfo.join(region)).unwrap();
    }
    // SAFETY: the only test in this binary, set before anything reads it.
    unsafe { std::env::set_var("TZDIR", &zoneinfo) };

    // 2026-07-01 12:00 UTC.
    let noon = UNIX_EPOCH + Duration::from_secs(1_782_907_200);
    let shown = ["Europe/Paris", "America/Los_Angeles", "Asia/Tokyo", "UTC"]
        .map(|name| zone_named(name).map(|zone| clock_text(noon, Some(&zone))));
    let _ = std::fs::remove_dir_all(&zoneinfo);
    assert_eq!(shown, ["14:00", "05:00", "21:00", "12:00"].map(|t| Some(t.to_owned())));
}
