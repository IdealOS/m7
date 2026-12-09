//! A pretend Open-Meteo, for pictures and trying things without the network
//! (`weatherd --fake`, app-shot): every search finds the same few places, and
//! the weather everywhere is a mild, partly cloudy afternoon.

use fetch::helper::Fetch;
use fetch::{Fetched, Request, Response};

pub struct Fake;

/// The places every search finds.
const PLACES: &str = r#"{"results": [
    {"name": "Seattle", "latitude": 47.60621, "longitude": -122.33207, "admin1": "Washington",
     "country": "United States", "timezone": "America/Los_Angeles"},
    {"name": "Seattle Heights", "latitude": 47.79, "longitude": -122.30, "admin1": "Washington",
     "country": "United States", "timezone": "America/Los_Angeles"},
    {"name": "Seattle Hill", "latitude": 47.90, "longitude": -122.11, "admin1": "Washington",
     "country": "United States", "timezone": "America/Los_Angeles"}
]}"#;

/// The weather everywhere.
const WEATHER: &str = r#"{"current": {"time": 1796770800, "temperature_2m": 11.6,
    "apparent_temperature": 9.8, "relative_humidity_2m": 72, "wind_speed_10m": 9.4,
    "weather_code": 2, "is_day": 1},
    "daily": {"temperature_2m_max": [13.2], "temperature_2m_min": [6.1]}}"#;

impl Fetch for Fake {
    fn fetch(&self, req: &Request) -> Result<Fetched, fetch::Error> {
        let body = if req.url.contains("/v1/search") { PLACES } else { WEATHER };
        Ok(Fetched::Ok(Response {
            status: 200,
            url: req.url.clone(),
            body: body.into(),
            ..Default::default()
        }))
    }
}
