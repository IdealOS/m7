# Sync protocol decision (#155)

Recorded 2026-12-11. Phase 1 of `docs/todo-sync-proposal.md`; part of epic
#142. Builds on Spike K in `docs/spikes.md`.

## Decision

1. **Keep Loro.** Spike K's reasons stand (every stored document, history and
   undo are built on Loro versions; Automerge's end-to-end encryption is still
   alpha). Its JavaScript build reads and writes the same updates as dbd's Rust
   one, checked below.
2. **Write our own small protocol: encrypted append-only update logs in
   backup-server, over HTTPS.** Don't adopt Loro's protocol for this step.
   Read it for ideas, and revisit it for real-time rooms (#152).
3. **Encrypt with backup-crypto's scheme everywhere:** XChaCha20-Poly1305, keys
   from the vault's recovery code. In the browser, the `@noble` libraries
   (`@noble/ciphers`, and `@noble/hashes` and `@noble/curves` for HKDF,
   Argon2 and Ed25519): audited, MIT, no dependencies. They produce the same
   bytes as the Rust `chacha20poly1305` crate.

## Loro's protocol (`loro-dev/protocol`)

- **Licence: MIT**, every package and the Rust workspace (its README). Spike
  K's open question is answered: we may reuse any of it.
- **Shape:** real-time rooms over one WebSocket, one room per document, and a
  server that holds each room's document so new peers can load it. Built for
  live editing between peers that are online at the same time.
- **Maturity:** 0.x (`loro-protocol` 0.3, `loro-websocket` 0.6), about 40
  stars, last push September 2026. Its end-to-end encryption extension is
  marked experimental, and the Rust client's encryption helpers are
  snapshot-only.
- **Encryption: AES-GCM only** (`protocol-e2ee.md`). The Pi 4's Cortex-A72 has
  no ARMv8 crypto extensions, which is why backups chose XChaCha20-Poly1305.
  Using it would mean a second cipher and a second key scheme beside backups.
- **No device model:** key distribution, enrolment and revocation are left to
  the application. backup-server already has vaults, Ed25519 device
  credentials, invite codes, quotas and an audit log.

What the first sync step needs is the opposite of what it offers: devices that
are rarely online together (the Pi, a laptop's browser tab), catching up
through a server that only stores ciphertext, with the auth we already run.

## The protocol, as built (#150)

New endpoints in backup-server, under the vault's existing device credentials
(signed requests, as backups use); the device half is in backupd
(`crates/backupd/src/offsite/sync.rs`), which already holds the vault key, the
signing key and the server's address. Sealing and the wire format are
`crates/backup-crypto/src/sync.rs`.

- **A log per document.** Its name is an HMAC-SHA256 of the document id under a
  key from the vault key, so the server can't tell documents apart by name.
  Each record is `nonce (24 random bytes) | XChaCha20-Poly1305(sync key, nonce,
  AAD = "idealos-sync-v1" | log name, payload)`, and the payload is a small
  JSON header (id, type, created, updated) and the Loro bytes. `updated` is when
  the sending device last changed the document, so it has the same date
  everywhere; after edits made apart, the later time stays. Records from before
  it was sent count as changed when they arrive. A record can't be moved
  to another log; a replayed one changes nothing, since Loro ignores changes
  it has.
- **Upload:** `POST /v1/sync/logs/{log}` with a record (up to 4 MB); the reply
  is its sequence number in the vault. Records count toward the vault's quota.
- **Catch up:** `GET /v1/sync/changes?after={cursor}&limit=N` returns the
  vault's records after the cursor themselves, oldest first, about 8 MB at a
  time, with the last number in `x-sync-last`. One cursor per device covers
  every document; a device that joins later reads from 0.
- **Apply:** open, then `db::Store::sync_import`. A record that won't open or
  merge is skipped and logged rather than holding up the rest.
- **Server storage:** an append-only `records` file per vault and an `index` of
  where each starts (`crates/backup-server/src/sync.rs`). Nothing is removed.
- **Compaction (later):** a device uploads one record holding a fresh snapshot
  and marks it as a base; the server may then drop the entries before it,
  after a grace period so slower devices aren't left without their next record.
- **Devices:** the first device sets offsite backup up as before; each other
  device joins the same vault with an invite of its own and the first device's
  recovery code (`offsite_setup` with `recovery_code`, or Settings), which opens
  the vault key from the vault's key file. Then Settings' Sync to-dos and
  Sync notes switches (`sync_settings`) turn sync on; backupd runs a round every minute, and on
  `sync_now`, against dbd's system-only sync methods.
- **A type added later:** a device passes over records of types it doesn't sync,
  so when one is added it reads the vault's records again from 0.
- **Text:** a TextDocument's title and body (the fields its schema lists in
  `x-text`), and the titles and notes of to-dos, projects and areas, are Loro text
  from the moment a document is made. Older ones are converted as their type starts
  to sync, or, if other devices have them already, by the first edit. Devices that
  convert the same string apart must end up with one text, not one each, or one
  device's edits would be lost. So the string is typed in by a change that every
  device makes the same, down to its author's id, which Loro then takes only once
  (`first_text` in `crates/db/src/loro_json.rs`; it can never change). If the
  devices had different strings, the text holds both. Setting such a field whole
  edits the text rather than replacing it, so that merges too.
- **Trimming:** `osctl db trim` refuses a type that syncs. A change made on another
  device can't be merged once the history it was made to is gone.
- **Lists of plain values** (tags), or of lists of them: setting one edits the list that's there, with
  the fewest items put in and taken out, so tags added and removed on two devices
  while apart all end up added and removed. Two devices that add the same tag leave
  it there twice, so whatever shows tags shows each once. A list that holds objects
  (a to-do's checklist) is still replaced whole, and so is any list where the field
  was missing on both sides: then one side's wins.
- **Pictures and files** (#151): a synced document arrives without the blobs it
  refers to, and the reference is kept until a blob does. The server has them
  already, or gets them now, as offsite backup keeps them: small ones in packs, big
  ones in parts, sealed under the vault key. So nothing is stored twice. After each
  round a device tells the vault where the files of its synced documents are, up to
  1000 in a record of type `$files`, all in one log. The others keep that, and
  download a file when they want it (`crates/backupd/src/offsite/files.rs`). If the
  weekly check finds one gone from the server, a device that has the file sends it
  and says where it is again.
- **Erasing everywhere:** a delete is `deleted` in the document's `sys` map, which Undo on
  any device takes back; its files stay for that. `erase` with `everywhere` sets
  `erased` there too. A device that takes that in drops the document's files, and its
  copies in restore points, and nothing brings it back: if another device undid the
  delete meanwhile, it's still erased. The small Loro state stays, for devices that were
  away. A device from before this (2027-01) sees a plain delete and keeps the files. The
  server removes its copies of the files 30 days later (`docs/backup-server.md`); where they
  were is taken back in a record of type `$erased`.
- **Notification:** none; devices poll `changes` (cheap: a cursor compare)
  every 30 to 60 seconds and when they make a change. A long-poll or WebSocket
  can come later without changing the records.

## What the interop check found

`spikes/loro-interop` (run it with its `run.sh`):

- A Todo written by Rust `loro` 1.18.0 the way dbd writes it opens in
  `loro-crdt` 1.20.0, and an update the browser makes concurrently, from an
  older version, merges back in Rust. Both sides end with the same document.
- `@noble/ciphers` and the `chacha20poly1305` crate seal to identical bytes
  and open each other's records.
- The browser build is a 4.6 MB WebAssembly file, 1.5 MB gzipped: fine for an
  installed app, loaded once.

## What this means for the next step (#149)

- **Lists were replaced, not merged.** dbd turned a JSON merge patch's array
  into a new Loro list, so when both sides edited a to-do's `tags` or
  `checklist` while apart, one side's whole list won. The check above merged two
  tag edits only because the browser pushed into the existing list. Lists of plain
  values, `tags` among them, are now edited in place (`relist` in
  `crates/db/src/loro_json.rs`). `checklist`, a list of objects, is still replaced.
- **Deletes need tombstones** so a removal reaches devices that were offline.
- **Peer ids:** each browser install needs its own random 64-bit peer id,
  kept with its data, never shared between tabs writing at once.

## Not done

The issue also asked for Automerge 3 against Loro on the Pi 4, and Loro's
document sizes over long histories. Neither was run: Spike K already chose
Loro on cost of switching alone, and nothing found here argues for
reopening it. Measuring Loro's long-history sizes fits better with #149, on
real Todo and Notes documents.
