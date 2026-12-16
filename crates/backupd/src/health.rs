//! Whether the backups are still good: the newest one in each place, and what's wrong,
//! if anything needs the person. Settings lists these ([`BackupPlace`]), and the top
//! bar says when one has a problem.
//!
//! Only places in use count: a backup server once set up, and USB drives once one has
//! been used. A device whose clock isn't set yet has no problems, its ages being wrong.

use std::time::Duration;

use protocol::backup::{BackupPlace, OffsiteStatus, Place};
use serde::{Deserialize, Serialize};

const DAY: i64 = 24 * 60 * 60 * 1000;
/// A server backup is overdue when the newest is older than this (they're daily).
pub const SERVER_OVERDUE: i64 = 3 * DAY;
/// So is one to a USB drive, which someone has to plug in.
pub const DRIVE_OVERDUE: i64 = 14 * DAY;
/// How often the newest server backup is restored, to test it.
pub const TEST_EVERY: i64 = 7 * DAY;
/// No test has worked for this long: something's wrong.
pub const TEST_OVERDUE: i64 = 21 * DAY;
/// How long backupd runs before a server backup counts as overdue: a device that was
/// off for a week backs up by itself once it's on.
pub const GRACE: Duration = Duration::from_secs(15 * 60);
/// 2025-01-01: an earlier clock isn't set.
const CLOCK_FLOOR: i64 = 1_735_689_600_000;

/// What's remembered of a place between runs (times in ms since the epoch).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    /// When it was first used.
    pub since: i64,
    /// The newest good backup there.
    #[serde(default)]
    pub good: Option<i64>,
    /// When one was last restored as a test, and came back whole.
    #[serde(default)]
    pub restored: Option<i64>,
}

/// The places in use as of `now`, with backupd running for `up`.
pub fn places(
    drive: Option<&Kept>,
    server: Option<&Kept>,
    offsite: &OffsiteStatus,
    now: i64,
    up: Duration,
) -> Vec<BackupPlace> {
    let clock_set = now >= CLOCK_FLOOR;
    let mut out = Vec::new();
    if let Some(k) = drive {
        let problem = match k.good {
            _ if !clock_set => None,
            Some(t) if now - t > DRIVE_OVERDUE => Some(format!(
                "No backup to a USB drive for {} days. Plug in your backup drive.",
                days(now - t)
            )),
            None if now - k.since > DRIVE_OVERDUE => {
                Some("Your backup drive has no backup of this device yet. Plug it in.".into())
            }
            _ => None,
        };
        out.push(BackupPlace { place: Place::Drive, good: k.good, restored: None, problem });
    }
    if let Some(k) = server.filter(|_| offsite.set_up) {
        let newest = k.good.unwrap_or(k.since);
        let test = offsite.last_test.as_ref();
        let problem = if !clock_set {
            None
        } else if up >= GRACE && now - newest > SERVER_OVERDUE {
            let why =
                offsite.error.as_ref().map(|e| format!(" The last try failed: {e}.")).unwrap_or_default();
            Some(format!("No backup to the server for {} days.{why}", days(now - newest)))
        } else if let Some(t) = test.filter(|t| t.problem_count > 0) {
            let n = t.problem_count;
            Some(format!(
                "The last test restore found {n} {}. Your next backup is tested again.",
                if n == 1 { "problem" } else { "problems" }
            ))
        } else if up >= GRACE && k.good.is_some() && now - k.restored.unwrap_or(k.since) > TEST_OVERDUE {
            Some(format!(
                "No test restore from the server has worked for {} days.",
                days(now - k.restored.unwrap_or(k.since))
            ))
        } else {
            None
        };
        out.push(BackupPlace { place: Place::Server, good: k.good, restored: k.restored, problem });
    }
    out
}

/// Whether the newest server backup is due a test as of `now`: weekly, and after one
/// that found problems, as soon as there's a newer backup.
pub fn test_due(server: Option<&Kept>, offsite: &OffsiteStatus, now: i64) -> bool {
    let (Some(k), Some(last)) = (server, &offsite.last) else { return false };
    if !offsite.set_up || offsite.busy.is_some() || offsite.testing.is_some() || now < CLOCK_FLOOR {
        return false;
    }
    match &offsite.last_test {
        Some(t) if t.problem_count > 0 => last.taken > t.taken,
        _ => now - k.restored.unwrap_or(0) > TEST_EVERY,
    }
}

fn days(ms: i64) -> i64 {
    ms / DAY
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::backup::{OffsiteBackedUp, OffsiteTested};

    const NOW: i64 = 1_797_000_000_000;

    fn offsite(taken: i64) -> OffsiteStatus {
        let last = OffsiteBackedUp {
            name: "b".into(),
            taken,
            docs: 1,
            blobs: 0,
            left_out_docs: 0,
            left_out_bytes: 0,
            pieces_uploaded: 0,
            objects_uploaded: 0,
            bytes_uploaded: 0,
            bytes_total: 0,
        };
        OffsiteStatus { set_up: true, last: Some(last), ..OffsiteStatus::default() }
    }

    fn tested(taken: i64, problem_count: u64) -> Option<OffsiteTested> {
        Some(OffsiteTested {
            name: "b".into(),
            taken,
            tested: taken,
            docs: 1,
            blobs: 0,
            bytes_downloaded: 0,
            same: 1,
            changed_since: 0,
            added_since: 0,
            deleted_since: 0,
            problem_count,
            problems: vec![],
        })
    }

    fn problems(
        drive: Option<Kept>,
        server: Option<Kept>,
        o: &OffsiteStatus,
        now: i64,
    ) -> Vec<Option<String>> {
        places(drive.as_ref(), server.as_ref(), o, now, GRACE).into_iter().map(|p| p.problem).collect()
    }

    #[test]
    fn only_places_in_use_are_listed() {
        assert!(problems(None, None, &OffsiteStatus::default(), NOW).is_empty());
        let k = Kept { since: NOW, ..Kept::default() };
        assert_eq!(problems(Some(k), None, &OffsiteStatus::default(), NOW), [None]);
        assert!(problems(None, Some(k), &OffsiteStatus::default(), NOW).is_empty(), "no longer set up");
    }

    #[test]
    fn an_old_backup_is_overdue() {
        let at = |good| Some(Kept { since: 0, good: Some(good), restored: Some(NOW) });
        let o = offsite(NOW);
        assert_eq!(problems(at(NOW - DRIVE_OVERDUE), at(NOW - SERVER_OVERDUE), &o, NOW), [None, None]);
        let failed = OffsiteStatus { error: Some("the server can't be reached".into()), ..o.clone() };
        let late = problems(at(NOW - 16 * DAY), at(NOW - 5 * DAY), &failed, NOW);
        assert_eq!(
            late[0].as_deref(),
            Some("No backup to a USB drive for 16 days. Plug in your backup drive.")
        );
        assert_eq!(
            late[1].as_deref(),
            Some("No backup to the server for 5 days. The last try failed: the server can't be reached.")
        );
        // Just switched on after a week: it gets its chance first.
        let up = Duration::from_secs(60);
        assert_eq!(places(None, at(NOW - 7 * DAY).as_ref(), &o, NOW, up)[0].problem, None);
        // In 1970 nothing is late, nor in the future.
        assert_eq!(problems(at(NOW), at(NOW), &o, 5_000), [None, None]);
    }

    #[test]
    fn a_place_never_backed_up_to_is_overdue_too() {
        let k = |ago| Some(Kept { since: NOW - ago, ..Kept::default() });
        let o = OffsiteStatus { last: None, ..offsite(NOW) };
        assert_eq!(problems(k(DAY), k(DAY), &o, NOW), [None, None]);
        assert!(problems(k(15 * DAY), k(4 * DAY), &o, NOW).iter().all(Option::is_some));
    }

    #[test]
    fn a_test_is_due_weekly_and_its_problems_are_said() {
        let k = |restored| Kept { since: NOW - 90 * DAY, good: Some(NOW), restored };
        let mut o = offsite(NOW);
        assert!(test_due(Some(&k(None)), &o, NOW), "never tested");
        assert!(!test_due(Some(&k(Some(NOW - 6 * DAY))), &o, NOW));
        assert!(test_due(Some(&k(Some(NOW - 8 * DAY))), &o, NOW));
        assert_eq!(problems(None, Some(k(Some(NOW - 20 * DAY))), &o, NOW), [None]);
        let stale = problems(None, Some(k(Some(NOW - 22 * DAY))), &o, NOW);
        assert_eq!(stale[0].as_deref(), Some("No test restore from the server has worked for 22 days."));

        // Problems: said until a newer backup passes, which is tested at once.
        o.last_test = tested(NOW, 2);
        let bad = problems(None, Some(k(Some(NOW - DAY))), &o, NOW);
        assert!(bad[0].as_deref().unwrap().contains("found 2 problems"));
        assert!(!test_due(Some(&k(Some(NOW - DAY))), &o, NOW), "the same backup again");
        o.last.as_mut().unwrap().taken = NOW + DAY;
        assert!(test_due(Some(&k(Some(NOW - DAY))), &o, NOW + DAY));
    }
}
