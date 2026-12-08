//! The dates feeds give, as milliseconds since the Unix epoch: RFC 822 for
//! RSS's `pubDate` (`Mon, 07 Dec 2026 10:00:00 GMT`, with all its variants
//! seen in the wild) and RFC 3339 for Dublin Core's `dc:date`.

/// Days from 1970-01-01 to `y`-`m`-`d` (proleptic Gregorian).
fn days(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn ms(y: i64, mo: u32, d: u32, h: u32, mi: u32, s: u32, offset_min: i64) -> Option<i64> {
    if !(1..=12).contains(&mo)
        || !(1..=31).contains(&d)
        || h > 24
        || mi > 59
        || s > 60
        || !(1000..=9999).contains(&y)
    {
        return None;
    }
    let secs = days(y, mo, d) * 86_400 + (h * 3600 + mi * 60 + s) as i64 - offset_min * 60;
    Some(secs * 1000)
}

fn month(name: &str) -> Option<u32> {
    let n = name.get(..3)?.to_ascii_lowercase();
    let i = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"]
        .iter()
        .position(|m| *m == n)?;
    Some(i as u32 + 1)
}

/// A zone as minutes east of UTC: `+0100`, `-05:00`, `GMT`, `EST` and so on.
/// None of them (or a zone not known) reads as UTC.
fn zone(z: Option<&str>) -> i64 {
    let Some(z) = z else { return 0 };
    if let Some(sign) = z.strip_prefix('+').map(|r| (1, r)).or_else(|| z.strip_prefix('-').map(|r| (-1, r))) {
        let digits: String = sign.1.chars().filter(char::is_ascii_digit).collect();
        if digits.len() == 4 {
            let h: i64 = digits[..2].parse().unwrap_or(0);
            let m: i64 = digits[2..].parse().unwrap_or(0);
            return sign.0 * (h * 60 + m);
        }
        return 0;
    }
    match z.to_ascii_uppercase().as_str() {
        "EST" => -300,
        "EDT" => -240,
        "CST" => -360,
        "CDT" => -300,
        "MST" => -420,
        "MDT" => -360,
        "PST" => -480,
        "PDT" => -420,
        _ => 0,
    }
}

fn clock(t: &str) -> Option<(u32, u32, u32)> {
    let mut p = t.split(':');
    let h = p.next()?.parse().ok()?;
    let m = p.next()?.parse().ok()?;
    let s = p.next().map_or(Some(0), |s| s.split('.').next()?.parse().ok())?;
    Some((h, m, s))
}

/// An RFC 822 date, as RSS's `pubDate` has it. The day name is optional, the
/// year may have two digits, the zone may be missing.
pub fn rfc822(text: &str) -> Option<i64> {
    let text = text.trim();
    let text = match text.split_once(',') {
        Some((_, rest)) => rest,
        None => text,
    };
    let mut words = text.split_whitespace();
    let mut first = words.next()?;
    // A day name without its comma ("Mon 07 Dec 2026").
    if first.parse::<u32>().is_err() && month(first).is_none() {
        first = words.next()?;
    }
    // Day then month, or (rarely) month then day.
    let (d, mo) = match first.parse::<u32>() {
        Ok(d) => (d, month(words.next()?)?),
        Err(_) => (words.next()?.parse().ok()?, month(first)?),
    };
    let y: i64 = words.next()?.parse().ok()?;
    let y = match y {
        0..=49 => 2000 + y,
        50..=99 => 1900 + y,
        y => y,
    };
    let (h, mi, s) = words.next().map_or(Some((0, 0, 0)), clock)?;
    ms(y, mo, d, h, mi, s, zone(words.next()))
}

/// An RFC 3339 date (or just its date), as `dc:date` and Atom have it.
pub fn rfc3339(text: &str) -> Option<i64> {
    let t = text.trim();
    let y: i64 = t.get(..4)?.parse().ok()?;
    if t.get(4..5)? != "-" || t.get(7..8)? != "-" {
        return None;
    }
    let mo: u32 = t.get(5..7)?.parse().ok()?;
    let d: u32 = t.get(8..10)?.parse().ok()?;
    let rest = t.get(10..).unwrap_or("");
    if rest.is_empty() {
        return ms(y, mo, d, 0, 0, 0, 0);
    }
    let rest = rest.strip_prefix(['T', 't', ' '])?;
    let split = rest.find(['Z', 'z', '+', '-']).unwrap_or(rest.len());
    let (time, z) = rest.split_at(split);
    let (h, mi, s) = clock(time)?;
    let offset = match z {
        "" | "Z" | "z" => 0,
        z => zone(Some(z)),
    };
    ms(y, mo, d, h, mi, s, offset)
}

/// Whichever of the two `text` is.
pub fn parse(text: &str) -> Option<i64> {
    rfc822(text).or_else(|| rfc3339(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: i64 = 1_796_637_600_000; // 2026-12-07T10:00:00Z

    #[test]
    fn rss_dates_parse_in_their_many_forms() {
        assert_eq!(rfc822("Mon, 07 Dec 2026 10:00:00 GMT"), Some(T));
        assert_eq!(rfc822("Mon, 7 Dec 2026 10:00:00 +0000"), Some(T));
        assert_eq!(rfc822("Mon, 07 Dec 2026 11:00:00 +0100"), Some(T));
        assert_eq!(rfc822("Mon, 07 Dec 2026 05:00:00 EST"), Some(T));
        assert_eq!(rfc822("Mon, 07 Dec 2026 02:00:00 -08:00"), Some(T));
        assert_eq!(rfc822("07 Dec 2026 10:00:00"), Some(T));
        assert_eq!(rfc822("Monday, 07 December 26 10:00 GMT"), Some(T));
        assert_eq!(rfc822("Mon Dec 07 2026 10:00:00 GMT"), Some(T));
        assert_eq!(rfc822("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
    }

    #[test]
    fn iso_dates_parse() {
        assert_eq!(rfc3339("2026-12-07T10:00:00Z"), Some(T));
        assert_eq!(rfc3339("2026-12-07T11:00:00.123+01:00"), Some(T));
        assert_eq!(rfc3339("2026-12-07"), Some(T - 10 * 3_600_000));
        assert_eq!(parse("2026-12-07T10:00:00Z"), Some(T));
    }

    #[test]
    fn nonsense_is_no_date() {
        for bad in
            ["", "yesterday", "Mon, 32 Dec 2026 10:00:00 GMT", "Mon, 07 Foo 2026", "2026-13-01", "12/07/2026"]
        {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
