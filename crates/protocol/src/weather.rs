//! The weather: `weatherd` finds places by name and says what the weather is
//! like at one, from Open-Meteo (open-meteo.com, which needs no account).
//!
//! weatherd claims `weather`, and apps reach it with the `service:weather`
//! grant. It fetches through `net-fetch` (HTTPS only, sandboxed), and sends
//! Open-Meteo only what it's asked about: a place's name for `search`, or its
//! latitude and longitude, to two places (about a kilometre), for `now`. It
//! keeps each place's weather for [`NOW_CACHE_SECS`], so apps may ask as often
//! as they like.
//!
//! Settings keeps where the device is in the [`LOCATION_KEY`] setting, a
//! [`Place`], which it finds with `search`.

use serde::{Deserialize, Serialize};

/// The name weatherd claims.
pub const SERVICE: &str = "weather";

/// The setting that says where the device is, for the weather: a [`Place`].
pub const LOCATION_KEY: &str = "location.place";

/// How long weatherd keeps a place's weather before fetching it again, in seconds.
pub const NOW_CACHE_SECS: u64 = 10 * 60;

/// The most places `search` answers with.
pub const MAX_PLACES: usize = 10;

/// weatherd's methods.
///
/// | method   | params           | result |
/// |----------|------------------|--------|
/// | `search` | [`PlaceSearchParams`] | [`PlaceSearchResult`] |
/// | `now`    | [`WeatherParams`]    | [`Weather`] |
pub mod method {
    pub const SEARCH: &str = "search";
    pub const NOW: &str = "now";
}

/// `search`'s params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PlaceSearchParams {
    /// A city's or town's name, or a postal code, such as `Seattle`; at most
    /// 100 bytes. `Paris, France` narrows it to a country.
    pub name: String,
}

/// A place on Earth, as `search` finds it and the [`LOCATION_KEY`] setting
/// keeps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Place {
    /// Its name, such as `Seattle`.
    pub name: String,
    /// The state, province or region it's in, such as `Washington`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    /// The country it's in, such as `United States`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    /// Degrees north (south is negative).
    pub latitude: f64,
    /// Degrees east (west is negative).
    pub longitude: f64,
    /// Its time zone's IANA name, such as `America/Los_Angeles`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone: Option<String>,
}

/// `search`'s answer: the places called that, the likeliest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PlaceSearchResult {
    pub places: Vec<Place>,
}

/// `now`'s params: where.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WeatherParams {
    /// Degrees north, from -90 to 90.
    pub latitude: f64,
    /// Degrees east, from -180 to 180.
    pub longitude: f64,
}

/// What the weather is like at a place now, and today's high and low.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Weather {
    /// The temperature, in °C.
    pub temperature: f64,
    /// What it feels like, in °C.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feels_like: Option<f64>,
    /// The relative humidity, in percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub humidity: Option<f64>,
    /// The wind's speed, in km/h.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wind_speed: Option<f64>,
    /// The WMO weather code (0 clear, 3 overcast, 61 slight rain...).
    pub code: u8,
    /// The code in words, such as `Partly cloudy`.
    pub description: String,
    /// Whether the sun is up there.
    pub is_day: bool,
    /// Today's highest temperature there, in °C.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub high: Option<f64>,
    /// Today's lowest temperature there, in °C.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low: Option<f64>,
    /// When it was so, in ms since the epoch.
    pub time: i64,
}

/// A WMO weather code in words, as Open-Meteo documents them.
pub fn describe(code: u8) -> &'static str {
    match code {
        0 => "Clear sky",
        1 => "Mainly clear",
        2 => "Partly cloudy",
        3 => "Overcast",
        45 => "Fog",
        48 => "Freezing fog",
        51 => "Light drizzle",
        53 => "Drizzle",
        55 => "Heavy drizzle",
        56 => "Light freezing drizzle",
        57 => "Freezing drizzle",
        61 => "Light rain",
        63 => "Rain",
        65 => "Heavy rain",
        66 => "Light freezing rain",
        67 => "Freezing rain",
        71 => "Light snow",
        73 => "Snow",
        75 => "Heavy snow",
        77 => "Snow grains",
        80 => "Light showers",
        81 => "Showers",
        82 => "Violent showers",
        85 => "Light snow showers",
        86 => "Snow showers",
        95 => "Thunderstorm",
        96 => "Thunderstorm with hail",
        97 => "Heavy thunderstorm",
        99 => "Thunderstorm with heavy hail",
        _ => "Unknown",
    }
}
