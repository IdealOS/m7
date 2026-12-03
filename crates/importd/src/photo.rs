//! What a photo says about itself: when it was taken, the camera, where, and
//! which way up.
//!
//! [`read_exif`] runs in `import-reader`, on untrusted bytes, with `kamadak-exif`
//! (JPEG, PNG, HEIC and WebP alike, Spike J). It reports the time as the camera
//! wrote it, a wall-clock time and the offset from UTC if the camera wrote one
//! (`OffsetTimeOriginal`, since EXIF 2.31). Turning a wall-clock time into a
//! moment needs the device's time zone, which the sandboxed reader can't open,
//! so importd does that ([`Zone`]), and falls back to a date in the file's name
//! ([`name_date`]) and then its modification time ([`taken`]).

use serde::{Deserialize, Serialize};

/// A wall-clock time, in no time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    #[serde(default)]
    pub millis: u32,
}

impl LocalTime {
    /// A day that exists (from year 1900 to 2200, which bounds a camera's
    /// nonsense) and a time on it.
    pub fn valid(&self) -> bool {
        (1900..=2200).contains(&self.year)
            && (1..=12).contains(&self.month)
            && (1..=days_in_month(self.year, self.month)).contains(&self.day)
            && self.hour < 24
            && self.minute < 60
            && self.second < 60
            && self.millis < 1000
    }

    /// Milliseconds since the Unix epoch, if this is the time `offset` minutes
    /// ahead of UTC.
    pub fn utc_ms(&self, offset: i32) -> i64 {
        let days = days_from_civil(self.year, self.month, self.day);
        let secs = days * 86_400
            + i64::from(self.hour) * 3600
            + i64::from(self.minute) * 60
            + i64::from(self.second);
        (secs - i64::from(offset) * 60) * 1000 + i64::from(self.millis)
    }
}

fn leap(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        2 if leap(y) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days from 1970-01-01 to `y`-`m`-`d` in the proleptic Gregorian calendar
/// (Howard Hinnant's `days_from_civil`).
fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = i64::from(y) - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The most an offset from UTC can be, in minutes (UTC+14:00, Kiribati).
pub const MAX_OFFSET: i32 = 14 * 60;

/// What a photo's EXIF says, unchecked.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Exif {
    pub taken: Option<LocalTime>,
    /// Minutes ahead of UTC, where the camera wrote it.
    pub offset: Option<i32>,
    pub camera: Option<String>,
    /// Latitude and longitude in degrees, north and east positive.
    pub location: Option<(f64, f64)>,
    /// 1 to 8, as EXIF numbers them.
    pub orientation: Option<u16>,
}

/// Read the EXIF of a JPEG, PNG, HEIC, WebP or TIFF. None if it has none.
pub fn read_exif(bytes: &[u8]) -> Option<Exif> {
    use exif::{In, Tag, Value};
    let exif = exif::Reader::new().read_from_container(&mut std::io::Cursor::new(bytes)).ok()?;
    let field = |tag| exif.get_field(tag, In::PRIMARY).map(|f| &f.value);
    let ascii = |tag| match field(tag) {
        Some(Value::Ascii(v)) => v.first().map(|s| s.as_slice()),
        _ => None,
    };
    // When it was taken; else when it was stored (digitized); else when the
    // file was last written, which for most cameras is the same.
    let dates = [
        (Tag::DateTimeOriginal, Tag::OffsetTimeOriginal, Tag::SubSecTimeOriginal),
        (Tag::DateTimeDigitized, Tag::OffsetTimeDigitized, Tag::SubSecTimeDigitized),
        (Tag::DateTime, Tag::OffsetTime, Tag::SubSecTime),
    ];
    let mut out = Exif::default();
    for (date, offset, subsec) in dates {
        let Some(mut dt) = ascii(date).and_then(|a| exif::DateTime::from_ascii(a).ok()) else { continue };
        if let Some(s) = ascii(subsec) {
            let _ = dt.parse_subsec(s);
        }
        let t = LocalTime {
            year: i32::from(dt.year),
            month: u32::from(dt.month),
            day: u32::from(dt.day),
            hour: u32::from(dt.hour),
            minute: u32::from(dt.minute),
            second: u32::from(dt.second),
            millis: dt.nanosecond.map_or(0, |n| n / 1_000_000),
        };
        if !t.valid() {
            continue;
        }
        out.taken = Some(t);
        if let Some(o) = ascii(offset) {
            out.offset = dt.parse_offset(o).ok().and(dt.offset).map(i32::from);
        }
        break;
    }
    let text = |tag| {
        ascii(tag)
            .map(|a| {
                String::from_utf8_lossy(a).trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_owned()
            })
            .filter(|s| !s.is_empty())
    };
    out.camera = camera(text(Tag::Make).as_deref(), text(Tag::Model).as_deref());
    out.orientation = field(Tag::Orientation).and_then(|v| v.get_uint(0)).and_then(|o| u16::try_from(o).ok());
    let degrees = |tag| match field(tag) {
        Some(Value::Rational(r)) if r.len() == 3 && r.iter().all(|p| p.denom != 0) => {
            Some(r[0].to_f64() + r[1].to_f64() / 60.0 + r[2].to_f64() / 3600.0)
        }
        _ => None,
    };
    let sign = |tag, negative: u8| match ascii(tag).and_then(|a| a.first()) {
        Some(c) if c.eq_ignore_ascii_case(&negative) => Some(-1.0),
        Some(_) => Some(1.0),
        None => None,
    };
    if let (Some(lat), Some(lon), Some(ns), Some(ew)) = (
        degrees(Tag::GPSLatitude),
        degrees(Tag::GPSLongitude),
        sign(Tag::GPSLatitudeRef, b'S'),
        sign(Tag::GPSLongitudeRef, b'W'),
    ) {
        out.location = Some((lat * ns, lon * ew));
    }
    Some(out)
}

/// A camera's name from its make and model: the model alone when it starts with
/// the maker's name ("Canon" and "Canon EOS R5", "NIKON CORPORATION" and "NIKON
/// D750"), else both ("Apple iPhone 13 mini").
pub fn camera(make: Option<&str>, model: Option<&str>) -> Option<String> {
    match (make, model) {
        (Some(make), Some(model)) => {
            let first = make.split_whitespace().next().unwrap_or(make).to_lowercase();
            if model.to_lowercase().starts_with(&first) {
                Some(model.to_owned())
            } else {
                Some(format!("{make} {model}"))
            }
        }
        (Some(one), None) | (None, Some(one)) => Some(one.to_owned()),
        (None, None) => None,
    }
}

/// A date and time found in a file's name.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NameDate {
    pub time: LocalTime,
    /// The time is UTC, not local: a Pixel's `PXL_` names are.
    pub utc: bool,
}

/// The date (and time, if it has one) in a file's name: `IMG_20240101_120000.jpg`,
/// `PXL_20240101_120000123.jpg`, `Screenshot 2024-01-01 at 10.00.00.png`,
/// `Screen Shot 2020-05-04 at 9.41.07 PM.png`, `Screenshot_20240101-120000.png`,
/// `IMG-20240101-WA0001.jpg` (a day alone, at midnight), `2024-01-01 12.00.00.jpg`.
/// A date is eight digits, or four, two and two with the same `-`, `_` or `.`
/// between, with no digit either side, a real day from 1900 to 2200.
pub fn name_date(name: &str) -> Option<NameDate> {
    let name = name.rsplit('/').next().unwrap_or(name);
    // Without its extension (letters after the last dot), keeping a time's dots.
    let name = match name.rsplit_once('.') {
        Some((stem, ext)) if !ext.is_empty() && ext.bytes().all(|c| c.is_ascii_alphabetic()) => stem,
        _ => name,
    };
    let b = name.as_bytes();
    for i in 0..b.len() {
        if i > 0 && b[i - 1].is_ascii_digit() {
            continue;
        }
        let Some(((year, month, day), end)) = date_at(b, i) else { continue };
        let midnight = LocalTime { year, month, day, hour: 0, minute: 0, second: 0, millis: 0 };
        let time = match time_after(b, end) {
            Some((hour, minute, second, millis)) => LocalTime { hour, minute, second, millis, ..midnight },
            None => midnight,
        };
        // A time that isn't one leaves the day alone.
        let time = if time.valid() { time } else { midnight };
        return Some(NameDate { time, utc: name.starts_with("PXL_") });
    }
    None
}

/// `n` digits at `i` as a number, if they're all digits.
fn digits(b: &[u8], i: usize, n: usize) -> Option<u32> {
    let s = b.get(i..i + n)?;
    s.iter().all(u8::is_ascii_digit).then(|| s.iter().fold(0, |v, d| v * 10 + u32::from(d - b'0')))
}

fn digit_at(b: &[u8], i: usize) -> bool {
    b.get(i).is_some_and(u8::is_ascii_digit)
}

/// A date starting at `i`, and where it ends.
fn date_at(b: &[u8], i: usize) -> Option<((i32, u32, u32), usize)> {
    let year = digits(b, i, 4)? as i32;
    let found =
        if let (Some(m), Some(d), false) = (digits(b, i + 4, 2), digits(b, i + 6, 2), digit_at(b, i + 8)) {
            ((year, m, d), i + 8)
        } else {
            let sep = *b.get(i + 4)?;
            if !matches!(sep, b'-' | b'_' | b'.') || b.get(i + 7) != Some(&sep) || digit_at(b, i + 10) {
                return None;
            }
            ((year, digits(b, i + 5, 2)?, digits(b, i + 8, 2)?), i + 10)
        };
    let ((y, m, d), _) = found;
    ((1900..=2200).contains(&y) && (1..=12).contains(&m) && (1..=days_in_month(y, m)).contains(&d))
        .then_some(found)
}

/// A time right after a date that ends at `at`: `_120000`, `_120000123` (with
/// milliseconds), `-12-00-00`, ` 12.00.00`, ` at 9.41.07 PM`.
fn time_after(b: &[u8], at: usize) -> Option<(u32, u32, u32, u32)> {
    let rest = b.get(at..)?;
    let i = at
        + if rest.starts_with(b" at ") {
            4
        } else if matches!(rest.first(), Some(b'_' | b'-' | b' ' | b'T' | b'.')) {
            1
        } else {
            return None;
        };
    // Six digits, perhaps three more of milliseconds.
    if let (Some(h), Some(m), Some(s)) = (digits(b, i, 2), digits(b, i + 2, 2), digits(b, i + 4, 2)) {
        let run = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
        return match run {
            6 => Some((h, m, s, 0)),
            9 => Some((h, m, s, digits(b, i + 6, 3)?)),
            _ => None,
        };
    }
    // Hours (one or two digits), minutes and seconds with the same separator.
    let hl = if digit_at(b, i + 1) { 2 } else { 1 };
    let h = digits(b, i, hl)?;
    let sep = *b.get(i + hl)?;
    if !matches!(sep, b'.' | b':' | b'-' | b'_') || b.get(i + hl + 3) != Some(&sep) {
        return None;
    }
    let (m, s) = (digits(b, i + hl + 1, 2)?, digits(b, i + hl + 4, 2)?);
    let end = i + hl + 6;
    if digit_at(b, end) {
        return None;
    }
    // A 12-hour clock: AM or PM after a space (macOS puts a narrow no-break one).
    let after = std::str::from_utf8(&b[end..]).unwrap_or("");
    let after = after.trim_start_matches([' ', '\u{a0}', '\u{202f}']);
    let half = after.get(..2).map(str::to_ascii_uppercase);
    let letter_after = after.get(2..).unwrap_or("").starts_with(|c: char| c.is_ascii_alphabetic());
    let h = match half.as_deref() {
        Some("AM") if !letter_after && (1..=12).contains(&h) => h % 12,
        Some("PM") if !letter_after && (1..=12).contains(&h) => h % 12 + 12,
        _ => h,
    };
    Some((h, m, s, 0))
}

/// The time zone a wall-clock time is read in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Zone {
    /// The device's own (`/etc/localtime`, or `TZ`), as the C library has it.
    Device,
    /// A fixed number of minutes ahead of UTC (for tests).
    Fixed(i32),
}

impl Zone {
    /// Milliseconds since the Unix epoch at wall-clock time `t` in this zone.
    pub fn to_utc(self, t: LocalTime) -> Option<i64> {
        if !t.valid() {
            return None;
        }
        match self {
            Zone::Fixed(offset) => Some(t.utc_ms(offset)),
            Zone::Device => {
                // SAFETY: tm is plain data; mktime reads and normalizes it.
                let mut tm: libc::tm = unsafe { std::mem::zeroed() };
                tm.tm_year = t.year - 1900;
                tm.tm_mon = t.month as i32 - 1;
                tm.tm_mday = t.day as i32;
                tm.tm_hour = t.hour as i32;
                tm.tm_min = t.minute as i32;
                tm.tm_sec = t.second as i32;
                tm.tm_isdst = -1; // the zone's rules say whether summer time applies
                // SAFETY: mktime(3) on a filled-in tm.
                let secs = unsafe { libc::mktime(&mut tm) };
                (secs != -1).then(|| secs as i64 * 1000 + i64::from(t.millis))
            }
        }
    }
}

/// When a photo was taken, in milliseconds since the Unix epoch: its EXIF time,
/// at the offset the camera wrote or else in `zone`; else the date in its file
/// `name`; else `modified`, the file's modification time.
pub fn taken(
    exif: Option<LocalTime>,
    offset: Option<i32>,
    name: &str,
    modified: Option<i64>,
    zone: Zone,
) -> Option<i64> {
    let from_exif = exif.and_then(|t| match offset {
        Some(o) if t.valid() && o.abs() <= MAX_OFFSET => Some(t.utc_ms(o)),
        _ => zone.to_utc(t),
    });
    let from_name =
        || name_date(name).and_then(|n| if n.utc { Some(n.time.utc_ms(0)) } else { zone.to_utc(n.time) });
    from_exif.or_else(from_name).or(modified)
}

/// Synthetic photos for tests: JPEGs and PNGs with the EXIF asked for, so no
/// real photo (or anyone's position) has to be in the repository.
pub mod sample {
    use exif::experimental::Writer;
    use exif::{Field, In, Rational, Tag, Value};

    /// What a sample photo's EXIF says.
    #[derive(Debug, Clone, Default)]
    pub struct Spec {
        /// `"2024:01:01 12:00:00"`, as EXIF writes it.
        pub taken: Option<&'static str>,
        /// `"+02:00"`.
        pub offset: Option<&'static str>,
        pub make: Option<&'static str>,
        pub model: Option<&'static str>,
        /// Degrees, north and east positive.
        pub location: Option<(f64, f64)>,
        pub orientation: Option<u16>,
    }

    /// EXIF as a TIFF block.
    pub fn tiff(spec: &Spec) -> Vec<u8> {
        let ascii = |s: &str| Value::Ascii(vec![s.as_bytes().to_vec()]);
        let dms = |v: f64| {
            let v = v.abs();
            let (d, m) = (v.trunc(), (v.fract() * 60.0).trunc());
            let s = ((v * 3600.0) - d * 3600.0 - m * 60.0) * 1000.0;
            Value::Rational(vec![
                Rational { num: d as u32, denom: 1 },
                Rational { num: m as u32, denom: 1 },
                Rational { num: s.round() as u32, denom: 1000 },
            ])
        };
        let mut fields = Vec::new();
        let mut add = |tag, value| fields.push(Field { tag, ifd_num: In::PRIMARY, value });
        add(Tag::Software, ascii("idealos sample")); // a block needs at least one field
        if let Some(t) = spec.taken {
            add(Tag::DateTimeOriginal, ascii(t));
        }
        if let Some(o) = spec.offset {
            add(Tag::OffsetTimeOriginal, ascii(o));
        }
        if let Some(m) = spec.make {
            add(Tag::Make, ascii(m));
        }
        if let Some(m) = spec.model {
            add(Tag::Model, ascii(m));
        }
        if let Some(o) = spec.orientation {
            add(Tag::Orientation, Value::Short(vec![o]));
        }
        if let Some((lat, lon)) = spec.location {
            add(Tag::GPSLatitudeRef, ascii(if lat < 0.0 { "S" } else { "N" }));
            add(Tag::GPSLatitude, dms(lat));
            add(Tag::GPSLongitudeRef, ascii(if lon < 0.0 { "W" } else { "E" }));
            add(Tag::GPSLongitude, dms(lon));
        }
        let mut w = Writer::new();
        for f in &fields {
            w.push_field(f);
        }
        let mut out = std::io::Cursor::new(Vec::new());
        w.write(&mut out, false).expect("EXIF writes");
        out.into_inner()
    }

    /// A `width` x `height` JPEG with `spec`'s EXIF: the left half red, the right
    /// half blue, so a test can tell which way up a thumbnail is.
    pub fn jpeg(width: u16, height: u16, spec: &Spec) -> Vec<u8> {
        let mut px = Vec::with_capacity(width as usize * height as usize * 3);
        for _ in 0..height {
            for x in 0..width {
                px.extend(if x < width / 2 { [220, 30, 30] } else { [30, 30, 220] });
            }
        }
        let mut plain = Vec::new();
        jpeg_encoder::Encoder::new(&mut plain, 90)
            .encode(&px, width, height, jpeg_encoder::ColorType::Rgb)
            .expect("a JPEG");
        // An APP1 segment holding "Exif\0\0" and the TIFF block, right after SOI.
        let tiff = tiff(spec);
        let mut out = plain[..2].to_vec();
        out.extend([0xff, 0xe1]);
        out.extend(((tiff.len() + 8) as u16).to_be_bytes());
        out.extend(b"Exif\0\0");
        out.extend(&tiff);
        out.extend(&plain[2..]);
        out
    }

    /// A `width` x `height` grey PNG with `spec`'s EXIF in an `eXIf` chunk.
    pub fn png(width: u32, height: u32, spec: &Spec) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, width, height);
            enc.set_color(png::ColorType::Rgb);
            let mut w = enc.write_header().expect("a PNG header");
            w.write_chunk(png::chunk::ChunkType(*b"eXIf"), &tiff(spec)).expect("an eXIf chunk");
            w.write_image_data(&vec![128; width as usize * height as usize * 3]).expect("PNG pixels");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::sample::{Spec, jpeg, png};
    use super::*;

    fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> LocalTime {
        LocalTime { year, month, day, hour, minute, second, millis: 0 }
    }

    #[test]
    fn wall_clock_times_become_moments() {
        assert_eq!(at(1970, 1, 1, 0, 0, 0).utc_ms(0), 0);
        assert_eq!(at(2024, 1, 1, 12, 0, 0).utc_ms(0), 1_704_110_400_000);
        assert_eq!(at(2024, 1, 1, 12, 0, 0).utc_ms(120), 1_704_103_200_000, "two hours ahead of UTC");
        assert_eq!(at(2024, 2, 29, 0, 0, 0).utc_ms(0), 1_709_164_800_000, "a leap day");
        assert_eq!(at(1965, 7, 4, 0, 0, 0).utc_ms(0), -141_868_800_000, "before 1970");
        assert!(!at(2023, 2, 29, 0, 0, 0).valid());
        assert!(!at(0, 0, 0, 0, 0, 0).valid(), "a camera that never had its clock set");
        assert!(!at(2024, 1, 1, 24, 0, 0).valid());
        assert_eq!(Zone::Fixed(-300).to_utc(at(2024, 1, 1, 7, 0, 0)), Some(1_704_110_400_000));
        // The device's zone is whatever this machine's is: within a day of UTC.
        let device = Zone::Device.to_utc(at(2024, 1, 1, 12, 0, 0)).unwrap();
        assert!((device - 1_704_110_400_000).abs() <= 14 * 3_600_000, "{device}");
    }

    #[test]
    fn dates_come_from_file_names() {
        let d = |name: &str| name_date(name).map(|n| (n.time, n.utc));
        let local = |t| Some((t, false));
        let ms = |mut t: LocalTime, millis| {
            t.millis = millis;
            t
        };
        assert_eq!(d("IMG_20240101_120000.jpg"), local(at(2024, 1, 1, 12, 0, 0)));
        assert_eq!(d("DCIM/Camera/VID_20231231_235959.mp4"), local(at(2023, 12, 31, 23, 59, 59)));
        assert_eq!(d("PXL_20240315_081530123.jpg"), Some((ms(at(2024, 3, 15, 8, 15, 30), 123), true)));
        assert_eq!(
            d("PXL_20240315_081530123.PORTRAIT.jpg"),
            Some((ms(at(2024, 3, 15, 8, 15, 30), 123), true))
        );
        assert_eq!(d("Screenshot 2024-01-01 at 10.00.00.png"), local(at(2024, 1, 1, 10, 0, 0)));
        assert_eq!(d("Screen Shot 2020-05-04 at 9.41.07 PM.png"), local(at(2020, 5, 4, 21, 41, 7)));
        assert_eq!(d("Screenshot 2023-11-02 at 12.05.09\u{202f}AM.png"), local(at(2023, 11, 2, 0, 5, 9)));
        assert_eq!(d("Screenshot_20240101-120000.png"), local(at(2024, 1, 1, 12, 0, 0)));
        assert_eq!(d("Screenshot_2024-01-01-12-00-00-123_com.app.jpg"), local(at(2024, 1, 1, 12, 0, 0)));
        assert_eq!(d("20240101_120000.jpg"), local(at(2024, 1, 1, 12, 0, 0)), "Samsung");
        assert_eq!(d("2024-01-01 12.00.00.jpg"), local(at(2024, 1, 1, 12, 0, 0)), "Dropbox");
        assert_eq!(d("IMG-20240101-WA0001.jpg"), local(at(2024, 1, 1, 0, 0, 0)), "WhatsApp: the day alone");
        assert_eq!(d("1965-07-04 beach.jpg"), local(at(1965, 7, 4, 0, 0, 0)), "a scan");
        for none in [
            "IMG_1234.JPG",
            "DSC01234.jpg",
            "holiday.png",
            "123456789012.jpg",
            "IMG_20241301_120000.jpg", // no month 13
            "IMG_20230229_120000.jpg", // no leap day in 2023
            "2024-01_01.jpg",          // separators that differ
            "photo 2024.jpg",
        ] {
            assert_eq!(d(none), None, "{none}");
        }
        // A time that doesn't make sense leaves the day alone.
        assert_eq!(d("IMG_20240101_250000.jpg"), local(at(2024, 1, 1, 0, 0, 0)), "hour 25 isn't a time");
        assert_eq!(d("Screenshot 2024-01-01 at 10.00.00"), local(at(2024, 1, 1, 10, 0, 0)), "no extension");
        assert_eq!(d("IMG_20240101_1200.jpg"), local(at(2024, 1, 1, 0, 0, 0)), "four digits aren't a time");
    }

    #[test]
    fn exif_is_read_from_jpegs_and_pngs() {
        let spec = Spec {
            taken: Some("2024:06:01 18:30:05"),
            offset: Some("-07:00"),
            make: Some("Apple"),
            model: Some("iPhone 13 mini"),
            location: Some((37.7749, -122.4194)),
            orientation: Some(6),
        };
        let e = read_exif(&jpeg(64, 48, &spec)).expect("EXIF");
        assert_eq!(e.taken, Some(at(2024, 6, 1, 18, 30, 5)));
        assert_eq!(e.offset, Some(-420));
        assert_eq!(e.camera.as_deref(), Some("Apple iPhone 13 mini"));
        assert_eq!(e.orientation, Some(6));
        let (lat, lon) = e.location.unwrap();
        assert!((lat - 37.7749).abs() < 1e-5 && (lon + 122.4194).abs() < 1e-5, "{lat} {lon}");

        let south = Spec { location: Some((-33.8688, 151.2093)), ..Spec::default() };
        let (lat, lon) = read_exif(&png(4, 4, &south)).expect("EXIF in a PNG").location.unwrap();
        assert!((lat + 33.8688).abs() < 1e-5 && (lon - 151.2093).abs() < 1e-5, "{lat} {lon}");

        let bare = read_exif(&jpeg(8, 8, &Spec::default())).expect("an empty EXIF block");
        assert_eq!(bare, Exif::default());
        assert_eq!(read_exif(b"not a picture"), None);
        let unset = Spec { taken: Some("0000:00:00 00:00:00"), ..Spec::default() };
        assert_eq!(read_exif(&jpeg(8, 8, &unset)).unwrap().taken, None, "a clock never set");
    }

    #[test]
    fn cameras_are_named_once() {
        assert_eq!(camera(Some("Canon"), Some("Canon EOS R5")).as_deref(), Some("Canon EOS R5"));
        assert_eq!(camera(Some("NIKON CORPORATION"), Some("NIKON D750")).as_deref(), Some("NIKON D750"));
        assert_eq!(camera(Some("Google"), Some("Pixel 8")).as_deref(), Some("Google Pixel 8"));
        assert_eq!(camera(None, Some("X100V")).as_deref(), Some("X100V"));
        assert_eq!(camera(None, None), None);
    }

    #[test]
    fn the_taken_time_falls_back_from_exif_to_the_name_to_the_file() {
        let zone = Zone::Fixed(60); // the device is an hour ahead of UTC
        let noon = at(2024, 1, 1, 12, 0, 0);
        let noon_utc = 1_704_110_400_000;
        let hour = 3_600_000;
        assert_eq!(
            taken(Some(noon), Some(-300), "x.jpg", None, zone),
            Some(noon_utc + 5 * hour),
            "its offset"
        );
        assert_eq!(taken(Some(noon), None, "x.jpg", None, zone), Some(noon_utc - hour), "the device's zone");
        assert_eq!(
            taken(Some(noon), Some(5000), "x.jpg", None, zone),
            Some(noon_utc - hour),
            "a nonsense offset"
        );
        assert_eq!(
            taken(None, None, "IMG_20240101_120000.jpg", Some(5), zone),
            Some(noon_utc - hour),
            "the name"
        );
        assert_eq!(
            taken(None, None, "PXL_20240101_120000000.jpg", None, zone),
            Some(noon_utc),
            "UTC in the name"
        );
        assert_eq!(taken(None, None, "cat.png", Some(42), zone), Some(42), "the file");
        assert_eq!(taken(None, None, "cat.png", None, zone), None);
        let never = at(0, 0, 0, 0, 0, 0);
        assert_eq!(taken(Some(never), None, "IMG_20240101_120000.jpg", None, zone), Some(noon_utc - hour));
    }
}
