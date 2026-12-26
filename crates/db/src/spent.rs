//! Where a write's time went.
//!
//! A slow write is logged with its total, which doesn't say whether the time went in
//! the statements, in the commit (the log's fsync, or a checkpoint SQLite did inside
//! it), or outside SQLite altogether (#1433: single saves of 2 to 10 s on the Pi's
//! SD card with no cause to see). SQLite reports each statement's time as it
//! finishes; this adds them up for whoever is timing the work on this thread.
//!
//! Kept for each thread, since a store is used from the one thread that owns it.

use std::cell::RefCell;
use std::fmt;
use std::time::Duration;

use rusqlite::Connection;
use rusqlite::trace::{TraceEvent, TraceEventCodes};

/// What SQLite did on this thread since [`take`] was last called.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Spent {
    /// How many statements finished.
    pub statements: u32,
    /// Their time in all, commits included.
    pub total: Duration,
    /// The commits' part of that.
    pub commits: Duration,
    /// The slowest statement that wasn't a commit, and how long it took.
    pub slowest: Option<(Duration, String)>,
    /// Checkpoints run inside commits, because the log had grown past what the
    /// checkpointing thread is left to handle (see [`crate::checkpoint`]): their
    /// time, which is not part of `total`, and the log's pages at the longest.
    pub checkpoints: Duration,
    pub log_pages: u32,
    /// Waiting after commits for the checkpointing thread to catch a long log up.
    /// Not part of `total` either.
    pub held_back: Duration,
}

thread_local! {
    static SPENT: RefCell<Spent> = RefCell::default();
}

/// Count `conn`'s statements from now on, on whichever thread runs them.
pub fn follow(conn: &mut Connection) -> rusqlite::Result<()> {
    conn.trace_v2(
        TraceEventCodes::SQLITE_TRACE_PROFILE,
        Some(|event: TraceEvent<'_>| {
            if let TraceEvent::Profile(statement, took) = event {
                SPENT.with_borrow_mut(|spent| spent.add(&statement.sql(), took));
            }
        }),
    )
}

/// Count a checkpoint that a commit on this thread ran itself, with `pages` in the log.
pub(crate) fn checkpointed(pages: u32, took: Duration) {
    SPENT.with_borrow_mut(|spent| {
        spent.checkpoints += took;
        spent.log_pages = spent.log_pages.max(pages);
    });
}

/// Count a wait after a commit on this thread for the log to be caught up.
pub(crate) fn held_back(waited: Duration) {
    SPENT.with_borrow_mut(|spent| spent.held_back += waited);
}

/// What has been counted on this thread since the last call, which starts it again.
pub fn take() -> Spent {
    SPENT.with_borrow_mut(std::mem::take)
}

impl Spent {
    fn add(&mut self, sql: &str, took: Duration) {
        self.statements += 1;
        self.total += took;
        let start = sql.trim_start();
        if start.get(..6).is_some_and(|s| s.eq_ignore_ascii_case("commit"))
            || start.get(..3).is_some_and(|s| s.eq_ignore_ascii_case("end"))
        {
            self.commits += took;
        } else if self.slowest.as_ref().is_none_or(|(slowest, _)| took > *slowest) {
            self.slowest = Some((took, shortened(start)));
        }
    }
}

/// The start of a statement, on one line.
fn shortened(sql: &str) -> String {
    let mut line = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((at, _)) = line.char_indices().nth(120) {
        line.truncate(at);
        line.push('…');
    }
    line
}

impl fmt::Display for Spent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = |d: Duration| format!("{:.0} ms", d.as_secs_f64() * 1000.0);
        write!(f, "{} statements {}, of that commits {}", self.statements, s(self.total), s(self.commits))?;
        if !self.checkpoints.is_zero() {
            write!(
                f,
                "; checkpoints inside commits {} with {} pages in the log",
                s(self.checkpoints),
                self.log_pages
            )?;
        }
        if !self.held_back.is_zero() {
            write!(f, "; held back for the log {}", s(self.held_back))?;
        }
        if let Some((took, sql)) = &self.slowest {
            write!(f, "; slowest {}: {sql}", s(*took))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commits_are_told_from_the_statements_and_the_slowest_is_kept() {
        let ms = Duration::from_millis;
        let mut spent = Spent::default();
        spent.add("BEGIN", ms(1));
        spent.add("INSERT INTO docs\n   (id, data)   VALUES (?1, ?2)", ms(40));
        spent.add("UPDATE docs SET data = ?2 WHERE id = ?1", ms(15));
        spent.add("  commit", ms(2100));
        spent.add("END TRANSACTION", ms(5));
        assert_eq!(spent.statements, 5);
        assert_eq!(spent.total, ms(2161));
        assert_eq!(spent.commits, ms(2105));
        assert_eq!(spent.slowest, Some((ms(40), "INSERT INTO docs (id, data) VALUES (?1, ?2)".into())));
        assert_eq!(
            spent.to_string(),
            "5 statements 2161 ms, of that commits 2105 ms; slowest 40 ms: INSERT INTO docs (id, data) VALUES (?1, ?2)"
        );
        let long = format!("SELECT {}", "x, ".repeat(100));
        spent.add(&long, ms(50));
        assert_eq!(spent.slowest.unwrap().1.chars().count(), 121);
    }

    #[test]
    fn a_connections_statements_are_counted_on_the_thread_that_runs_them() {
        let mut conn = Connection::open_in_memory().unwrap();
        follow(&mut conn).unwrap();
        take();
        conn.execute_batch("CREATE TABLE t (n); BEGIN; INSERT INTO t VALUES (1); COMMIT").unwrap();
        let spent = take();
        assert_eq!(spent.statements, 4);
        assert!(spent.total >= spent.commits);
        assert!(spent.slowest.is_some());
        checkpointed(16_000, Duration::from_millis(4500));
        checkpointed(16_020, Duration::from_millis(500));
        let spent = take();
        assert_eq!((spent.checkpoints, spent.log_pages), (Duration::from_secs(5), 16_020));
        assert!(
            spent.to_string().ends_with("; checkpoints inside commits 5000 ms with 16020 pages in the log"),
            "{spent}"
        );
        // Taken: it starts again.
        assert_eq!(take(), Spent::default());
    }
}
