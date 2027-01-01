//! Whose request the frame loop handles next.
//!
//! Requests are handled in the order they came, except that no sender has more than
//! [`AHEAD`] of them in that line at once. The rest of its requests wait in a line of
//! its own, and one joins the back of the main line each time one of its is handled.
//! So an app that sends faster than its requests can be handled holds every other
//! sender up by at most `AHEAD` of its requests, not by all of them (#1430: other
//! apps' commits timed out behind one app's backlog), and a sender's own requests
//! are always handled in the order it sent them. Senders that keep up never notice:
//! between them the order is the order of arrival, as it always was.
//!
//! A sender with [`WAITING`] requests in its own line has further ones refused, so
//! what waits is bounded however fast it sends.
//!
//! The compositor's own traffic (answers to its requests, the settings it follows)
//! has no sender and no limit.

use std::collections::{HashMap, VecDeque};

use protocol::Sender;

use crate::desktop::Call;

/// How many of one sender's requests are in the main line at once: what another
/// sender's request can find ahead of it from any one sender.
pub const AHEAD: usize = 8;

/// How many of one sender's requests wait behind those before more are refused. An
/// app's SDK sends one commit a turn, so only a sender that isn't waiting for anything
/// gets here; a commit of a few hundred nodes is about 100 KB, so this is tens of MB.
pub const WAITING: usize = 256;

/// A sender, as a key: an app's connection number says which app it is.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Who {
    Service(String),
    Conn(u64),
}

impl From<&Sender> for Who {
    fn from(sender: &Sender) -> Self {
        match sender {
            Sender::Service(name) => Who::Service(name.clone()),
            Sender::App { conn, .. } | Sender::Conn(conn) => Who::Conn(*conn),
        }
    }
}

/// One sender's requests.
#[derive(Default)]
struct Line {
    /// How many are in the main line.
    ahead: usize,
    /// Those behind them, oldest first.
    waiting: VecDeque<Call>,
    /// How many were refused since this sender last caught up.
    refused: u64,
}

/// A request refused because its sender has [`WAITING`] of them waiting already.
#[derive(Debug)]
pub struct Refused {
    pub call: Call,
    /// Which refusal this is since the sender last caught up, from 1.
    pub nth: u64,
}

/// The requests waiting for the frame loop, in the order it handles them.
#[derive(Default)]
pub struct Turns {
    /// The main line, oldest first, with who sent each.
    next: VecDeque<(Option<Who>, Call)>,
    /// The senders with requests here.
    lines: HashMap<Who, Line>,
    /// Who sent each request that hasn't been handled yet, by its id, so that its
    /// cancel waits behind it.
    asked: HashMap<u64, Who>,
}

/// The id and sender of a request (not of a cancel, nor of the compositor's own
/// traffic).
fn request(call: &Call) -> Option<(u64, Option<&Sender>)> {
    match call {
        Call::Request { id, from, .. }
        | Call::Screenshot { id, from, .. }
        | Call::DrawSurface { id, from, .. } => Some((*id, from.as_ref())),
        _ => None,
    }
}

impl Turns {
    /// Add `call` to the line, or give it back if it's a request whose sender has too
    /// many waiting.
    pub fn push(&mut self, call: Call) -> Result<(), Refused> {
        let who = match &call {
            // After the request it cancels, if that hasn't been handled.
            Call::Cancel { id } => self.asked.get(id).cloned(),
            _ => request(&call).and_then(|(_, from)| from.map(Who::from)),
        };
        let Some(who) = who else {
            self.next.push_back((None, call));
            return Ok(());
        };
        let line = self.lines.entry(who.clone()).or_default();
        let is_request = request(&call).is_some();
        if line.waiting.is_empty() && line.ahead < AHEAD {
            line.ahead += 1;
        } else if is_request && line.waiting.len() >= WAITING {
            line.refused += 1;
            return Err(Refused { call, nth: line.refused });
        } else {
            if let Some((id, _)) = request(&call) {
                self.asked.insert(id, who);
            }
            line.waiting.push_back(call);
            return Ok(());
        }
        if let Some((id, _)) = request(&call) {
            self.asked.insert(id, who.clone());
        }
        self.next.push_back((Some(who), call));
        Ok(())
    }

    /// The next to handle.
    pub fn pop(&mut self) -> Option<Call> {
        let (who, call) = self.next.pop_front()?;
        if let Some((id, _)) = request(&call) {
            self.asked.remove(&id);
        }
        let Some(who) = who else { return Some(call) };
        let Some(line) = self.lines.get_mut(&who) else { return Some(call) };
        match line.waiting.pop_front() {
            // Its place goes to the next of its own.
            Some(waiting) => self.next.push_back((Some(who), waiting)),
            None => {
                line.ahead -= 1;
                if line.ahead == 0 {
                    self.lines.remove(&who);
                }
            }
        }
        Some(call)
    }

    pub fn is_empty(&self) -> bool {
        self.next.is_empty()
    }

    /// How many are waiting, for all senders.
    pub fn len(&self) -> usize {
        self.next.len() + self.lines.values().map(|l| l.waiting.len()).sum::<usize>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn ask(conn: u64, id: u64) -> Call {
        Call::Request {
            id,
            from: Some(Sender::Conn(conn)),
            method: "commit".into(),
            params: Value::Null,
            stream: false,
        }
    }

    /// The ids of what's handled, in order, emptying the line.
    fn ids(turns: &mut Turns) -> Vec<u64> {
        std::iter::from_fn(|| turns.pop())
            .map(|call| match call {
                Call::Request { id, .. } => id,
                Call::Cancel { id } => id + 1000,
                _ => 0,
            })
            .collect()
    }

    #[test]
    fn senders_that_keep_up_are_handled_in_the_order_they_came() {
        let mut turns = Turns::default();
        for (conn, id) in [(1, 10), (2, 20), (1, 11), (3, 30), (2, 21), (1, 12)] {
            turns.push(ask(conn, id)).unwrap();
        }
        assert_eq!(turns.len(), 6);
        assert_eq!(ids(&mut turns), [10, 20, 11, 30, 21, 12]);
        assert!(turns.is_empty() && turns.lines.is_empty() && turns.asked.is_empty());
    }

    #[test]
    fn a_sender_far_behind_holds_another_up_by_a_few_requests_only() {
        let mut turns = Turns::default();
        for id in 0..200 {
            turns.push(ask(1, id)).unwrap();
        }
        turns.push(ask(2, 900)).unwrap();
        let order = ids(&mut turns);
        assert_eq!(order.iter().position(|id| *id == 900), Some(AHEAD));
        // And its own are still in the order it sent them.
        let own: Vec<u64> = order.into_iter().filter(|id| *id != 900).collect();
        assert_eq!(own, (0..200).collect::<Vec<_>>());
    }

    #[test]
    fn two_senders_far_behind_take_turns() {
        let mut turns = Turns::default();
        for id in 0..50 {
            turns.push(ask(1, id)).unwrap();
        }
        for id in 100..150 {
            turns.push(ask(2, id)).unwrap();
        }
        let order = ids(&mut turns);
        // A few of one, then as many of the other, and so on: neither gets more than
        // its places in the main line before the other is heard.
        let mut longest = 0;
        let mut run = 0;
        for pair in order.windows(2) {
            run = if (pair[0] < 100) == (pair[1] < 100) { run + 1 } else { 0 };
            longest = longest.max(run + 1);
        }
        assert_eq!(longest, AHEAD, "{order:?}");
        assert_eq!(order[..2 * AHEAD].iter().filter(|id| **id >= 100).count(), AHEAD);
    }

    #[test]
    fn a_sender_with_too_many_waiting_is_refused_until_it_catches_up() {
        let mut turns = Turns::default();
        for id in 0..(AHEAD + WAITING) as u64 {
            turns.push(ask(1, id)).unwrap();
        }
        let refused = turns.push(ask(1, 5000)).unwrap_err();
        assert!(matches!(refused, Refused { call: Call::Request { id: 5000, .. }, nth: 1 }));
        assert_eq!(turns.push(ask(1, 5001)).unwrap_err().nth, 2);
        // Others aren't.
        turns.push(ask(2, 900)).unwrap();
        // One handled makes room for one.
        turns.pop().unwrap();
        turns.push(ask(1, 5002)).unwrap();
        assert!(turns.push(ask(1, 5003)).is_err());
        // Caught up, it starts again.
        ids(&mut turns);
        turns.push(ask(1, 6000)).unwrap();
        assert_eq!(turns.lines[&Who::Conn(1)].refused, 0);
    }

    #[test]
    fn a_cancel_waits_behind_the_request_it_cancels() {
        let mut turns = Turns::default();
        for id in 0..20 {
            turns.push(ask(1, id)).unwrap();
        }
        turns.push(Call::Cancel { id: 15 }).unwrap(); // still waiting
        turns.push(ask(2, 900)).unwrap();
        let order = ids(&mut turns);
        let at = |id: u64| order.iter().position(|x| *x == id).unwrap();
        assert!(at(15) < at(1015), "{order:?}");
        assert!(at(19) < at(1015), "after the sender's later requests too: {order:?}");

        // One for a request already handled (a stream ending) doesn't wait for anyone.
        for id in 0..20 {
            turns.push(ask(1, id)).unwrap();
        }
        turns.pop().unwrap();
        turns.push(Call::Cancel { id: 0 }).unwrap();
        let order = ids(&mut turns);
        // Behind what was in the main line when it came, and no more.
        assert_eq!(order.iter().position(|x| *x == 1000), Some(AHEAD), "{order:?}");
    }

    #[test]
    fn the_compositors_own_traffic_is_never_limited() {
        let mut turns = Turns::default();
        for on in [true, false].into_iter().cycle().take(AHEAD + WAITING + 10) {
            turns.push(Call::Theme { dark: on }).unwrap();
        }
        assert_eq!(turns.len(), AHEAD + WAITING + 10);
        assert!(turns.lines.is_empty());
    }

    #[test]
    fn an_app_is_told_apart_by_its_connection() {
        let app = |conn| Sender::App { app: "org.example.notes".into(), conn };
        assert_eq!(Who::from(&app(4)), Who::from(&Sender::Conn(4)));
        assert_ne!(Who::from(&app(4)), Who::from(&app(5)));
        assert_ne!(Who::from(&Sender::Service("db".into())), Who::from(&Sender::Service("mail".into())));
    }
}
