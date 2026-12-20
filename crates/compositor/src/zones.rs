//! Where a time zone is: its main city's latitude and longitude, from the table
//! Settings offers zones from (`apps/settings/src/zones.ts`, written by
//! tools/gen-time-zones.ts from the zoneinfo database). The globe background
//! faces it when the `location.place` setting gives no place (#111).
//!
//! The table is read as text, a row a line, `["Europe/Paris","France",48.8667,2.3333],`,
//! so the two never disagree.

const TABLE: &str = include_str!("../../../apps/settings/src/zones.ts");

/// Zone `name`'s main city (an IANA name, such as `"America/Los_Angeles"`):
/// degrees north and east. `None` for a zone the table doesn't have.
pub fn city_of(name: &str) -> Option<(f32, f32)> {
    let head = format!("[\"{name}\",");
    let line = TABLE.lines().map(str::trim).find(|l| l.starts_with(&head))?;
    let rest = line[head.len()..].trim_end_matches(',').trim_end_matches(']');
    // The country, which has no commas in it, then the two numbers.
    let mut parts = rest.rsplitn(3, ',');
    let lon: f32 = parts.next()?.trim().parse().ok()?;
    let lat: f32 = parts.next()?.trim().parse().ok()?;
    (lat.abs() <= 90.0 && lon.abs() <= 180.0).then_some((lat, lon))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zone_is_where_its_city_is() {
        assert_eq!(city_of("America/Los_Angeles"), Some((34.0522, -118.2428)));
        assert_eq!(city_of("Europe/Paris"), Some((48.8667, 2.3333)));
        assert_eq!(city_of("Africa/Abidjan"), Some((5.3167, -4.0333)));
        assert_eq!(city_of("Mars/Olympus_Mons"), None);
        assert_eq!(city_of("America/Los"), None, "the whole name");
        // Every row of the table reads.
        let rows = TABLE.lines().filter(|l| l.trim_start().starts_with("[\"")).count();
        assert!(rows > 400, "{rows}");
        for l in TABLE.lines().map(str::trim).filter(|l| l.starts_with("[\"")) {
            let name = &l[2..l[2..].find('"').unwrap() + 2];
            assert!(city_of(name).is_some(), "{l}");
        }
    }
}
