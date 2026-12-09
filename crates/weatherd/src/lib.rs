//! The `weather` service (see `protocol::weather`): places by name and the
//! weather at one, from Open-Meteo, fetched through `net-fetch`.
//!
//! [`openmeteo`] makes the addresses and reads the answers; [`Weatherd`]
//! answers the bus, keeping each place's weather a while so apps can ask often.

pub mod fake;
pub mod openmeteo;

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bus_client::service::{error, parse, to_value};
use bus_client::{Client, Incoming};
use fetch::helper::Fetch;
use fetch::{Fetched, Request};
use protocol::BusError;
use protocol::bus::code;
use protocol::weather::{
    MAX_PLACES, NOW_CACHE_SECS, PlaceSearchParams, PlaceSearchResult, Weather, WeatherParams, method,
};
use serde_json::Value;

/// The error code for a fetch that failed, or an answer that didn't make sense.
pub const UNAVAILABLE: &str = "unavailable";

/// The longest place name `search` takes, in bytes.
pub const MAX_NAME: usize = 100;

/// A place's weather is kept by its latitude and longitude in hundredths of a degree.
type Spot = (i32, i32);

pub struct Weatherd {
    fetch: Arc<dyn Fetch + Send + Sync>,
    /// Each place's weather, and when it was fetched.
    cache: std::cell::RefCell<HashMap<Spot, (Instant, Weather)>>,
}

impl Weatherd {
    pub fn new(fetch: Arc<dyn Fetch + Send + Sync>) -> Weatherd {
        Weatherd { fetch, cache: Default::default() }
    }

    /// Fetch `url` (off the bus's thread): its body, or why not in words.
    async fn get(&self, url: String) -> Result<Vec<u8>, BusError> {
        let fetch = self.fetch.clone();
        let req = Request { url, accept: Some("application/json".into()), ..Default::default() };
        let got = tokio::task::spawn_blocking(move || fetch.fetch(&req))
            .await
            .map_err(|e| error(UNAVAILABLE, format!("the fetch stopped: {e}")))?;
        match got {
            Ok(Fetched::Ok(r)) if r.status == 200 => Ok(r.body),
            Ok(Fetched::Ok(r)) => {
                Err(error(UNAVAILABLE, format!("the weather service answered {}", r.status)))
            }
            Ok(Fetched::NotModified) => Err(error(UNAVAILABLE, "the weather service answered 304")),
            Err(e) => Err(error(UNAVAILABLE, format!("couldn't reach the weather service: {e}"))),
        }
    }

    pub async fn handle(&self, method: &str, params: Value) -> Result<Value, BusError> {
        match method {
            method::SEARCH => {
                let p: PlaceSearchParams = parse(params)?;
                let name = p.name.trim();
                if name.is_empty() || name.len() > MAX_NAME {
                    return Err(error(code::BAD_REQUEST, format!("a name is 1 to {MAX_NAME} bytes")));
                }
                let body = self.get(openmeteo::search_url(name, MAX_PLACES)).await?;
                let places = openmeteo::read_search(&body).map_err(|e| error(UNAVAILABLE, e))?;
                Ok(to_value(PlaceSearchResult { places }))
            }
            method::NOW => {
                let p: WeatherParams = parse(params)?;
                let spot = spot(p.latitude, p.longitude).ok_or_else(|| {
                    error(code::BAD_REQUEST, "latitude is -90 to 90, longitude -180 to 180")
                })?;
                if let Some((at, w)) = self.cache.borrow().get(&spot)
                    && at.elapsed() < Duration::from_secs(NOW_CACHE_SECS)
                {
                    return Ok(to_value(w));
                }
                let body = self.get(openmeteo::now_url(spot)).await?;
                let w = openmeteo::read_now(&body).map_err(|e| error(UNAVAILABLE, e))?;
                let mut cache = self.cache.borrow_mut();
                cache.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(NOW_CACHE_SECS));
                cache.insert(spot, (Instant::now(), w.clone()));
                Ok(to_value(w))
            }
            other => Err(error(code::BAD_REQUEST, format!("weather has no method {other:?}"))),
        }
    }
}

/// A latitude and longitude in hundredths of a degree (about a kilometre),
/// as much as is sent; `None` off the Earth.
pub fn spot(latitude: f64, longitude: f64) -> Option<Spot> {
    let ok = |v: f64, max: f64| v.is_finite() && v.abs() <= max;
    (ok(latitude, 90.0) && ok(longitude, 180.0))
        .then(|| ((latitude * 100.0).round() as i32, (longitude * 100.0).round() as i32))
}

/// Serve on `bus`, which must already have claimed `weather`, until it closes.
/// Call it inside a [`tokio::task::LocalSet`].
pub async fn serve(bus: Client, weatherd: Weatherd) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    let weatherd = Rc::new(weatherd);
    while let Some(incoming) = requests.next().await {
        if let Incoming::Request { id, method, params, .. } = incoming {
            let (w, bus) = (weatherd.clone(), bus.clone());
            tokio::task::spawn_local(async move {
                let answer = w.handle(&method, params).await;
                let _ = bus.respond(id, answer).await;
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Answers each fetch with `body`, and remembers the addresses.
    struct Pretend {
        body: &'static str,
        asked: Mutex<Vec<String>>,
    }

    impl Fetch for Pretend {
        fn fetch(&self, req: &Request) -> Result<Fetched, fetch::Error> {
            self.asked.lock().unwrap().push(req.url.clone());
            Ok(Fetched::Ok(fetch::Response {
                status: 200,
                url: req.url.clone(),
                body: self.body.as_bytes().to_vec(),
                ..Default::default()
            }))
        }
    }

    fn run<T>(f: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
    }

    #[test]
    fn spots_are_hundredths_of_a_degree_on_the_earth() {
        assert_eq!(spot(47.6062, -122.3321), Some((4761, -12233)));
        assert_eq!(spot(-90.0, 180.0), Some((-9000, 18000)));
        assert_eq!(spot(90.5, 0.0), None);
        assert_eq!(spot(0.0, f64::NAN), None);
    }

    #[test]
    fn the_weather_is_kept_a_while() {
        let pretend = Arc::new(Pretend { body: openmeteo::tests::NOW, asked: Mutex::new(Vec::new()) });
        let w = Weatherd::new(pretend.clone());
        let ask = |lat: f64| serde_json::json!({"latitude": lat, "longitude": -122.3321});
        run(async {
            let first = w.handle("now", ask(47.6062)).await.unwrap();
            assert_eq!(first["description"], "Partly cloudy");
            w.handle("now", ask(47.6058)).await.unwrap();
            assert_eq!(pretend.asked.lock().unwrap().len(), 1, "the same spot, kept");
            w.handle("now", ask(48.0)).await.unwrap();
            assert_eq!(pretend.asked.lock().unwrap().len(), 2);
            assert!(w.handle("now", ask(91.0)).await.is_err());
            assert!(w.handle("search", serde_json::json!({"name": "  "})).await.is_err());
            assert!(w.handle("search", serde_json::json!({"name": "x".repeat(101)})).await.is_err());
            assert!(w.handle("forecast", Value::Null).await.is_err());
        });
        let asked = pretend.asked.lock().unwrap();
        assert!(asked[0].contains("latitude=47.61&longitude=-122.33"), "{}", asked[0]);
    }
}
