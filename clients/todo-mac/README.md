# IdealOS To-Do for the Mac

The to-dos of an IdealOS device, on a Mac, synced through the vault's backup
server (`docs/todo-sync-proposal.md`, phase 4). A Tauri app: the window is React,
and the Rust side is IdealOS's own code.

- **The database** is `db::Store` (SQLite and Loro), the code the device runs,
  in `~/Library/Application Support/org.idealos.todo/todo.db`.
- **Sync** is backupd's round (`offsite::sync::sync_once`): this Mac is one more
  device in the vault. It syncs `Todo`, `Project` and `Area` documents every
  minute, and two seconds after a change made here.
- **Joining** takes the backup server's address, an invite from the server's
  owner (`backup-server invite VAULT --name mac`) and the recovery code the
  device showed when it set up off-site backup. The vault's keys go in the login
  Keychain (`org.idealos.todo`).
- **The rules** for filing a to-do (Inbox, Today, Upcoming, …) are the IdealOS
  Todo app's own, `apps/todo/src/todo.ts`, imported from the repo.
- **Completed to-dos** stay ticked in their lists until the day ends, then move
  to the Logbook. That's one of the shared rules.

## Building

It builds on its own, outside the repo's Cargo workspace and pnpm workspace, so
Tauri and WebKit stay out of IdealOS's builds.

```sh
npm install
npm run tauri build     # src-tauri/target/release/bundle/macos/IdealOS To-Do.app
npm run tauri dev       # the app, reloading the window as it changes
npm run dev             # the window alone in a browser, with sample to-dos in memory
```

## Checks

```sh
npm run typecheck && npm run lint && npm test
(cd src-tauri && cargo test && cargo clippy --all-targets -- -D warnings)
```

`src-tauri/tests/sync.rs` runs a real backup server: a device sets up a vault,
this app's core joins it with the recovery code, and to-dos go both ways.

The Rust crate stays on Tauri 2.12 (the newest for the repo's Rust 1.90), so the
npm packages are pinned to 2.12 to match.
