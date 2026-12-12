//! Saved sounds, found by name: `Sound` documents first, then the starter
//! sounds built into synthd (the JSON files in `sounds/`).

use bus_client::service::error;
use bus_client::{CallError, Client};
use protocol::BusError;
use protocol::bus::code as bus_code;
use protocol::db::{self, DocsResult};
use protocol::synth::{DOC_TYPE, Playable, SavedSound, code};
use serde_json::json;

/// The starter sounds, by name (the names `protocol::synth::STARTERS` lists).
const STARTERS: &[(&str, &str)] = &[
    ("notification", include_str!("../sounds/notification.json")),
    ("alarm", include_str!("../sounds/alarm.json")),
    ("success", include_str!("../sounds/success.json")),
    ("error", include_str!("../sounds/error.json")),
    ("click", include_str!("../sounds/click.json")),
];

/// A sound found by name, and whether it's an alarm.
#[derive(Debug, Clone)]
pub struct Named {
    pub what: Playable,
    pub alarm: bool,
}

/// Starter sound `name`, if there is one.
pub fn starter(name: &str) -> Option<Named> {
    let (_, json) = STARTERS.iter().find(|(n, _)| *n == name)?;
    let saved: SavedSound = serde_json::from_str(json).expect("the starter sounds parse");
    let what = Playable::new(saved.sound, saved.melody).expect("the starter sounds are valid");
    Some(Named { what, alarm: saved.alarm })
}

/// The `Sound` document called `name` changed last, if any, as something to
/// play. Read as synthd: saved sounds are for every app to play.
pub async fn saved(bus: &Client, name: &str) -> Result<Option<Named>, BusError> {
    let q = json!({"type": DOC_TYPE, "where": {"name": name}, "orderBy": [["$updated", "desc"]], "limit": 1});
    let v = bus.request(db::SERVICE, db::method::QUERY, q).await.map_err(|e| match e {
        CallError::Bus(e) => e,
        CallError::Disconnected => error(bus_code::NO_SUCH_SERVICE, "the bus closed the connection"),
    })?;
    let found: DocsResult = serde_json::from_value(v)
        .map_err(|e| error(bus_code::BAD_REQUEST, format!("db answered oddly: {e}")))?;
    let Some(doc) = found.docs.into_iter().next() else { return Ok(None) };
    let saved: SavedSound = serde_json::from_value(doc.data.into())
        .map_err(|e| error(bus_code::BAD_REQUEST, format!("saved sound {name:?} ({}): {e}", doc.id)))?;
    let alarm = saved.alarm;
    Playable::new(saved.sound, saved.melody)
        .map(|what| Some(Named { what, alarm }))
        .map_err(|e| error(bus_code::BAD_REQUEST, format!("saved sound {name:?} ({}): {e}", doc.id)))
}

/// Sound `name`: a saved one, else a starter. Without db (it isn't running),
/// only the starters.
pub async fn find(bus: &Client, name: &str) -> Result<Named, BusError> {
    match saved(bus, name).await {
        Ok(Some(p)) => return Ok(p),
        Ok(None) => {}
        Err(e) if e.code == bus_code::NO_SUCH_SERVICE => {}
        Err(e) => return Err(e),
    }
    starter(name).ok_or_else(|| error(code::NOT_FOUND, format!("no sound is called {name:?}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_starter_is_there_and_plays() {
        assert_eq!(
            STARTERS.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
            protocol::synth::STARTERS,
            "the protocol lists the same names"
        );
        for name in protocol::synth::STARTERS {
            let p = starter(name).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(p.alarm, *name == "alarm", "{name}");
            let d = p.what.duration();
            assert!(d > 0.0 && d < 4.0, "{name} lasts {d} s");
        }
        assert!(starter("nope").is_none());
    }
}
