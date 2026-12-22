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

## On an iPhone (an experiment)

The same app builds for iOS from `src-tauri/gen/apple`, an Xcode project made by
`tauri ios init` (change `project.yml`, not the `.xcodeproj` it generates). It
needs Xcode with an iOS simulator, and `rustup target add aarch64-apple-ios-sim`
(`aarch64-apple-ios` for a real iPhone).

A window under 640 pixels wide, narrower than the Mac's can be, gets the phone's
layout: one screen at a time, the lists, a list, or a to-do. `npm run dev` shows it
in a narrow browser window.

```sh
npm run tauri ios build -- --debug --target aarch64-sim   # an app for the simulator
```

To try it without a real vault, run a throwaway one. It prints what the join form
asks for, shows the pretend device's to-dos, and makes one of each line you type:

```sh
(cd src-tauri && cargo run --example test-vault -- /tmp/test-vault)
```

That server speaks plain http, which the app refuses. Only a debug build started
with `IDEALOS_TODO_ALLOW_HTTP=1` allows it; in the simulator, that's
`SIMCTL_CHILD_IDEALOS_TODO_ALLOW_HTTP=1 xcrun simctl launch booted org.idealos.todo`.
Never set it in a debug build on your own Mac: that build shares the installed
app's database and Keychain item.
