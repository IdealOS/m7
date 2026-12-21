//! Where the sun is overhead at a moment: the subsolar point, for the real-time
//! globe background (#111).
//!
//! The low-precision formulas of the Astronomical Almanac (as NOAA's and the US
//! Naval Observatory's calculators give them): the sun's mean longitude and mean
//! anomaly give its ecliptic longitude, from which come its declination (the
//! subsolar latitude) and right ascension. Greenwich sidereal time then turns
//! the right ascension into a longitude on the turning Earth. They're good to
//! about 0.01° from 1950 to 2050, far finer than a pixel of the globe.

use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds since 1970 to the Julian date.
const UNIX_JD: f64 = 2_440_587.5;
/// J2000.0, the epoch the formulas count days from.
const J2000: f64 = 2_451_545.0;

/// The point on the Earth the sun is straight above at `secs` seconds after
/// 1970 (UTC): latitude and longitude in degrees, north and east positive,
/// longitude from -180 to 180.
pub fn subsolar(secs: f64) -> (f64, f64) {
    let n = secs / 86_400.0 + UNIX_JD - J2000;
    let mean_lon = 280.460 + 0.985_647_4 * n;
    let anomaly = (357.528 + 0.985_600_3 * n).to_radians();
    let ecliptic = (mean_lon + 1.915 * anomaly.sin() + 0.020 * (2.0 * anomaly).sin()).to_radians();
    let obliquity = (23.439 - 0.000_000_4 * n).to_radians();
    let declination = (obliquity.sin() * ecliptic.sin()).asin();
    let right_ascension = (obliquity.cos() * ecliptic.sin()).atan2(ecliptic.cos());
    let sidereal = 280.460_618_37 + 360.985_647_366_29 * n;
    let lon = (right_ascension.to_degrees() - sidereal + 180.0).rem_euclid(360.0) - 180.0;
    (declination.to_degrees(), lon)
}

/// [`subsolar`] at `at`.
pub fn subsolar_at(at: SystemTime) -> (f64, f64) {
    let secs = match at.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs_f64(),
        Err(e) => -e.duration().as_secs_f64(),
    };
    subsolar(secs)
}

/// How high the sun stands over the horizon at (`lat`, `lon`), in degrees, when
/// it's overhead at `sun`: negative below it. The Earth is taken as a sphere,
/// with no refraction.
pub fn elevation(sun: (f64, f64), lat: f64, lon: f64) -> f64 {
    let unit = |lat: f64, lon: f64| {
        let (lat, lon) = (lat.to_radians(), lon.to_radians());
        [lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin()]
    };
    let (a, b) = (unit(sun.0, sun.1), unit(lat, lon));
    let cos = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    90.0 - cos.clamp(-1.0, 1.0).acos().to_degrees()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Seconds after 1970 of a UTC date and time.
    fn utc(s: &str) -> f64 {
        s.parse::<jiff::Timestamp>().expect("a UTC time").as_second() as f64
    }

    #[test]
    fn the_sun_crosses_the_equator_at_the_equinoxes() {
        // 2024's March equinox was at 03:06 UTC on the 20th; 2026's September one
        // is at 00:05 UTC on the 23rd.
        for at in ["2024-03-20T03:06:00Z", "2026-09-23T00:05:00Z"] {
            let (lat, _) = subsolar(utc(at));
            assert!(lat.abs() < 0.02, "{at}: {lat}");
        }
    }

    #[test]
    fn the_sun_is_over_a_tropic_at_the_solstices() {
        // June 2024 at 20:51 UTC on the 20th; December 2026 at 20:50 UTC on the 21st.
        let (north, _) = subsolar(utc("2024-06-20T20:51:00Z"));
        assert!((north - 23.44).abs() < 0.02, "{north}");
        let (south, _) = subsolar(utc("2026-12-21T20:50:00Z"));
        assert!((south + 23.44).abs() < 0.02, "{south}");
    }

    #[test]
    fn noon_follows_the_equation_of_time() {
        // At 12:00 UTC the sun is overhead east of Greenwich when its noon there
        // comes late (February: about 14 minutes late, 3.5°) and west of it
        // when early (November: about 16.4 minutes early, 4.1°).
        let (_, feb) = subsolar(utc("2026-02-11T12:00:00Z"));
        assert!((feb - 3.55).abs() < 0.1, "{feb}");
        let (_, nov) = subsolar(utc("2026-11-03T12:00:00Z"));
        assert!((nov + 4.1).abs() < 0.1, "{nov}");
        // And it moves west 15° an hour.
        let (_, later) = subsolar(utc("2026-11-03T13:00:00Z"));
        assert!((nov - later - 15.0).abs() < 0.01, "{nov} then {later}");
    }

    #[test]
    fn day_and_night_fall_where_they_should() {
        // 2026-12-20: London's sun sets at 15:53 UTC and rises at 08:04;
        // San Francisco's (37.77 N, 122.42 W) rises at 15:20 UTC.
        let london = |at: &str| elevation(subsolar(utc(at)), 51.51, -0.13);
        assert!(london("2026-12-20T12:00:00Z") > 10.0, "midday in London");
        assert!(london("2026-12-20T15:30:00Z") > 0.0, "before sunset");
        assert!(london("2026-12-20T16:15:00Z") < 0.0, "after sunset");
        assert!(london("2026-12-20T07:40:00Z") < 0.0, "before sunrise");
        let sf = |at: &str| elevation(subsolar(utc(at)), 37.77, -122.42);
        assert!(sf("2026-12-20T15:00:00Z") < 0.0, "before sunrise in San Francisco");
        assert!(sf("2026-12-20T15:45:00Z") > 0.0, "after it");
        // Midnight sun and polar night in June.
        let june = subsolar(utc("2026-06-21T00:00:00Z"));
        assert!(elevation(june, 80.0, 0.0) > 0.0 && elevation(june, -80.0, 0.0) < 0.0);
    }

    #[test]
    fn a_time_before_1970_works_too() {
        let at = UNIX_EPOCH - std::time::Duration::from_secs(86_400);
        assert_eq!(subsolar_at(at), subsolar(-86_400.0));
    }
}
