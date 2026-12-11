//! temporal_rs's time zones, answered by jiff from the tzdb built into
//! app-host (the copy `crate::intl` uses), instead of temporal_rs's own tzif
//! reader.
//!
//! Two reasons. Intl and Temporal then agree on every offset, from one copy of
//! the code and data. And temporal_rs 0.2.6's reader turns some local times
//! just before a spring-forward into the wrong instant: `2026-03-07T12:00` in
//! America/New_York (EST) came out as 12:00 EDT, an hour early, while turning
//! that instant back into a local time gave 11:00 EST (see the test below).

use std::borrow::Cow;
use std::sync::RwLock;

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::{AmbiguousOffset, TimeZone};
use temporal_rs::provider::{
    CandidateEpochNanoseconds, EpochNanosecondsAndOffset, GapEntryOffsets, TimeZoneId, TimeZoneProvider,
    TransitionDirection, UtcOffsetSeconds,
};
use timezone_provider::TimeZoneProviderError;
use timezone_provider::epoch_nanoseconds::EpochNanoseconds;
use timezone_provider::provider::{IsoDateTime, NormalizedId, ResolvedId};

type TimeZoneProviderResult<T> = Result<T, TimeZoneProviderError>;

/// The provider every zone-dependent temporal_rs call gets.
pub static ZONES: Zones = Zones { zones: RwLock::new(Vec::new()) };

/// The zones asked for so far, by index (a `TimeZoneId`'s number): their names
/// as asked (in the tzdb's case) and jiff's zone.
pub struct Zones {
    zones: RwLock<Vec<(String, TimeZone)>>,
}

const UNKNOWN: TimeZoneProviderError = TimeZoneProviderError::Range("unknown time zone");

impl Zones {
    fn zone(&self, id: TimeZoneId) -> TimeZoneProviderResult<TimeZone> {
        let zones = self.zones.read().unwrap_or_else(|e| e.into_inner());
        zones.get(id.resolved.0).map(|(_, z)| z.clone()).ok_or(UNKNOWN)
    }
}

fn ns(t: Timestamp) -> i128 {
    t.as_nanosecond()
}

fn timestamp(ns: i128) -> TimeZoneProviderResult<Timestamp> {
    Timestamp::from_nanosecond(ns).map_err(|_| TimeZoneProviderError::InstantOutOfRange)
}

fn offset(seconds: i32) -> UtcOffsetSeconds {
    UtcOffsetSeconds(seconds as i64)
}

impl TimeZoneProvider for Zones {
    fn get(&self, ident: &[u8]) -> TimeZoneProviderResult<TimeZoneId> {
        let name = std::str::from_utf8(ident).map_err(|_| UNKNOWN)?;
        let mut zones = self.zones.write().unwrap_or_else(|e| e.into_inner());
        let i = match zones.iter().position(|(n, _)| n.eq_ignore_ascii_case(name)) {
            Some(i) => i,
            None => {
                let zone = crate::intl::zones().get(name).map_err(|_| UNKNOWN)?;
                let canonical = zone.iana_name().unwrap_or(name).to_string();
                zones.push((canonical, zone));
                zones.len() - 1
            }
        };
        Ok(TimeZoneId { normalized: NormalizedId(i), resolved: ResolvedId(i) })
    }

    fn identifier(&self, id: TimeZoneId) -> TimeZoneProviderResult<Cow<'_, str>> {
        let zones = self.zones.read().unwrap_or_else(|e| e.into_inner());
        zones.get(id.normalized.0).map(|(n, _)| Cow::Owned(n.clone())).ok_or(UNKNOWN)
    }

    fn canonicalized(&self, id: TimeZoneId) -> TimeZoneProviderResult<TimeZoneId> {
        Ok(id)
    }

    fn candidate_nanoseconds_for_local_epoch_nanoseconds(
        &self,
        id: TimeZoneId,
        local: IsoDateTime,
    ) -> TimeZoneProviderResult<CandidateEpochNanoseconds> {
        let zone = self.zone(id)?;
        let dt = DateTime::new(
            i16::try_from(local.year).map_err(|_| TimeZoneProviderError::InstantOutOfRange)?,
            local.month as i8,
            local.day as i8,
            local.hour as i8,
            local.minute as i8,
            local.second as i8,
            0,
        )
        .map_err(|_| TimeZoneProviderError::InstantOutOfRange)?;
        // The local time as if it were UTC, to the nanosecond.
        let sub = local.millisecond as i128 * 1_000_000
            + local.microsecond as i128 * 1_000
            + local.nanosecond as i128;
        let local_ns =
            ns(TimeZone::UTC.to_timestamp(dt).map_err(|_| TimeZoneProviderError::InstantOutOfRange)?) + sub;
        let at = |o: jiff::tz::Offset| EpochNanosecondsAndOffset {
            ns: EpochNanoseconds(local_ns - o.seconds() as i128 * 1_000_000_000),
            offset: offset(o.seconds()),
        };
        Ok(match zone.to_ambiguous_timestamp(dt).offset() {
            AmbiguousOffset::Unambiguous { offset } => CandidateEpochNanoseconds::One(at(offset)),
            AmbiguousOffset::Fold { before, after } => {
                CandidateEpochNanoseconds::Two([at(before), at(after)])
            }
            AmbiguousOffset::Gap { before, after } => {
                // The transition: the last one at or before the local time read with the offset after it.
                let past = timestamp(local_ns - after.seconds() as i128 * 1_000_000_000)?;
                let transition = zone
                    .preceding(past.checked_add(jiff::SignedDuration::from_nanos(1)).unwrap_or(past))
                    .next()
                    .map(|t| ns(t.timestamp()))
                    .ok_or(TimeZoneProviderError::Assert("a gap has a transition"))?;
                CandidateEpochNanoseconds::Zero(GapEntryOffsets {
                    offset_before: offset(before.seconds()),
                    offset_after: offset(after.seconds()),
                    transition_epoch: EpochNanoseconds(transition),
                })
            }
        })
    }

    fn transition_nanoseconds_for_utc_epoch_nanoseconds(
        &self,
        id: TimeZoneId,
        epoch_nanoseconds: i128,
    ) -> TimeZoneProviderResult<UtcOffsetSeconds> {
        Ok(offset(self.zone(id)?.to_offset(timestamp(epoch_nanoseconds)?).seconds()))
    }

    fn get_time_zone_transition(
        &self,
        id: TimeZoneId,
        epoch_nanoseconds: i128,
        direction: TransitionDirection,
    ) -> TimeZoneProviderResult<Option<EpochNanoseconds>> {
        let zone = self.zone(id)?;
        let t = timestamp(epoch_nanoseconds)?;
        let next = match direction {
            TransitionDirection::Next => zone.following(t).next(),
            TransitionDirection::Previous => zone.preceding(t).next(),
        };
        Ok(next.map(|tr| EpochNanoseconds(ns(tr.timestamp()))))
    }
}

#[cfg(test)]
mod tests {
    use super::super::ops::call;

    /// The local time the day before a spring-forward is still standard time.
    #[test]
    fn the_day_before_spring_forward_is_standard_time() {
        for (local, want) in [
            ("2026-03-07T12:00", "2026-03-07T12:00:00-05:00[America/New_York]"),
            ("2025-03-07T12:00", "2025-03-07T12:00:00-05:00[America/New_York]"),
            ("2026-03-08T02:30", "2026-03-08T03:30:00-04:00[America/New_York]"),
            ("2026-11-01T01:30", "2026-11-01T01:30:00-04:00[America/New_York]"),
        ] {
            let z = call("ZonedDateTime.from", &format!(r#"[{{"str":"{local}[America/New_York]"}},{{}}]"#))
                .unwrap();
            let s = z["s"].as_str().unwrap();
            let got = call("ZonedDateTime.toString", &format!("[{s:?},{{}}]")).unwrap();
            assert_eq!(got, want, "{local}");
        }
    }
}
