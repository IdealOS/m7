# The Moxon Companion app

A plan. The Mac To-Do app (`clients/todo-mac`) becomes a companion to the device:
its to-dos and notes, what's in its database, a way to hand it files, and the
Mac's mouse and keyboard. It lands as five pull requests, in this order.

The Mac comes first. The iPhone build of the same app (PR 1210) has to-dos,
notes, the library and sending files, and can leave the vault (#1310).

Reading the Mac's iMessages on the device has a plan of its own:
[imessage-relay-plan.md](imessage-relay-plan.md).

## 1. Notes merge between devices

Done in the pull request that adds this plan.

- A note is a `TextDocument`, which the Editor already edits as collaborative
  text. Its title and body are now text from the moment it's made (`x-text` in
  the schema), and older notes are converted as they start to sync. Before, two
  devices' first edits to a note would each have made a separate text, and one
  would have been lost.
- To-dos' titles and notes merge the same way, also for to-dos that are on several
  devices already. What syncs into a field while it's being typed in on the Mac is
  kept when the field is saved.
- Setting a whole field edits the text rather than replacing it.
- Undo keeps later edits to the same text, which arrive at any time once it syncs.
- A note with a picture syncs before the picture does.
- A device that starts to sync a type gets what was sent before.
- Settings has a switch for notes beside the one for to-dos.

## 2. The Companion app, with Tasks and Notes

- The app is renamed. Its identifier (`org.idealos.todo`), database file and
  Keychain item stay as they are, so nobody joins the vault again.
- A sidebar section for notes: a list, search, and an editor for the title and
  body. Typing goes to `db::Store::splice`, so the CRDT resolves conflicts.
- Changes that sync in while a note is open keep the caret where it was.
- A note is styled as Markdown while it's typed, as in the Editor, unless its format is
  something else. New notes are Markdown on both. Here the whole of a Markdown note is
  monospaced; the Editor has a choice of font.
- A Markdown note also has a preview, drawn from the parser that styles it, with links that
  open. Web pictures in it are only linked to, so reading a note tells nobody.
- A note's lists of what it links to and shows follow its body wherever it's edited: the
  database keeps them (`crates/db/src/body_refs.rs`), not the Editor.
- Notes have tags, with a filter for the list. Tags changed on two devices at once
  are all kept (`docs/sync-protocol.md`).
- A note can be in a project, as a to-do can: its `project` links to it. The project's
  page has its notes below its to-dos, and makes new ones there. A project that isn't
  here (to-dos sync apart from notes) reads as none, and the link stays.
- The device has the same notes in its Notes app (`apps/notes`), laid out as here, with a
  preview (the Editor's), the archive, the deleted notes to put back and a list that can
  be hidden. Its preview shows no tables, and code in it isn't coloured. Both take
  what a note is, and how the list reads and is searched, from `apps/notes/src/notes.ts`.
- `Core` re-reads the vault from the start when it syncs a new type, as backupd
  does (`offsite::sync::cursor_for`).

### Widgets on the iPhone

- For the Home Screen (small, medium, large) and the Lock Screen (a count, a line, a short
  list). Each shows Today, Inbox or Anytime. A tap opens the list, or the to-do that was
  tapped.
- They're a program of their own, in Swift (`src-tauri/gen/apple/Widgets`). They read neither
  the database nor the vault's keys. The app leaves them only what they show: counts, and a
  few titles, projects and deadlines for a week of days, so Today is right past midnight
  (`src/widget.ts`).
- That's kept in the Keychain, in a group the app shares with them, not synced and not in
  backups. The app's own group must come first in its entitlements: the vault's keys go there.
- They change when the app runs. A to-do changed on another device shows in them once the
  iPhone's app has been opened and has synced.
- Leaving the vault empties them.

## 3. Database

- The Mac syncs the records of `Document`, `Image`, `Album`, `Track`, `Video`,
  `Sound` and the like: titles, dates, sizes, tags. Mail stays out.
- A browser for them by type, with full-text search and queries (`Store::sql`
  is read-only and time limited).
- A file is fetched when it's opened (#151) and kept in a cache of bounded size.
  The vault has every blob already, from offsite backup. Devices tell each other
  where in it each file is (`docs/sync-protocol.md`), so none is uploaded twice.
- A device that lacks a blob still backs its document up and restores it.
- Measured on a Mac with the server on the same machine, for 3,000 made-up documents
  with 12 KB thumbnails: a first sync takes 3 to 5 seconds. The documents use 1.7 MB of
  the vault, and 39 MB with the thumbnails, which offsite backup sends anyway.
- Text inside PDFs (`DocumentText`) isn't synced, so search finds only their details.

### Feeds

- `Feed` and `FeedItem` documents sync too, with a switch of their own in Settings, so the
  Companion lists the device's news feeds and shows their articles.
- Only the device fetches feeds. A feed subscribed to on the Mac syncs there, and feedd sees it
  as it sees one made in the Feeds app. Read and starred go both ways.
- The first sync after the switch goes on sends every article the device keeps: up to 500 for
  each feed.
- Pictures stay on the device, as cached blobs do. The Companion links to them instead.
- Two devices that both run feedd and sync feeds would each fetch them all. An item both find
  at the same moment is then there twice.

## 4. Quick file transfer

- Drop a file on the window or the Dock icon. It goes in the Mac's database as a
  blob with a `SentFile` document, and syncs to the device, whose Settings › Backup has a
  switch for taking files in.
- The device imports it and deletes the `SentFile`, so the app can show what's on its
  way, what arrived, and why a file was refused.
- The kinds of file and their documents are importd's, so a PDF arrives as the
  same `Document` it would from a USB drive. What needs the device to work out (a
  PDF's text, a thumbnail) is done there when it arrives.

## 5. Mouse and keyboard sharing

- Mac to device. Past a chosen screen edge, the Mac's pointer moves to the
  device's screen, and its keys go there too. Moving back returns it.
- Straight over the home network, not through the server: a mouse needs
  milliseconds.
- On the device, a new service listens only while sharing is on in Settings. It
  accepts paired computers only, over an encrypted connection.
- The compositor's `inspect_input` is for tools, and is off by default. Sharing
  needs an input path of its own that a paired computer can use, that shows in
  the top bar while it's active, and that can't answer permission prompts.
  *Built:* `control_start` and `control_input`, for the `computers` service alone.
  While a computer is in control the top bar says "Controlled", and pressing that
  ends it. Keys and buttons it held are let go however it ends. `computersd` listens
  (`docs/api.md`). There's no separate pairing: computers of the same vault know each
  other by a key derived from the vault's, and the user allows each one in Settings,
  under Mouse.
- On the Mac, reading the mouse and keyboard needs the Accessibility permission.
  *Built:* `clients/todo-mac/src-tauri/src/control`, with a Devices section in the
  window. It's off at first. `machine.rs` decides where the mouse and keyboard go, and
  is tested without either. `mac.rs` is the event tap, there only while connected.
- The pointer leaves when it's pushed 12 points past the chosen edge, unless a button is
  held or another display is there. It comes back when it's pushed past the device's
  edge, and also when control ends there, the connection is lost, the device says nothing
  for 2.5 seconds, macOS turns the tap off, another app keeps the keyboard to itself
  (password fields do, and the keys would go to them), the app quits, or on
  Control-Option-Command-Escape, which is neither swallowed nor sent.
- A strip marks the way: on the Mac, along the stretches of the chosen edge that lead to
  the device, faint while the pointer may go there and bright while it's gone, over
  full-screen apps too; on the device, along the edge that leads back, while the Mac's
  pointer is there. The pointer is only ever on one of them. The Mac's is hidden while
  the device has it, and the device's once the Mac has it back, until the device's own
  mouse moves.
- Keys: each modifier stays what it is. Command is the device's Command (`logo`), which
  is `Mod` there unless the user chose PC-style keys, and Option and Control are its Alt
  and Ctrl. So Command-C copies in both places, and Command-Tab and Command-Space go to
  the device. Letters and signs are sent as the Mac's keyboard layout types them, accents
  included; in a shortcut, as the key alone. Function and media keys, input methods,
  the middle button and trackpad gestures aren't sent.
- The Mac asks for control as it connects, to learn whether it's allowed, and gives it
  straight back. The device's top bar says "Controlled" for that moment.

## 6. The Mac's messages

iMessage and SMS conversations the user chooses, to read on the device (#1335).

- macOS keeps them in `~/Library/Messages/chat.db`, and lets an app read it only with Full
  Disk Access. Nothing is written there, and System Integrity Protection stays on.
  *Built:* `clients/todo-mac/src-tauri/src/messages` reads the list of conversations and the
  recent messages of the chosen ones, with their reactions, edits and what was unsent.
  In Messages in the sidebar the user turns it on, and picks the conversations (up to 100),
  or shares them all.
  While it's off, the database isn't opened. The choice is kept in `messages.json` beside
  the app's own database.
- Apple doesn't document that database. What isn't understood is shown as such, and
  columns that only some versions of macOS have are asked for only where they are.
- What looks like a one-time login code is left out. That there was one is said.
- Messages has only numbers and addresses. The names come from Contacts, through Apple's
  framework (`messages/address_book.rs`), so that it's a permission of its own: the app has
  Full Disk Access by then, but doesn't read Contacts' files with it. macOS asks only when
  the user presses "Show names from Contacts…" with messages on. If they refuse, all works
  as before, with numbers.
  - *What's read:* everyone's name (or organization), phone numbers, email addresses and
    small picture, to look up who a number is. Nothing else, and nothing is written there.
  - *What's sent:* the names of people in shared conversations, with those conversations, and
    their photos, made at most 96 pixels wide and high, to a device that takes them.
  - *What's kept on the Mac:* nothing. It's in memory while messages are on, and isn't logged.
  - Numbers are compared as they're dialled from abroad, with the country Contacts assumes
    for those written without a code (`messages/contacts.rs`). Short codes must be the same.
    If several contacts have a number, the first by name is shown.
  - A change in Contacts arrives by itself. Only the conversations are sent again for it,
    not their messages.
- "Share all conversations" shares those with a message in the last 30 days, and new ones as
  they come. It's worked out again whenever something changes, so one that goes quiet for 30
  days is taken off the device, and comes back with its next message. The user can leave some
  out. Turned off, it's the ones picked one by one again. The device keeps 100, so of more
  it's the newest, and the section says so.
- To find what's new, the recent messages are read again and compared with what was
  passed on, so edits and deletions are found too. In a made-up database of 325,000
  messages that takes less than 0.1 seconds for two conversations, and 0.05 for 100 with
  20,000 recent messages between them.
- A long first send starts with the newest conversations. New messages and what the user
  switches off don't wait for its end.
- They go straight to the device over the home network (`messages/link.rs`, and
  `crates/computer-link/src/messages.rs` for what's said), never through the vault, and stay
  out of backups. The user picks the device, and allows the Mac's messages on it.
- The app looks for changes twice a second, and keeps fingerprints of what each device was
  passed, so a device that was away gets only what it lacks. One that starts afresh gets
  everything again.
- What's no longer shared is taken back. If the device is away then, that's done when it's
  next on the network, and the section says so until it is.

## Not covered

- Tags and other lists are still replaced whole.
