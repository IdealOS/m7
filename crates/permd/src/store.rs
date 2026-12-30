//! Grants and the audit log, in permd's own SQLite file.
//!
//! The file is permd's alone, outside the database, so apps can't read or change
//! it through `db`, and dbd can enforce grants without depending on itself.

use std::path::Path;

use protocol::perm::{AuditAction, AuditEntry, Grant, GrantsResult, Rule};
use protocol::{renamed, session};
use rusqlite::{Connection, OptionalExtension, params};

const SCHEMA: &str = "
CREATE TABLE grants (
    id      INTEGER PRIMARY KEY,
    app     TEXT NOT NULL,
    rule    TEXT NOT NULL,          -- a Rule, as JSON
    granted INTEGER NOT NULL,       -- ms since the epoch
    by      TEXT NOT NULL
) STRICT;
CREATE INDEX grants_app ON grants (app);
CREATE TABLE audit (
    id     INTEGER PRIMARY KEY,
    at     INTEGER NOT NULL,
    app    TEXT NOT NULL,
    action TEXT NOT NULL,           -- grant, revoke or deny
    rule   TEXT NOT NULL,
    by     TEXT NOT NULL
) STRICT;
";

/// Most audit entries `audit` returns at once.
pub const MAX_AUDIT: u32 = 10_000;

/// Most documents opened in one app that it keeps its access to. Every change
/// publishes the whole table, and nothing else takes these grants away.
pub const MAX_OPENED: usize = 500;

/// How the name of a tool that granted something starts: a connection that's
/// neither a service nor an app, as `osctl` and the installer are.
pub const TOOL: &str = "conn ";

pub struct Store {
    conn: Connection,
}

pub type Result<T> = rusqlite::Result<T>;

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Store::init(conn)
    }

    pub fn open_in_memory() -> Result<Store> {
        Store::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Store> {
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version == 0 {
            conn.execute_batch(SCHEMA)?;
            conn.pragma_update(None, "user_version", 1)?;
        }
        Ok(Store { conn })
    }

    /// Every grant, oldest first, with the table's version.
    pub fn all(&self) -> Result<GrantsResult> {
        Ok(GrantsResult { grants: self.select(None)?, version: self.version()? })
    }

    /// App `app`'s grants, oldest first.
    pub fn of(&self, app: &str) -> Result<GrantsResult> {
        Ok(GrantsResult { grants: self.select(Some(app))?, version: self.version()? })
    }

    /// Grows with every change: the newest audit entry.
    pub fn version(&self) -> Result<i64> {
        self.conn.query_row("SELECT IFNULL(max(id), 0) FROM audit", [], |r| r.get(0))
    }

    fn select(&self, app: Option<&str>) -> Result<Vec<Grant>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, app, rule, granted, by FROM grants WHERE ?1 IS NULL OR app = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map([app], |r| {
            let rule: String = r.get(2)?;
            Ok(Grant {
                id: r.get(0)?,
                app: r.get(1)?,
                rule: parse_rule(&rule)?,
                granted: r.get(3)?,
                by: r.get(4)?,
            })
        })?;
        rows.collect()
    }

    /// Of `rules`, those app `app` doesn't hold yet (exactly as written).
    pub fn missing(&self, app: &str, rules: &[Rule]) -> Result<Vec<Rule>> {
        let held: Vec<Rule> = self.select(Some(app))?.into_iter().map(|g| g.rule).collect();
        let mut out: Vec<Rule> = Vec::new();
        for r in rules {
            if !held.contains(r) && !out.contains(r) {
                out.push(r.clone());
            }
        }
        Ok(out)
    }

    /// Give app `app` the rules it doesn't hold yet, recorded as granted by `by`.
    /// Returns the new grants.
    ///
    /// Of the documents session opened in the app, it keeps the [`MAX_OPENED`]
    /// opened last; opening one again counts, though it changes nothing else.
    pub fn grant(&mut self, app: &str, rules: &[Rule], by: &str) -> Result<Vec<Grant>> {
        self.give(app, rules, by, false)
    }

    /// Make `rules` all that tools have granted app `app`: like [`Store::grant`],
    /// and the grants a tool made before that aren't among them go, in the same
    /// transaction. Those the user or a service (session, for a document opened in
    /// the app) made stay. Returns the new grants.
    pub fn replace(&mut self, app: &str, rules: &[Rule], by: &str) -> Result<Vec<Grant>> {
        self.give(app, rules, by, true)
    }

    fn give(&mut self, app: &str, rules: &[Rule], by: &str, replace: bool) -> Result<Vec<Grant>> {
        let new = self.missing(app, rules)?;
        let opening = by == session::SERVICE;
        let old = if replace || opening { self.select(Some(app))? } else { Vec::new() };
        let tx = self.conn.transaction()?;
        let now = now_ms();
        let mut gone: Vec<&Grant> = Vec::new();
        if replace {
            gone.extend(old.iter().filter(|g| g.by.starts_with(TOOL) && !rules.contains(&g.rule)));
        }
        if opening {
            let (again, mut before): (Vec<&Grant>, Vec<&Grant>) =
                old.iter().filter(|g| is_opened(g)).partition(|g| rules.contains(&g.rule));
            for g in &again {
                tx.execute("UPDATE grants SET granted = ?1 WHERE id = ?2", [now, g.id])?;
            }
            before.sort_by_key(|g| (g.granted, g.id));
            let over = (before.len() + again.len() + new.len()).saturating_sub(MAX_OPENED);
            gone.extend(before.into_iter().take(over));
        }
        for g in gone {
            tx.execute("DELETE FROM grants WHERE id = ?1", [g.id])?;
            audit(&tx, now, app, AuditAction::Revoke, &rule_json(&g.rule), by)?;
        }
        let mut made = Vec::new();
        for rule in new {
            let text = rule_json(&rule);
            tx.execute(
                "INSERT INTO grants (app, rule, granted, by) VALUES (?1, ?2, ?3, ?4)",
                params![app, text, now, by],
            )?;
            made.push(Grant {
                id: tx.last_insert_rowid(),
                app: app.into(),
                rule,
                granted: now,
                by: by.into(),
            });
            audit(&tx, now, app, AuditAction::Grant, &text, by)?;
        }
        tx.commit()?;
        Ok(made)
    }

    /// Copy the grants the system's own apps hold under their old ids to their new
    /// ones (#1596), as they were granted. The old ones stay, for the system before
    /// this one. Each app's are copied once, which the audit log says: one revoked
    /// since then doesn't come back. Returns how many were copied.
    pub fn rename_apps(&mut self) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let now = now_ms();
        let mut copied = 0;
        for (old, new) in renamed::apps() {
            let done: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM audit WHERE app = ?1 AND by = ?2)",
                [new.as_str(), renamed::ORIGIN],
                |r| r.get(0),
            )?;
            if done {
                continue;
            }
            let held: Vec<(String, i64, String)> = tx
                .prepare_cached("SELECT rule, granted, by FROM grants WHERE app = ?1 ORDER BY id")?
                .query_map([old], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<Result<_>>()?;
            for (rule, granted, by) in held {
                // A rule may name an app too: its settings, by their keys.
                let mut json = serde_json::to_value(parse_rule(&rule)?).expect("rules serialize");
                renamed::strings(&mut json);
                let rule = rule_json(&parse_rule(&json.to_string())?);
                copied += tx.execute(
                    "INSERT INTO grants (app, rule, granted, by) SELECT ?1, ?2, ?3, ?4
                     WHERE NOT EXISTS (SELECT 1 FROM grants WHERE app = ?1 AND rule = ?2)",
                    params![new, rule, granted, by],
                )?;
                audit(&tx, now, &new, AuditAction::Grant, &rule, renamed::ORIGIN)?;
            }
        }
        tx.commit()?;
        Ok(copied)
    }

    /// Remove the grants with ids `ids` and, if given, every grant of `app`.
    /// Returns how many went.
    pub fn revoke(&mut self, ids: &[i64], app: Option<&str>, by: &str) -> Result<u64> {
        let tx = self.conn.transaction()?;
        let now = now_ms();
        let mut gone = Vec::new();
        {
            let mut find = tx.prepare("SELECT app, rule FROM grants WHERE id = ?1")?;
            for id in ids {
                if let Some(row) = find.query_row([id], |r| Ok((*id, r.get(0)?, r.get(1)?))).optional()? {
                    gone.push(row);
                }
            }
            if let Some(app) = app {
                let mut all = tx.prepare("SELECT id, app, rule FROM grants WHERE app = ?1")?;
                for row in all.query_map([app], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))? {
                    let row: (i64, String, String) = row?;
                    if !gone.iter().any(|g: &(i64, String, String)| g.0 == row.0) {
                        gone.push(row);
                    }
                }
            }
        }
        for (id, app, rule) in &gone {
            tx.execute("DELETE FROM grants WHERE id = ?1", [id])?;
            audit(&tx, now, app, AuditAction::Revoke, rule, by)?;
        }
        tx.commit()?;
        Ok(gone.len() as u64)
    }

    /// Record that the user turned down app `app`'s request for `rules`.
    pub fn deny(&mut self, app: &str, rules: &[Rule]) -> Result<()> {
        let tx = self.conn.transaction()?;
        let now = now_ms();
        for rule in rules {
            audit(&tx, now, app, AuditAction::Deny, &rule_json(rule), "user")?;
        }
        tx.commit()
    }

    /// The newest `limit` audit entries, newest first.
    pub fn audit(&self, limit: u32) -> Result<Vec<AuditEntry>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT id, at, app, action, rule, by FROM audit ORDER BY id DESC LIMIT ?1")?;
        let rows = stmt.query_map([limit.min(MAX_AUDIT)], |r| {
            let action: String = r.get(3)?;
            let rule: String = r.get(4)?;
            Ok(AuditEntry {
                id: r.get(0)?,
                at: r.get(1)?,
                app: r.get(2)?,
                action: match action.as_str() {
                    "grant" => AuditAction::Grant,
                    "revoke" => AuditAction::Revoke,
                    _ => AuditAction::Deny,
                },
                rule: parse_rule(&rule)?,
                by: r.get(5)?,
            })
        })?;
        rows.collect()
    }
}

fn audit(
    tx: &rusqlite::Transaction,
    at: i64,
    app: &str,
    action: AuditAction,
    rule: &str,
    by: &str,
) -> Result<()> {
    let action = match action {
        AuditAction::Grant => "grant",
        AuditAction::Revoke => "revoke",
        AuditAction::Deny => "deny",
    };
    tx.execute(
        "INSERT INTO audit (at, app, action, rule, by) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![at, app, action, rule, by],
    )?;
    Ok(())
}

/// Whether session made this grant, for a document opened in the app.
fn is_opened(g: &Grant) -> bool {
    g.by == session::SERVICE && matches!(&g.rule, Rule::Data(d) if d.one_document().is_some())
}

fn rule_json(rule: &Rule) -> String {
    serde_json::to_string(rule).expect("rules serialize")
}

fn parse_rule(text: &str) -> rusqlite::Result<Rule> {
    serde_json::from_str(text)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::perm::Access;

    #[test]
    fn replacing_drops_only_what_tools_granted_before() {
        let mut s = Store::open_in_memory().unwrap();
        let [v1, v2] = ["Note", "Image"].map(|t| Rule::data(t, &[Access::Read]));
        let [net, opened, asked] = [
            Rule::capability("network"),
            Rule::data("Document", &[Access::Read]),
            Rule::data("Contact", &[Access::Read]),
        ];
        s.grant("org.x.a", &[v1.clone(), net.clone()], "conn 1").unwrap();
        s.grant("org.x.a", std::slice::from_ref(&opened), "session").unwrap();
        s.grant("org.x.a", std::slice::from_ref(&asked), "user").unwrap();
        s.grant("org.x.b", std::slice::from_ref(&v1), "conn 1").unwrap();

        let made = s.replace("org.x.a", &[v2.clone(), net.clone()], "conn 2").unwrap();
        assert_eq!(made.iter().map(|g| &g.rule).collect::<Vec<_>>(), [&v2]);
        let held = |s: &Store, app: &str| -> Vec<Rule> {
            s.of(app).unwrap().grants.into_iter().map(|g| g.rule).collect()
        };
        assert_eq!(held(&s, "org.x.a"), [net.clone(), opened.clone(), asked.clone(), v2.clone()]);
        assert_eq!(held(&s, "org.x.b"), [v1], "other apps keep theirs");

        let v = s.version().unwrap();
        assert!(s.replace("org.x.a", &[net, v2], "conn 3").unwrap().is_empty());
        assert_eq!(s.version().unwrap(), v, "the same rules again change nothing");
        s.replace("org.x.a", &[], "conn 4").unwrap();
        assert_eq!(held(&s, "org.x.a"), [opened, asked]);
    }

    #[test]
    fn a_renamed_app_keeps_what_it_was_allowed_and_a_stranger_gets_nothing() {
        let mut s = Store::open_in_memory().unwrap();
        let setting = |key: &str| -> Rule {
            serde_json::from_value(serde_json::json!(
                {"type": "Setting", "access": ["read"], "filter": {"key": {"$in": [key]}}}
            ))
            .unwrap()
        };
        let asked = Rule::data("Contact", &[Access::Read]);
        s.grant("org.idealos.mail", &[Rule::capability("network")], "conn 1").unwrap();
        s.grant("org.idealos.mail", std::slice::from_ref(&asked), "user").unwrap();
        s.grant("org.idealos.videos", &[setting("org.idealos.videos.library")], "user").unwrap();
        s.grant("org.idealos.mine", std::slice::from_ref(&asked), "user").unwrap();
        s.conn.execute("UPDATE grants SET granted = id", []).unwrap();
        let before = s.all().unwrap().grants;

        assert_eq!(s.rename_apps().unwrap(), 3);
        let mail = s.of("org.moxon-os.mail").unwrap().grants;
        let kept: Vec<_> = mail.iter().map(|g| (&g.rule, g.granted, g.by.as_str())).collect();
        assert_eq!(kept, [(&Rule::capability("network"), 1, "conn 1"), (&asked, 2, "user")]);
        assert_eq!(
            s.of("org.moxon-os.videos").unwrap().grants[0].rule,
            setting("org.moxon-os.videos.library")
        );
        assert!(s.of("org.moxon-os.mine").unwrap().grants.is_empty(), "never the system's own");
        assert_eq!(s.all().unwrap().grants[..before.len()], before, "the old ones stay");

        s.revoke(&[mail[1].id], None, "settings").unwrap();
        let v = s.version().unwrap();
        assert_eq!(s.rename_apps().unwrap(), 0, "what was revoked doesn't come back");
        assert_eq!(s.version().unwrap(), v);
    }

    #[test]
    fn an_app_keeps_the_documents_opened_in_it_last() {
        let mut s = Store::open_in_memory().unwrap();
        let doc = |n: usize| -> Rule {
            serde_json::from_value(serde_json::json!(
                {"type": "Document", "access": ["read"], "filter": {"$id": format!("d{n}")}}
            ))
            .unwrap()
        };
        let open = |s: &mut Store, n: usize| s.grant("org.x.a", &[doc(n)], session::SERVICE).unwrap();
        let held = |s: &Store| -> Vec<Rule> {
            s.of("org.x.a").unwrap().grants.into_iter().map(|g| g.rule).collect()
        };
        let asked = doc(9_999);
        s.grant("org.x.a", std::slice::from_ref(&asked), "user").unwrap();
        for n in 0..MAX_OPENED {
            open(&mut s, n);
        }
        // Opened long ago, whatever the clock's resolution.
        s.conn.execute("UPDATE grants SET granted = id", []).unwrap();
        assert_eq!(held(&s).len(), MAX_OPENED + 1);

        // Opened again: nothing to publish, but it's no longer the oldest.
        let v = s.version().unwrap();
        assert!(open(&mut s, 0).is_empty());
        assert_eq!(s.version().unwrap(), v);

        assert_eq!(open(&mut s, MAX_OPENED).len(), 1);
        let now = held(&s);
        assert_eq!(now.len(), MAX_OPENED + 1);
        assert!(!now.contains(&doc(1)), "the one opened longest ago went");
        assert!(now.contains(&asked), "what the user allowed stays");
        assert!([0, 2, MAX_OPENED].iter().all(|&n| now.contains(&doc(n))));
        let log = s.audit(2).unwrap();
        assert_eq!((log[1].action, &log[1].rule), (AuditAction::Revoke, &doc(1)));

        // Another app's opened documents, and other grants, don't count.
        s.grant("org.x.b", &[doc(1)], session::SERVICE).unwrap();
        s.grant("org.x.a", &[Rule::capability("network")], "conn 1").unwrap();
        assert_eq!(held(&s).len(), MAX_OPENED + 2);
    }

    #[test]
    fn grants_are_kept_audited_and_revoked() {
        let mut s = Store::open_in_memory().unwrap();
        assert_eq!(s.all().unwrap(), GrantsResult::default());
        let read = Rule::data("Note", &[Access::Read]);
        let net = Rule::capability("network");
        let made = s.grant("org.x.a", &[read.clone(), net.clone(), read.clone()], "osctl").unwrap();
        assert_eq!(made.len(), 2, "duplicates are dropped");
        assert!(s.grant("org.x.a", std::slice::from_ref(&read), "osctl").unwrap().is_empty(), "held already");
        s.grant("org.x.b", std::slice::from_ref(&net), "user").unwrap();
        assert_eq!(s.of("org.x.a").unwrap().grants.len(), 2);
        assert_eq!(s.missing("org.x.b", &[read.clone(), net.clone()]).unwrap(), std::slice::from_ref(&read));
        let v = s.version().unwrap();

        assert_eq!(s.revoke(&[made[0].id, 999], None, "settings").unwrap(), 1);
        assert_eq!(s.of("org.x.a").unwrap().grants.iter().map(|g| &g.rule).collect::<Vec<_>>(), [&net]);
        assert_eq!(s.revoke(&[], Some("org.x.b"), "osctl").unwrap(), 1);
        s.deny("org.x.c", std::slice::from_ref(&read)).unwrap();
        assert!(s.version().unwrap() > v, "every change moves the version");

        let log = s.audit(100).unwrap();
        let actions: Vec<_> = log.iter().map(|e| (e.action, e.app.as_str(), e.by.as_str())).collect();
        assert_eq!(
            actions,
            [
                (AuditAction::Deny, "org.x.c", "user"),
                (AuditAction::Revoke, "org.x.b", "osctl"),
                (AuditAction::Revoke, "org.x.a", "settings"),
                (AuditAction::Grant, "org.x.b", "user"),
                (AuditAction::Grant, "org.x.a", "osctl"),
                (AuditAction::Grant, "org.x.a", "osctl"),
            ]
        );
    }
}
