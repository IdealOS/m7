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

## The protocol, in outline

All of it is new endpoints in backup-server, under the vault's existing device
credentials (signed requests, as backups use).

- **A log per document.** The document's log name is an HMAC of its id under a
  vault sync key, so the server can't tell documents apart from their names.
  Each entry is one sealed record: `XChaCha20-Poly1305(key, random 24-byte
  nonce, AAD = log name | device id | the device's own record counter, Loro
  update bytes)`, so a record can't be moved to another log or replayed as
  another device's. The server numbers entries as it appends them; nothing is
  ever overwritten.
- **Upload:** `POST /v1/sync/{vault}/logs/{log}` with a record; the reply is
  its sequence number. A device uploads the Loro updates since the version it
  last uploaded for that document (`ExportMode::updates`).
- **Catch up:** `GET /v1/sync/{vault}/changes?after={cursor}` lists the
  logs appended to since a vault-wide cursor, so a device asks once, not per
  document. Then `GET .../logs/{log}?after={seq}` returns the new records.
  Each device keeps its cursor and, per log, the last sequence it imported.
- **Apply:** decrypt, `doc.import(bytes)`. Loro ignores changes it already
  has, so a retried download or upload is harmless.
- **Compaction:** a device uploads one record holding a fresh snapshot and
  marks it as a base; the server may then drop the entries before it, after
  a grace period so slower devices aren't left without their next record.
- **Notification:** none at first; devices poll `changes` (cheap: a cursor
  compare) every 30 to 60 seconds and when they make a change. A long-poll or
  WebSocket can come later without changing the records.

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

- **Lists are replaced, not merged.** dbd turns a JSON merge patch's array into
  a new Loro list (`crates/db/src/loro_json.rs`, `set`), so when both sides
  edit a to-do's `tags` or `checklist` while apart, one side's whole list
  wins. The check above merged two tag edits only because the browser pushed
  into the existing list. #149 should either give dbd list operations
  (insert, delete, move, as `splice` does for text) and have Todo use them,
  or accept last-writer-wins for those fields.
- **Deletes need tombstones** so a removal reaches devices that were offline.
- **Peer ids:** each browser install needs its own random 64-bit peer id,
  kept with its data, never shared between tabs writing at once.

## Not done

The issue also asked for Automerge 3 against Loro on the Pi 4, and Loro's
document sizes over long histories. Neither was run: Spike K already chose
Loro on cost of switching alone, and nothing found here argues for
reopening it. Measuring Loro's long-history sizes fits better with #149, on
real Todo and Notes documents.
