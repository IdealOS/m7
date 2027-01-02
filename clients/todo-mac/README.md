# Moxon Companion

The to-dos, notes, photos, PDFs, music and videos of a Moxon device, on a Mac,
synced through the vault's backup server. `docs/companion-app.md` has what comes next, and
`docs/todo-sync-proposal.md` how sync came about. A Tauri app: the window is
React, and the Rust side is Moxon's own code.

It used to be Ideal OS Companion, and before that IdealOS To-Do. It keeps their
identifier (`org.idealos.todo`), database and Keychain item, so it's still joined to
the vault. On a Mac it installs beside the old app rather than over it: quit and
delete `Ideal OS Companion.app` or `IdealOS To-Do.app`, so the two never use the
database at once.

- **The database** is `db::Store` (SQLite and Loro), the code the device runs,
  in `~/Library/Application Support/org.idealos.todo/todo.db`.
- **Sync** is backupd's round (`offsite::sync::sync_once`): this Mac is one more
  device in the vault. It syncs `Todo`, `Project`, `Area`, `TextDocument`
  (note), `SentFile` and the library's documents every minute, and two seconds after a change
  made here.
  `sync.json`, beside the database, has how far through the vault it is and the
  types it was syncing: when one is added, it reads the vault again from the start.
- **Joining** takes the backup server's address, an invite from the server's
  owner (`backup-server invite VAULT --name mac`) and the recovery code the
  device showed when it set up off-site backup. The vault's keys go in the login
  Keychain (`org.idealos.todo`).
- **The rules** for filing a to-do (Inbox, Today, Upcoming, …) are the Moxon
  Todo app's own, `apps/todo/src/todo.ts`, imported from the repo.
- **Notes** are the Editor's documents. Typing goes to the database as small
  splices (`src/noteStore.ts`), so edits made on two devices merge. Each says what
  text it was made to, and the core refuses it if sync has changed that text; the
  window then merges the two (`src/merge.ts`) and works it out again. The caret
  stays by the text it was next to. They need the device's Sync notes switch on
  (Settings). Files the Editor opened from a server are left out: the device writes an
  edit to one back to the server.
- **A note's text** is a CodeMirror editor (`src/NoteBody.tsx`). Markdown and code are
  monospaced, and styled as they're typed, as the Editor styles them
  (`src/noteStyle.ts`). A change that syncs in isn't part of its undo history, so undo
  takes back only what was typed here.
- **Preview**, the eye beside a Markdown note's format, shows it as it reads
  (`src/NotePreview.tsx`), from the same parser the editor's colours come from. It makes
  elements, never HTML from the note's text. Links open in the browser or Mail, and only web
  and email ones (`src-tauri/src/link.rs`); one to another note shows that note. Pictures
  kept with the note are shown, and those on the web only linked to.
- **Tags** are changed from what the note has in the database at that moment
  (`src/noteStore.ts`), and the database merges tags changed on two devices. A tag added
  on both is there twice, so it's shown once (`apps/editor/src/tags.ts`).
- **The library** is the device's `Document` (PDF), `Image`, `Album`, `Video`, `Sound`,
  `Track` and `Playlist` documents, to look at but not change. Sync brings them without
  their files, and `files.db` keeps where the vault has each. A file is downloaded when
  it's asked for, into `~/Library/Caches/org.idealos.todo/library`: up to 2 GB, the least
  recently used going first (`src-tauri/src/cache.rs`). Pictures reach the window through
  the `library:` scheme, which serves only pictures, by hash. A file opens in its Mac app
  as a read-only copy, and only if its bytes are a kind the app knows (`media.rs`).
- **Feeds** are the device's, once Sync feeds is on in its Settings (`src-tauri/src/feeds.rs`).
  Its feedd fetches them, and this app only reads what's in the database: a `Feed` made here
  subscribes, and one deleted unsubscribes. Items are marked read and starred, and nothing
  else of them is changed. An article is the simple HTML tree feedd kept (`src/article.ts`),
  drawn as elements of the app's own. Its web pictures are only linked to: the device's copies
  of them don't sync, and loading them here would tell their site who's reading.
- **Columns** sort the library's lists. The order a list starts in comes from the database, a
  page at a time. Any other is by the words the window shows, so the window loads the whole
  list and sorts it (`src/library.ts`).
- **The window** remembers which side panels are collapsed, how wide a to-do's was made, and the size of its text:
  Command-Plus, Command-Minus and Command-0 (`src/stored.ts`). They're this Mac's own, and
  don't sync. Sizes in `styles.css` that should follow the text are multiplied by
  `--text-scale`; an iPhone's keep to its own.
- **The sidebar** hides and comes back with the button at its top, or Control-Command-S.
- **The menus** are Tauri's usual ones with the window's own commands added
  (`src-tauri/src/menu.rs`). Picking one presses its keys in the window (`src/commands.ts`).
- **Command-N** makes a note in Notes, and goes to the field for a new to-do elsewhere. In a
  search for a tag, the new to-do gets the tag and goes to the Inbox.
- **Searching to-dos** goes through all of them, by words, a tag or both. A to-do's tags are
  picked from those in use, or typed.
- **Tab** in a note's text indents: a list's item or the selected lines by a level, and
  elsewhere at the caret. After Escape it goes to the next control. Shift-Command-U checks
  and unchecks boxes. Return in a Markdown list starts its next item, and in an empty one ends it.
- **Queries** are SQL over views of the documents (`crates/db/src/sql.rs`), and can read
  nothing else. They stop after five seconds.
- **Devices** lends this Mac's mouse and keyboard to a device of the same vault, straight
  over the home network (`src-tauri/src/control`, `docs/companion-app.md` section 5). What
  was chosen is in `control.json`, and the key this Mac is known by is in the Keychain, as
  the account `computer`. macOS asks for the Accessibility permission, and in the bundled
  app for the local network.
- **Sending files** (`src-tauri/src/send.rs`): one dropped on the window or the Dock icon,
  or picked, is copied to `outbox/` beside the database, and a `SentFile` document says
  it's on its way. It goes to the backup server like any synced file; the device imports
  it and deletes the document, or says in it why it couldn't. Only the Rust side sees where
  files are: the window can't name one to send. The device takes them in with
  Import files sent from my other computers on (Settings › Backup).
- **Leaving the vault** (`Core::leave`, on the iPhone under Lists) sends what's only here, has
  the backup server revoke this device's key, then deletes the database, the files and the
  Keychain item. A file called `leaving` marks it as begun, so the next start finishes it if
  it's cut short. The server needs `POST /v1/leave`; without it, or offline, the app offers to
  leave anyway. A Mac has no way to yet: its shared input and messages would have to end too.
- **Completed to-dos** stay ticked in their lists until the day ends, then move
  to the Logbook. That's one of the shared rules.

## Building

It builds on its own, outside the repo's Cargo workspace and pnpm workspace, so
Tauri and WebKit stay out of Moxon's builds.

```sh
npm install
npm run tauri build     # src-tauri/target/release/bundle/macos/Moxon Companion.app
npm run tauri dev       # the app, reloading the window as it changes
npm run dev             # the window alone in a browser, with samples in memory
```

## Checks

```sh
npm run typecheck && npm run lint && npm test
(cd src-tauri && cargo test && cargo clippy --all-targets -- -D warnings)
```

`src-tauri/tests/sync.rs` runs a real backup server: a device sets up a vault,
this app's core joins it with the recovery code, and to-dos and notes go both ways.
`tests/library.rs` does the same for the library and its files, and `tests/send.rs` for
files sent to the device. To time the first sync
of 3,000 documents:

```sh
(cd src-tauri && cargo test --release --test library first_sync -- --ignored --nocapture)
```

The Rust crate stays on Tauri 2.12 (the newest for the repo's Rust 1.90), so the
npm packages are pinned to 2.12 to match.

## On an iPhone (an experiment)

The iPhone build has to-dos, notes, the library and sending files. Files to send are
picked with iOS's photo and document pickers (`src-tauri/src/pick.rs`), or shared from
another app that offers to open them in this one (`CFBundleDocumentTypes` in
`project.yml`). They upload only while the app is open. A library file opens in iOS's own preview, over the app, which
can share it (`src-tauri/src/preview.rs`). It keeps up to 1 GB of files. Lending the mouse
and keyboard, and reading Messages, stay on the Mac. It syncs through the backup server
like the Mac's, so it works away from home too.

The same app builds for iOS from `src-tauri/gen/apple`, an Xcode project made by
`tauri ios init` (change `project.yml`, not the `.xcodeproj` it generates). It
needs Xcode with an iOS simulator, and `rustup target add aarch64-apple-ios-sim`
(`aarch64-apple-ios` for a real iPhone).

A window under 640 pixels wide, narrower than the Mac's can be, or a phone on its side, gets the phone's
layout: one screen at a time, the lists, a list, or what's picked from it. `npm run dev` shows it
in a narrow browser window. A swipe to the right goes back a screen (`src/swipeBack.ts`): from
the left edge always, and from elsewhere unless what's under the finger has its own use for it.

```sh
npm run tauri ios build -- --debug --target aarch64-sim   # an app for the simulator
```

Tauri wants a simulator of the same version as Xcode's iOS SDK, and otherwise stops with
"Xcode Simulator SDK … is not installed". `./build-ios-sim` builds without it, for the
simulators you have.

To try it without a real vault, run a throwaway one. It prints what the join form
asks for, shows the pretend device's to-dos and notes, and makes a to-do of each line
you type (a line starting with `note ` goes at the top of its note instead). It has a
few made-up photos, a PDF and a sound too, and a pretend device to lend the mouse and
keyboard to, which says what it's given:

```sh
(cd src-tauri && cargo run --example test-vault -- /tmp/test-vault)
```

That server speaks plain http, which the app refuses. Only a debug build started
with `MOXON_TODO_ALLOW_HTTP=1` allows it; in the simulator, that's
`SIMCTL_CHILD_MOXON_TODO_ALLOW_HTTP=1 xcrun simctl launch booted org.idealos.todo`.
On your own Mac, also set `MOXON_TODO_DIR` to a throwaway folder: without it, a debug
build shares the installed app's database and Keychain item. With it, the database
goes there and the vault's keys stay in memory, so it asks to join each time.

```sh
MOXON_TODO_DIR=/tmp/test-app MOXON_TODO_ALLOW_HTTP=1 npm run tauri dev
```
