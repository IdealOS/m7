//! Taking in logins from another password manager's export: which are new, which
//! the vault has already, and which of two passwords stays
//! ([`protocol::passwords::ImportLoginsParams`]).

use std::collections::BTreeSet;

use protocol::passwords::{ImportedLogins, LoginToImport, MAX_ENTRIES, RefusedLogin, SavedLogin, origin};

use crate::host_of;
use crate::store::{Error, Result, Vault, check_entry};

impl Vault {
    /// Add `logins` at `now`, or with `preview` only say what that would do.
    pub fn import(
        &mut self,
        logins: Vec<LoginToImport>,
        replace: bool,
        preview: bool,
        now: i64,
    ) -> Result<ImportedLogins> {
        let mut all = self.all()?;
        // Logins the vault had; those after it came from this export.
        let had = all.len();
        let mut changed = BTreeSet::new();
        let mut did = ImportedLogins::default();
        for l in logins {
            let new = match login(l, now) {
                Ok(new) => new,
                Err(refused) => {
                    did.refused.push(refused);
                    continue;
                }
            };
            let (new, dated) = new;
            let is_same = |e: &SavedLogin| e.username == new.username && same_place(e, &new);
            // Of several, the one with this password; else one the vault had. Two rows
            // of one export with different passwords are both kept.
            let found = all
                .iter()
                .position(|e| is_same(e) && e.password == new.password)
                .or_else(|| all[..had].iter().position(is_same));
            let Some(i) = found else {
                changed.insert(all.len());
                all.push(new);
                did.added += 1;
                continue;
            };
            let mut e = all[i].clone();
            let differs = e.password != new.password;
            let take = differs && if dated { new.modified > e.modified } else { replace };
            if differs && !dated {
                did.unsure.push(e.title.clone());
            } else if differs && !take {
                did.older.push(e.title.clone());
            }
            if take {
                e.password = new.password;
                e.modified = new.modified;
            }
            for o in new.origins {
                if !e.origins.contains(&o) {
                    e.origins.push(o);
                }
            }
            if e.notes.is_empty() {
                e.notes = new.notes;
            }
            e.otp = e.otp.or(new.otp);
            // Too much altogether: leave the vault's as it was.
            let updated = e != all[i] && check_entry(&e).is_ok();
            if updated {
                all[i] = e;
                changed.insert(i);
            }
            if !differs || (dated && take) {
                *(if updated { &mut did.updated } else { &mut did.same }) += 1;
            }
        }
        if all.len() > MAX_ENTRIES {
            return Err(Error::Invalid(format!("the vault holds at most {MAX_ENTRIES} logins")));
        }
        if !preview {
            self.save_all(changed.iter().map(|&i| &all[i]))?;
        }
        Ok(did)
    }
}

/// Whether `a` and `b` are for the same place: an origin in common, or neither
/// has one and they're called the same.
fn same_place(a: &SavedLogin, b: &SavedLogin) -> bool {
    if a.origins.is_empty() && b.origins.is_empty() {
        return a.title == b.title;
    }
    a.origins.iter().any(|o| b.origins.contains(o))
}

/// `l` as a login of the vault, and whether the export said when it was changed.
fn login(l: LoginToImport, now: i64) -> std::result::Result<(SavedLogin, bool), RefusedLogin> {
    let mut origins = Vec::new();
    for o in l.origins.iter().filter_map(|o| origin(o)) {
        if !origins.contains(&o) {
            origins.push(o);
        }
    }
    let title = match l.title.trim() {
        "" => origins.first().map_or(l.username.as_str(), |o| host_of(o)).to_owned(),
        t => t.to_owned(),
    };
    // A date to come would win over every change made here.
    let dated = l.modified.filter(|&m| m > 0 && m <= now);
    let modified = dated.unwrap_or(now);
    let why = if l.password.is_empty() { Some("it has no password".to_owned()) } else { None };
    let id = Vault::new_id().map_err(|e| RefusedLogin { title: title.clone(), why: e.to_string() })?;
    let new = SavedLogin {
        id,
        title,
        origins,
        username: l.username,
        password: l.password,
        notes: l.notes,
        otp: l.otp.filter(|o| !o.is_empty()),
        created: modified,
        modified,
        last_used: None,
    };
    match why.or_else(|| check_entry(&new).err().map(|e| e.to_string())) {
        Some(why) => Err(RefusedLogin { title: new.title.chars().take(100).collect(), why }),
        None => Ok((new, dated.is_some())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Kdf;

    const NOW: i64 = 1_800_000_000_000;

    fn vault() -> Vault {
        let mut v = Vault::open_in_memory(Kdf::TEST).unwrap();
        v.setup("correct horse").unwrap();
        v
    }

    fn row(site: &str, username: &str, password: &str) -> LoginToImport {
        LoginToImport {
            origins: vec![site.into()],
            username: username.into(),
            password: password.into(),
            ..Default::default()
        }
    }

    fn passwords(v: &Vault) -> Vec<String> {
        let mut all: Vec<_> = v.all().unwrap().into_iter().map(|e| e.password).collect();
        all.sort();
        all
    }

    #[test]
    fn a_preview_says_the_same_and_changes_nothing() {
        let mut v = vault();
        let rows = vec![row("https://bsky.app/login", "josh", "a"), row("https://github.com", "josh", "b")];
        let preview = v.import(rows.clone(), false, true, NOW).unwrap();
        assert_eq!(preview.added, 2);
        assert!(v.all().unwrap().is_empty());
        assert_eq!(v.import(rows.clone(), false, false, NOW).unwrap(), preview);
        assert_eq!(v.matches("https://bsky.app").unwrap().entries[0].title, "bsky.app");
        // The same file again adds nothing.
        let again = v.import(rows, false, false, NOW).unwrap();
        assert_eq!((again.added, again.updated, again.same), (0, 0, 2));
    }

    #[test]
    fn the_password_changed_last_stays() {
        let mut v = vault();
        let dated = |password: &str, at: i64| LoginToImport {
            modified: Some(at),
            ..row("https://bsky.app", "josh", password)
        };
        v.import(vec![dated("first", NOW - 100)], false, false, NOW).unwrap();
        let older = v.import(vec![dated("older", NOW - 200)], false, false, NOW).unwrap();
        assert_eq!((older.older, older.updated), (vec!["bsky.app".to_owned()], 0));
        assert_eq!(passwords(&v), ["first"]);
        let newer = v.import(vec![dated("newer", NOW - 50)], false, false, NOW).unwrap();
        assert_eq!((newer.updated, newer.older.len()), (1, 0));
        assert_eq!(passwords(&v), ["newer"]);

        // With no date, the vault's stays unless asked. A date to come is no date.
        for row in [row("https://bsky.app", "josh", "unsure"), dated("unsure", NOW + 1)] {
            let kept = v.import(vec![row], false, false, NOW).unwrap();
            assert_eq!((kept.unsure.len(), kept.updated, kept.same), (1, 0, 0));
        }
        assert_eq!(passwords(&v), ["newer"]);
        v.import(vec![row("https://bsky.app", "josh", "unsure")], true, false, NOW).unwrap();
        assert_eq!(passwords(&v), ["unsure"]);
    }

    #[test]
    fn a_login_gains_what_it_lacked_and_keeps_what_it_has() {
        let mut v = vault();
        let mine = LoginToImport { notes: "mine".into(), ..row("https://bsky.app", "josh", "pw") };
        v.import(vec![mine], false, false, NOW).unwrap();
        let theirs = LoginToImport {
            origins: vec!["https://bsky.app".into(), "https://bsky.social".into()],
            notes: "theirs".into(),
            otp: Some("otpauth://totp/x".into()),
            ..row("", "josh", "pw")
        };
        let did = v.import(vec![theirs], false, false, NOW).unwrap();
        assert_eq!((did.added, did.updated), (0, 1));
        let e = &v.all().unwrap()[0];
        assert_eq!(e.origins, ["https://bsky.app", "https://bsky.social"]);
        assert_eq!((e.notes.as_str(), e.otp.as_deref()), ("mine", Some("otpauth://totp/x")));
    }

    #[test]
    fn two_passwords_for_one_account_in_a_file_are_both_kept() {
        let mut v = vault();
        let rows = vec![
            row("https://bsky.app", "josh", "a"),
            row("https://bsky.app", "josh", "b"),
            row("https://bsky.app", "josh", "a"),
            row("https://bsky.app", "work", "a"),
        ];
        let did = v.import(rows.clone(), true, false, NOW).unwrap();
        assert_eq!((did.added, did.same), (3, 1));
        assert_eq!(passwords(&v), ["a", "a", "b"]);
        let again = v.import(rows, true, false, NOW).unwrap();
        assert_eq!((again.added, again.same), (0, 4));
    }

    #[test]
    fn logins_without_a_website_go_by_their_title() {
        let mut v = vault();
        let app =
            |title: &str| LoginToImport { title: title.into(), ..row("android://x@com.app/", "josh", "p") };
        let did = v.import(vec![app("Library"), app("Gym"), app("Library")], false, false, NOW).unwrap();
        assert_eq!((did.added, did.same), (2, 1));
        assert!(v.all().unwrap().iter().all(|e| e.origins.is_empty()));
    }

    #[test]
    fn a_login_that_cant_be_kept_is_named_and_the_rest_come_in() {
        let mut v = vault();
        let long = "x".repeat(protocol::passwords::MAX_FIELD_BYTES + 1);
        let rows = vec![
            row("https://a.example", "josh", ""),
            row("https://b.example", "josh", &long),
            row("https://c.example", "josh", "p"),
        ];
        let did = v.import(rows, false, false, NOW).unwrap();
        assert_eq!(did.added, 1);
        let refused: Vec<&str> = did.refused.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(refused, ["a.example", "b.example"]);
    }

    #[test]
    fn too_many_logins_change_nothing() {
        let mut v = vault();
        let rows = (0..=MAX_ENTRIES).map(|i| row(&format!("https://s{i}.example"), "josh", "p")).collect();
        assert!(v.import(rows, false, false, NOW).is_err());
        assert!(v.all().unwrap().is_empty());
        v.lock();
        assert!(matches!(v.import(vec![], false, true, NOW), Err(Error::Locked)));
    }
}
