//! Open-Meteo's addresses and answers: its geocoding search
//! (geocoding-api.open-meteo.com/v1/search) and its forecast
//! (api.open-meteo.com/v1/forecast), both JSON, without an account.

use protocol::weather::{Place, Weather, describe};
use serde::Deserialize;

const SEARCH: &str = "https://geocoding-api.open-meteo.com/v1/search";
const FORECAST: &str = "https://api.open-meteo.com/v1/forecast";

/// `s` with everything but unreserved characters percent-encoded, for a query.
fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The search for places called `name`, at most `count` of them, in English.
pub fn search_url(name: &str, count: usize) -> String {
    format!("{SEARCH}?name={}&count={count}&language=en&format=json", encode(name))
}

/// The weather now and today's high and low at `spot` (hundredths of a
/// degree), in °C and km/h, its times as Unix seconds.
pub fn now_url((lat, lon): (i32, i32)) -> String {
    let deg = |v: i32| format!("{}{}.{:02}", if v < 0 { "-" } else { "" }, v.abs() / 100, v.abs() % 100);
    format!(
        "{FORECAST}?latitude={}&longitude={}\
         &current=temperature_2m,apparent_temperature,relative_humidity_2m,wind_speed_10m,weather_code,is_day\
         &daily=temperature_2m_max,temperature_2m_min&forecast_days=1&timezone=auto&timeformat=unixtime",
        deg(lat),
        deg(lon)
    )
}

#[derive(Deserialize)]
struct Found {
    #[serde(default)]
    results: Vec<FoundPlace>,
}

#[derive(Deserialize)]
struct FoundPlace {
    name: String,
    latitude: f64,
    longitude: f64,
    admin1: Option<String>,
    country: Option<String>,
    timezone: Option<String>,
}

/// A search's answer as places. No `results` at all is none found.
pub fn read_search(body: &[u8]) -> Result<Vec<Place>, String> {
    let found: Found = serde_json::from_slice(body)
        .map_err(|e| format!("the weather service's answer didn't make sense: {e}"))?;
    let some = |s: Option<String>| s.filter(|s| !s.trim().is_empty());
    Ok(found
        .results
        .into_iter()
        .filter(|p| crate::spot(p.latitude, p.longitude).is_some())
        .map(|p| Place {
            name: p.name,
            region: some(p.admin1),
            country: some(p.country),
            latitude: p.latitude,
            longitude: p.longitude,
            zone: some(p.timezone),
        })
        .collect())
}

#[derive(Deserialize)]
struct Forecast {
    current: Current,
    daily: Option<Daily>,
}

#[derive(Deserialize)]
struct Current {
    time: i64,
    temperature_2m: f64,
    apparent_temperature: Option<f64>,
    relative_humidity_2m: Option<f64>,
    wind_speed_10m: Option<f64>,
    weather_code: u8,
    is_day: Option<u8>,
}

#[derive(Deserialize)]
struct Daily {
    #[serde(default)]
    temperature_2m_max: Vec<Option<f64>>,
    #[serde(default)]
    temperature_2m_min: Vec<Option<f64>>,
}

/// A forecast's answer as the weather now.
pub fn read_now(body: &[u8]) -> Result<Weather, String> {
    let f: Forecast = serde_json::from_slice(body)
        .map_err(|e| format!("the weather service's answer didn't make sense: {e}"))?;
    let c = f.current;
    let first = |v: Option<&Vec<Option<f64>>>| v.and_then(|v| v.first().copied().flatten());
    Ok(Weather {
        temperature: c.temperature_2m,
        feels_like: c.apparent_temperature,
        humidity: c.relative_humidity_2m,
        wind_speed: c.wind_speed_10m,
        code: c.weather_code,
        description: describe(c.weather_code).into(),
        is_day: c.is_day != Some(0),
        high: first(f.daily.as_ref().map(|d| &d.temperature_2m_max)),
        low: first(f.daily.as_ref().map(|d| &d.temperature_2m_min)),
        time: c.time * 1000,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A forecast's answer, as Open-Meteo's documentation shapes it.
    pub(crate) const NOW: &str = r#"{
        "latitude": 47.6, "longitude": -122.33, "utc_offset_seconds": -28800,
        "timezone": "America/Los_Angeles",
        "current_units": {"time": "unixtime", "temperature_2m": "°C"},
        "current": {"time": 1796770800, "interval": 900, "temperature_2m": 8.4,
            "apparent_temperature": 5.9, "relative_humidity_2m": 81, "wind_speed_10m": 12.2,
            "weather_code": 2, "is_day": 1},
        "daily_units": {"time": "unixtime"},
        "daily": {"time": [1796716800], "temperature_2m_max": [10.1], "temperature_2m_min": [4.3]}
    }"#;

    #[test]
    fn addresses() {
        assert_eq!(
            search_url("Paris, France", 10),
            "https://geocoding-api.open-meteo.com/v1/search?name=Paris%2C%20France&count=10&language=en&format=json"
        );
        assert_eq!(search_url("Zürich", 1).split('&').next().unwrap(), format!("{SEARCH}?name=Z%C3%BCrich"));
        let url = now_url((4761, -12233));
        assert!(url.starts_with(&format!("{FORECAST}?latitude=47.61&longitude=-122.33&current=")), "{url}");
        assert!(now_url((-5, 7)).contains("latitude=-0.05&longitude=0.07"));
    }

    #[test]
    fn reads_a_search() {
        let body = br#"{"results": [
            {"id": 5809844, "name": "Seattle", "latitude": 47.60621, "longitude": -122.33207,
             "feature_code": "PPLA2", "country_code": "US", "timezone": "America/Los_Angeles",
             "population": 737015, "country": "United States", "admin1": "Washington", "admin2": "King"},
            {"id": 1, "name": "Nowhere", "latitude": 95.0, "longitude": 0.0},
            {"id": 2, "name": "Seattle Hill", "latitude": 47.9, "longitude": -122.2, "admin1": ""}
        ], "generationtime_ms": 0.6}"#;
        let places = read_search(body).unwrap();
        assert_eq!(places.len(), 2, "not one off the Earth");
        assert_eq!(
            places[0],
            Place {
                name: "Seattle".into(),
                region: Some("Washington".into()),
                country: Some("United States".into()),
                latitude: 47.60621,
                longitude: -122.33207,
                zone: Some("America/Los_Angeles".into()),
            }
        );
        assert_eq!(places[1].region, None);
        assert_eq!(read_search(br#"{"generationtime_ms": 0.2}"#).unwrap(), vec![], "none found");
        assert!(read_search(b"<html>").is_err());
    }

    #[test]
    fn reads_the_weather_now() {
        let w = read_now(NOW.as_bytes()).unwrap();
        assert_eq!(w.temperature, 8.4);
        assert_eq!(w.feels_like, Some(5.9));
        assert_eq!(w.humidity, Some(81.0));
        assert_eq!(w.wind_speed, Some(12.2));
        assert_eq!((w.code, w.description.as_str(), w.is_day), (2, "Partly cloudy", true));
        assert_eq!((w.high, w.low), (Some(10.1), Some(4.3)));
        assert_eq!(w.time, 1_796_770_800_000);
        let bare = br#"{"current": {"time": 1, "temperature_2m": -3.0, "weather_code": 71, "is_day": 0}}"#;
        let w = read_now(bare).unwrap();
        assert_eq!((w.description.as_str(), w.is_day, w.high), ("Light snow", false, None));
        assert!(read_now(br#"{"current": {}}"#).is_err());
    }
}
