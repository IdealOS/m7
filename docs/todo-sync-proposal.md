# Syncing Todo between IdealOS and the Mac

A proposal to decide from. No code yet. It is the first slice of the sync half
of epic [#142](https://github.com/moxonhq/moxon-os/issues/142) (design in Spike K,
`docs/spikes.md`), narrowed to the Todo types and a Mac client.

## Decided so far

- **IdealOS syncs with IdealOS** through its own Loro documents, not through
  Apple Reminders, CalDAV or files (compared below).
- **The Mac runs only a Todo app**, written in React, not the IdealOS desktop.
- **The sync server is on the Linode**, beside the backup server
  (backup.josh.earth), which now has the disk space for it.

## Where things stand

- **Todo is all documents.** `Todo`, `Project` and `Area`
  (`apps/todo/src/todo.ts`), shaped like Things: title, notes, a checklist,
  tags, `start` (inbox, anytime, someday), `when` and `deadline` days, `$link`s
  to a project or area, `order`, `completed`. Every list is a query.
- **Each document is a Loro CRDT** (Rust `loro` 1.18). dbd keeps its Loro state
  beside the JSON copy it queries, and each database has its own Loro peer id.
  Writes are JSON merge patches, so an edit is a small Loro change to only the
  fields it touched. Nothing imports another device's changes yet.
- **The backup server** (`crates/backup-server`) stores encrypted objects it
  never reads, with vaults, device keys (Ed25519) and invite codes, behind pm2
  and TLS. Encryption is `crates/backup-crypto` (XChaCha20-Poly1305, keys from a
  recovery code). Spike K already decided that sync uses the same server, with
  end-to-end encrypted per-document update logs, and that the server never runs
  Loro.

## How it would work

```text
Pi: dbd <-> syncd ──┐                        ┌── React Todo (Mac): Loro in IndexedDB
                    ├─HTTPS─ Linode: backup-server + sync logs ─HTTPS─┤
(later: other IdealOS devices)               └── (later: other clients)
```

- **The server is a mailbox, not a database.** For each synced document it
  keeps an append-only log of encrypted Loro updates, named by a keyed hash of
  the document id so it can't tell what they are. A device sends its new
  updates and asks for everything after the last entry it has seen. It never
  merges anything: devices do that, so the server stays small and can't read a
  to-do.
- **Pi side, `syncd`.** A service like maild: it follows a live query on the
  synced types, exports each changed document's Loro updates since the version
  it last sent (`ExportMode::updates`), encrypts and uploads them, and imports
  what other devices sent. dbd applies an import like any write: one change
  set, the JSON copy, links and search updated together, so the Todo app's
  live queries just update.
- **Mac side, the React Todo app.** React, Vite and `loro-crdt` (Loro's own
  JavaScript/WASM build, same 1.x format). It keeps its own copy of the Todo
  documents as Loro docs in IndexedDB, so it opens and works offline, and syncs
  with the server when it can. It's one more device with its own peer id and
  device key. Encryption in the browser uses the same scheme as
  `backup-crypto`: XChaCha20-Poly1305 from one small audited library, or the
  Rust crate compiled to WASM so both sides share one implementation. It runs
  as a local page installed to the Dock from Safari or Chrome; a desktop shell
  can wrap it later if it should be a real app.

  *As built (`clients/todo-mac`):* a Tauri app instead, so the Mac runs
  IdealOS's own Rust for everything but the window: `db::Store` for the
  documents, backupd's `sync_once` for the round and `backup-crypto` for the
  keys, which sit in the Keychain. That drops `loro-crdt`, the browser crypto
  library and IndexedDB, and the two sides can't drift apart. The window
  imports `apps/todo/src/todo.ts` from the repo, which covers step 4 for now.
- **One Todo model.** The list rules, days and ordering in
  `apps/todo/src/todo.ts` have no widgets in them. They move to a shared
  package that both the IdealOS app and the React app import, so "Today" means
  the same thing on both. Widgets stay apart: the IdealOS app keeps the SDK,
  the Mac app uses React with React Aria and Lucide icons.
- **Joining.** A new device is enrolled in the vault with an invite code (as
  backups do today), and gets the sync key from a device that has it: a short
  code shown in Settings on the Pi, typed into the Mac app once.
- **Conflicts.** Loro merges per field: two edits to different fields both
  stay; two edits to the same field keep one (Todo's strings are plain values,
  not collaborative text). Deletes are a tombstone field rather than a dropped
  document, so they sync and undo works on both sides. Ties in `order` are
  already broken by `created`.
- **Offline.** Each side works alone and catches up when it reaches the
  server. Neither has to be on at the same time as the other.
- **Compaction.** Logs grow; now and then a device uploads an encrypted fresh
  snapshot of a document and the server drops the entries before it (Spike K).
  The Pi's history trimming (`reclaim.rs`) is unaffected: what it trims is
  local history, and the server log holds what other devices need.

## Why not the alternatives

| | IdealOS sync (this) | Apple Reminders bridge | CalDAV server | Shared files |
|---|---|---|---|---|
| What survives | Everything | No tags, checklists or sections: EventKit doesn't expose them | No tags or subtasks in Reminders | What the format holds |
| Conflicts | Merged per field | Last writer wins, against a store with no history | Refused writes, merged by hand | Whole-file copies |
| Needs on the Mac | A browser | A Swift helper always running (iCloud has no Reminders API) | Can't reach upgraded iCloud lists at all | An editor |
| Other types later | Any type, by turning it on | A bridge per Apple app | Tasks and calendars only | A format per type |

A Reminders bridge is still possible later as one more client, if the iPhone
and Siri matter.

## Phased plan

These line up with epic #142's sync steps; each needs its own go-ahead.

1. **Decide the protocol** (#155): our own log-of-updates as above, or Loro's
   own sync protocol and its encryption layer (check its licence first). Pick
   the browser crypto library.
2. **Sync engine in `crates/db`** (#149, Todo types only): export since a
   version, import as a change set, tombstones, per-device versions. Property
   tests: two stores edited at random, swapped, must end equal.
3. **Server logs and `syncd`** (#150): the update-log endpoints in
   backup-server on the Linode, and syncd on the Pi. Done when two IdealOS
   databases (the Pi and the Mac's `make mac` one, for testing) sync to-dos
   through the server, edits made offline included.
4. **The shared Todo model**: move the logic out of `apps/todo` into a package
   both apps use, with its tests.
5. **The React Todo app** (a first slice of #154): Inbox, Today, Upcoming,
   Anytime, Someday, Logbook, projects and areas, offline, syncing. Vitest
   tests plus a Playwright test that edits on both sides and checks they meet.
6. **More types**: Notes, the reading list, settings, by adding them to the
   synced types and writing their clients.

## External dependencies

- The Linode: the sync logs' directory and quota (backup-server's data
  directory, or one beside it), and the backup-server deploy updated with pm2.
- Where the Mac app is served from (a local page to start; the Linode later if
  it should open on any computer).
- The `network` grant for syncd.

## Not covered

Sharing with other people, real-time rooms and carets (#152, #153), and photos
and other blobs (#151). Todo has no blobs, so it needs none of those.
