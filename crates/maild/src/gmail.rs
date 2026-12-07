//! What maild needs from Gmail, as a trait: the real API over HTTPS, or a pretend
//! mailbox for development and tests ([`crate::fake`]). Results are typed, read
//! from Gmail's JSON by the functions here, which both use; a message stays
//! Gmail's JSON (`format=full`), which [`crate::message`] reads.

use serde_json::Value;

/// What went wrong talking to Gmail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// No answer: no network, or Google is down. Worth trying again.
    Unreachable(String),
    /// Gmail said no: the sign-in expired or was revoked, or the request was bad.
    Rejected(String),
    /// No such message (deleted meanwhile).
    NotFound,
    /// The history asked for is older than Gmail keeps: sync in full. (For
    /// contacts: the sync token has expired.)
    HistoryExpired,
    /// A contact changed at Google since it was read (its etag is old).
    Conflict,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Unreachable(why) => write!(f, "can't reach Gmail: {why}"),
            Error::Rejected(why) => write!(f, "Gmail refused: {why}"),
            Error::NotFound => f.write_str("no such message"),
            Error::HistoryExpired => f.write_str("Gmail's history doesn't go back that far"),
            Error::Conflict => f.write_str("it changed at Google meanwhile"),
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// The account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub email: String,
    /// Where its history is now: sync from here to see what changes next.
    pub history_id: String,
}

/// A label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    pub id: String,
    pub name: String,
    /// Gmail's own (`system`) or the user's (`user`).
    pub kind: String,
    pub color: Option<String>,
}

/// One page of message ids, newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListPage {
    pub ids: Vec<String>,
    pub next: Option<String>,
}

/// A message's id, thread and labels now (what history and `trash` report).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Brief {
    pub id: String,
    pub thread_id: String,
    pub labels: Vec<String>,
}

/// What happened to one message, in the order it happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Added(Brief),
    Deleted(String),
    /// Its labels changed; these are all of them now.
    Labels(Brief),
}

/// One page of history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryPage {
    pub changes: Vec<Change>,
    pub next: Option<String>,
    /// Where the history is now (on the last page, where to sync from next).
    pub history_id: String,
}

/// Gmail, as maild uses it. Methods block (the real one waits on the network),
/// so maild calls them off its runtime's thread.
pub trait Gmail: Send + Sync {
    fn profile(&self) -> Result<Profile>;
    fn labels(&self) -> Result<Vec<Label>>;
    /// Message ids, newest first, `max` at most, from page `page` (none for the
    /// first), only those matching Gmail search `query` if given.
    fn list(&self, page: Option<&str>, max: u32, query: Option<&str>) -> Result<ListPage>;
    /// A message as Gmail's JSON: `format=full`, or with `full` false
    /// `format=minimal` (id, thread, labels).
    fn message(&self, id: &str, full: bool) -> Result<Value>;
    /// The bytes of part `part` (its `attachmentId`) of message `message`.
    fn attachment(&self, message: &str, part: &str) -> Result<Vec<u8>>;
    /// What changed since history id `start`.
    fn history(&self, start: &str, page: Option<&str>) -> Result<HistoryPage>;
    /// Add and remove labels on messages `ids`.
    fn modify(&self, ids: &[String], add: &[String], remove: &[String]) -> Result<()>;
    fn trash(&self, id: &str) -> Result<Brief>;
    fn untrash(&self, id: &str) -> Result<Brief>;
    /// Send an RFC 5322 message (`raw`), in thread `thread` if given.
    fn send(&self, raw: &[u8], thread: Option<&str>) -> Result<Brief>;
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn bad(what: &str) -> Error {
    Error::Rejected(format!("Gmail sent {what} maild couldn't read"))
}

/// `users.getProfile`'s answer.
pub fn profile_from(v: &Value) -> Result<Profile> {
    Ok(Profile {
        email: text(v, "emailAddress").ok_or_else(|| bad("a profile"))?,
        history_id: text(v, "historyId").ok_or_else(|| bad("a profile"))?,
    })
}

/// `users.labels.list`'s answer.
pub fn labels_from(v: &Value) -> Result<Vec<Label>> {
    let items = v.get("labels").and_then(Value::as_array).ok_or_else(|| bad("labels"))?;
    Ok(items
        .iter()
        .filter_map(|l| {
            Some(Label {
                id: text(l, "id")?,
                name: text(l, "name")?,
                kind: text(l, "type").unwrap_or_else(|| "user".into()),
                color: l.get("color").and_then(|c| text(c, "backgroundColor")),
            })
        })
        .collect())
}

/// `users.messages.list`'s answer (no `messages` when there are none).
pub fn list_from(v: &Value) -> Result<ListPage> {
    let ids = match v.get("messages") {
        None => Vec::new(),
        Some(Value::Array(items)) => items.iter().filter_map(|m| text(m, "id")).collect(),
        Some(_) => return Err(bad("a message list")),
    };
    Ok(ListPage { ids, next: text(v, "nextPageToken") })
}

/// `users.messages.attachments.get`'s answer: the part's bytes.
pub fn attachment_from(v: &Value) -> Result<Vec<u8>> {
    v.get("data")
        .and_then(Value::as_str)
        .and_then(crate::message::unbase64)
        .ok_or_else(|| bad("an attachment"))
}

/// A message's id, thread and labels, from any message resource.
pub fn brief_from(m: &Value) -> Option<Brief> {
    Some(Brief {
        id: text(m, "id")?,
        thread_id: text(m, "threadId")?,
        labels: m
            .get("labelIds")
            .and_then(Value::as_array)
            .map(|l| l.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
            .unwrap_or_default(),
    })
}

/// `users.history.list`'s answer: each record's adds, deletes and label changes,
/// in order.
pub fn history_from(v: &Value) -> Result<HistoryPage> {
    let mut changes = Vec::new();
    for record in v.get("history").and_then(Value::as_array).into_iter().flatten() {
        let each = |key: &str| {
            record
                .get(key)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|x| x.get("message").and_then(brief_from))
                .collect::<Vec<_>>()
        };
        changes.extend(each("messagesAdded").into_iter().map(Change::Added));
        changes.extend(each("labelsAdded").into_iter().map(Change::Labels));
        changes.extend(each("labelsRemoved").into_iter().map(Change::Labels));
        changes.extend(each("messagesDeleted").into_iter().map(|b| Change::Deleted(b.id)));
    }
    Ok(HistoryPage {
        changes,
        next: text(v, "nextPageToken"),
        history_id: text(v, "historyId").ok_or_else(|| bad("history"))?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn gmails_answers_read_as_typed_results() {
        let p =
            profile_from(&json!({"emailAddress": "you@example.com", "historyId": "812", "messagesTotal": 9}));
        assert_eq!(p.unwrap(), Profile { email: "you@example.com".into(), history_id: "812".into() });
        assert!(profile_from(&json!({})).is_err());

        let labels = labels_from(&json!({"labels": [
            {"id": "INBOX", "name": "INBOX", "type": "system"},
            {"id": "Label_3", "name": "Receipts", "type": "user", "color": {"backgroundColor": "#16a766", "textColor": "#fff"}},
            {"name": "no id"}
        ]}))
        .unwrap();
        assert_eq!(labels.len(), 2);
        assert_eq!(labels[1].color.as_deref(), Some("#16a766"));

        let page = list_from(
            &json!({"messages": [{"id": "a", "threadId": "t"}, {"id": "b", "threadId": "t"}], "nextPageToken": "p2"}),
        );
        assert_eq!(page.unwrap(), ListPage { ids: vec!["a".into(), "b".into()], next: Some("p2".into()) });
        assert_eq!(list_from(&json!({"resultSizeEstimate": 0})).unwrap().ids, Vec::<String>::new());
    }

    #[test]
    fn history_lists_each_records_changes_in_order() {
        let m =
            |id: &str, labels: &[&str]| json!({"message": {"id": id, "threadId": "t1", "labelIds": labels}});
        let page = history_from(&json!({
            "history": [
                {"id": "5", "messages": [], "messagesAdded": [m("a", &["INBOX", "UNREAD"])]},
                {"id": "6", "labelsRemoved": [m("a", &["INBOX"])]},
                {"id": "7", "messagesDeleted": [m("b", &[])]}
            ],
            "historyId": "7"
        }))
        .unwrap();
        let brief = |labels: &[&str]| Brief {
            id: "a".into(),
            thread_id: "t1".into(),
            labels: labels.iter().map(|s| s.to_string()).collect(),
        };
        assert_eq!(
            page.changes,
            [
                Change::Added(brief(&["INBOX", "UNREAD"])),
                Change::Labels(brief(&["INBOX"])),
                Change::Deleted("b".into())
            ]
        );
        assert_eq!((page.next, page.history_id.as_str()), (None, "7"));
    }
}
