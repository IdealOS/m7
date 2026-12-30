# Database-Centric Desktop OS — Implementation Plan

Snapshot of the living doc as of 2026-11-20. The live, commentable version is at
<https://claude.ai/artifact/2AoVkkrF4cbFsHAEHQXKxe>.

This plan turns the [feature list](feature-list.md) into milestones M0–M14, from first boot to a daily-driver system.

## Approach

Build the bus and database first, and make every service run natively on macOS before it runs on the device. Only the display and input backends are Linux-only.

- **Hosted mode.** The compositor has two backends: `winit` (a window on macOS, using wgpu on Metal) and `kms` (DRM/KMS plus libinput on Linux). The bus, database, app host and most services are portable Rust and run on macOS directly. The usual dev loop is edit, `cargo run`, and see it in a Mac window in seconds. QEMU and the Pi are for integration testing.
- **Thin vertical slices.** Each milestone ends with something that runs end to end, even if crude. M4 already puts a TypeScript app in a window that reads the database.
- **Interfaces before implementations.** The bus envelope, scene-graph ops, query filter and permission rule formats are defined early in a `protocol` crate, with JSON Schema and generated TypeScript types, so Rust and TypeScript stay in sync.
- **Permissions from day one, enforced later.** Every bus message passes through a permission hook from M2. It allows everything until M6, so no code assumes unchecked access.
- **Snapshots early.** Basic database snapshots ship with the database in M3, using SQLite's online backup API. Full backup and restore UI comes in M8.
- **Assumed choices.** This plan follows the recommendations in the feature list's open questions: Buildroot, Loro, NetworkManager, network namespaces, and a separate secrets service.

## Milestone map

Arrows point from a milestone to the milestones that need it.

```
Phase 0 · Bring-up
   M0 First boot ───────────────────────────────► M1 Pixels
        │                                            │
Phase 1 · Core OS                                    │
        ▼                                            │
   M2 Message bus ──► M3 Database v1                 │
                           │                         │
                           ▼                         │
                      M4 App runtime ◄───────────────┘
                           ▼
                      M5 Widgets and WM
                           ▼
                      M6 Permissions
                           ▼
                      M7 First apps
Phase 2 · Daily driver     ▼
                      M8 Backup and restore
                           │
     ┌──────────┬──────────┼──────────┬──────────┬──────────┐
     ▼          ▼          ▼          ▼          ▼          ▼
  M9 Editor  M10 Email  M11 Music  M12 Chat  M13 Browser  M14 DB shell
                ▲                                │
                └──── full HTML email waits ─────┘
```

M1 and M2 can be built in parallel after M0. Phase 1 is a single chain because each milestone needs the one before it. Phase 2 fans out after M8.

## Repository layout

One repo: a Cargo workspace for everything in Rust (but browser-host and Servo's spike, which build on their own), a pnpm workspace for the TypeScript SDK and apps, and a Buildroot external tree for the image. The layout as it is now; planned crates are marked.

```
idealos/
├── Cargo.toml              # Rust workspace
├── package.json            # pnpm workspace for sdk/ and apps/
├── crates/
│   ├── protocol/           # message types, scene ops, query filter, grants; JSON Schema + TS codegen
│   ├── bus-client/         # client library used by every service and the app host
│   ├── busd/               # broker: routing, pub/sub, peer identity, permission checks
│   ├── protocol-schema/    # exports the protocol as JSON Schema (make protocol)
│   ├── db/                 # storage engine: SQLite, Loro, query compiler, blobs, history
│   ├── dbd/                # database service on the bus
│   ├── permd/              # grants store, prompts, audit log
│   ├── secretsd/           # encrypted secrets store
│   ├── compositor/         # scene graph, widgets, layout, text, renderer, window manager
│   │   └── backend/        # hosted (winit) and kms (DRM/KMS + libinput)
│   ├── app-host/           # QuickJS runtime, one process per app
│   ├── session/            # starts and restarts services; launches apps in sandboxes
│   ├── sandbox/            # the app and reader sandboxes: user, netns, Landlock, seccomp, limits
│   ├── netd/               # NetworkManager bridge
│   ├── sysmond/            # CPU, memory, GPU, disk, network and processes from /proc and /sys
│   ├── ptyd/               # PTYs and terminal grids for the terminal app
│   ├── audiod/             # music playback through ALSA, its own mixing; the queue
│   ├── maild/              # Gmail API sync (planned, M10)
│   ├── chatd-dummy/        # pretend chat service, made-up friends (M12)
│   ├── importd/            # file importers (and import-reader, the sandboxed decoder)
│   ├── backupd/            # backups to a USB drive, and restoring them
│   ├── browser-host/       # Servo with no window, drawing pages into surfaces (own workspace)
│   └── osctl/              # CLI: bus tracing, db queries, app install
├── sdk/                    # @idealos/sdk: bus, db, signals, widgets, permissions
├── spikes/                 # kms-probe, db-bench, js-bench, servo-offscreen, pdf-bench, share-probe (Spikes A–E, H, I)
├── apps/                   # counter, notes, gallery, settings, browser (Documents), terminal,
│                           #   editor, files, styles, music, web, monitor, mail, chat
├── schemas/                # system schemas: Contact, Email, Message, Track, ...
├── image/                  # Buildroot external tree
│   ├── configs/            # qemu_aarch64, rpi3 and rpi4 defconfigs (and the shared toolchain's)
│   ├── board/              # partition layouts, overlays, post-build (installs browser-host)
│   └── package/            # idealos-userspace: the workspace and the app bundles
├── tools/                  # build-image, build-device-bins, build-browser-host, run-qemu,
│                           #   flash-sd, deploy-to-pi, the smoke tests
└── docs/
```

## Development environment

Most work happens on the Mac in hosted mode. An aarch64 Linux build VM produces images and device binaries, QEMU checks Linux-only paths, and the Pi checks performance.

- **Build VM.** Buildroot does not run on macOS, so use an aarch64 Linux VM (Lima or OrbStack) as the build box. It is the same architecture as the Pi, so Rust builds there are native, not cross-compiled.
- **Dev image vs release image.** Both share one Buildroot config. The dev image adds SSH, a writable `/opt/idealos` overlay for pushing new binaries, and debug symbols. The release image is read-only with A/B slots.
- **QEMU.** `tools/run-qemu` starts `qemu-system-aarch64 -M virt -accel hvf` with `virtio-gpu-pci`, a Cocoa display, virtio disk and network, and an SSH port forward. Lavapipe is the default GPU path; a UTM profile adds the virgl GLES path.
- **Pi 4.** `tools/flash-sd` writes the image. `tools/deploy-to-pi` copies new binaries over SSH into the dev overlay and restarts the affected service through `osctl`.
- **Apps.** `osctl app install --watch apps/mail` bundles the app with esbuild, stores it as an app document, and restarts it on every save. This works in hosted mode, QEMU and on the Pi.

| Change | Run it on | How |
| --- | --- | --- |
| Bus, database, permission logic | Mac | `cargo test`, `cargo run` |
| Compositor rendering, widgets, layout | Mac | hosted `winit` backend |
| TypeScript apps and SDK | Mac | `osctl app install --watch` |
| KMS, libinput, sandboxing, NetworkManager | QEMU | dev image plus SSH deploy |
| GPU performance, memory, audio, Wi-Fi | Pi 4 | dev image plus SSH deploy |

## Key interfaces

These are first drafts. Each one lives in the `protocol` crate as Rust types, with JSON Schema and TypeScript types generated from them.

### Bus envelope

Frames are length-prefixed JSON (a 4-byte big-endian length, then UTF-8 JSON) over a Unix socket. The broker stamps `from` on every message; a client-supplied `from` is dropped.

```json
{"id": 42, "kind": "request", "to": "db", "method": "query", "params": {"type": "Email", "where": {"read": false}}}
{"id": 42, "kind": "response", "ok": true, "result": {"docs": []}}
{"id": 43, "kind": "response", "ok": false, "error": {"code": "permission_denied", "message": "read Email not granted"}}
{"id": 44, "kind": "request", "to": "db", "method": "watch", "stream": true, "params": {"type": "Email", "where": {"read": false}}}
{"id": 44, "kind": "stream", "data": {"kind": "diff", "added": [], "changed": [], "removed": []}}
{"kind": "subscribe", "id": 45, "topic": "ui.theme"}
{"kind": "publish", "topic": "ui.theme", "from": {"service": "settings"}, "data": {"dark": true}}
```

### Scene-graph ops

An app sends a batch of ops per transaction. Node IDs are allocated by the app, per connection. Node 1 is the window's root.

```json
{"id": 50, "kind": "request", "to": "compositor", "method": "commit", "params": {"window": 1, "ops": [
  {"op": "create", "id": 10, "type": "vstack", "props": {"gap": 8, "padding": 12}},
  {"op": "create", "id": 11, "type": "label", "props": {"text": "Inbox (3)", "style": "title"}},
  {"op": "create", "id": 12, "type": "button", "props": {"label": "Compose"}},
  {"op": "insert", "parent": 1, "child": 10, "index": 0},
  {"op": "insert", "parent": 10, "child": 11, "index": 0},
  {"op": "insert", "parent": 10, "child": 12, "index": 1},
  {"op": "listen", "id": 12, "events": ["click"]}
]}}
```

A later update is a single op: `{"op": "set", "id": 11, "props": {"text": "Inbox (4)"}}`. Events come back as `{"kind": "publish", "topic": "ui.event", "data": {"window": 1, "id": 12, "event": "click"}}`. A text widget can bind straight to a document field with `"props": {"bind": {"doc": "<doc id>", "path": "body"}}`, so typing goes from the compositor to the database without passing through the app.

### Database queries

The query filter is JSON with Mongo-style operators, compiled to SQL over the JSON copies of documents. `$link` follows links between documents.

```ts
const unread = db.live({
  type: "Email",
  where: { read: false, labels: { $contains: "INBOX" } },
  orderBy: [["date", "desc"]],
  limit: 50,
});

const fromFamily = db.query({
  type: "Email",
  where: { from: { $link: { type: "Contact", where: { tags: { $contains: "family" } } } } },
});

const hits = db.search("quarterly report", { type: "Email" });
```

### Permission grants

A grant names an app, the access it has, and a filter in the same query language. Capabilities such as network access are grants too.

```json
{"app": "org.idealos.mail", "access": ["read", "write"], "type": "Email", "filter": {}}
{"app": "com.example.frame", "access": ["read"], "type": "Image", "filter": {"album": "Family"}}
{"app": "org.idealos.browser", "capability": "network"}
```

### An app

```ts
import { app, db, ui, permissions } from "@idealos/sdk";

export default app(async () => {
  await permissions.request([{ access: ["read"], type: "Email" }]);
  const unread = db.live({ type: "Email", where: { read: false }, orderBy: [["date", "desc"]] });

  return ui.window({ title: "Inbox" },
    ui.vstack({ gap: 8 },
      ui.label(() => `Unread: ${unread().length}`),
      ui.list({ items: unread, row: (email) => ui.label(() => email().subject) }),
    ),
  );
});
```

## Phase 0: Bring-up

### M0: Toolchain and first boot

Goal: the same Buildroot config boots to a shell in QEMU and on the Pi 4, and Rust binaries deploy to both.

- [ ] Monorepo skeleton: Cargo workspace, pnpm workspace, CI running `cargo fmt`, `clippy`, `cargo test` and `tsc`.
- [ ] Script that sets up the aarch64 build VM (Lima or OrbStack).
- [ ] Buildroot external tree with `qemu_aarch64` and `rpi4` defconfigs.
- [ ] Kernel config: `virtio_gpu`, `vc4` and `v3d`, network namespaces, seccomp, Landlock.
- [ ] Partition layout: boot, root A, root B, data. Root is read-only; data is ext4.
- [ ] Packages: Mesa (lavapipe, V3DV, virgl), libdrm, libinput, libxkbcommon, PipeWire, NetworkManager, RAUC.
- [ ] BusyBox init starts `session`, a stub for now that opens a serial shell.
- [ ] Dev image extras: SSH, writable `/opt/idealos` overlay, debug symbols.
- [ ] `tools/run-qemu`, `tools/flash-sd`, `tools/deploy-to-pi`.

**Done when:** `make qemu` boots the dev image to a shell on the Mac, the Pi 4 boots from SD card, and a Rust binary deployed over SSH runs on both.

### M1: Pixels

Goal: the compositor draws a scene graph through wgpu on all three targets: hosted macOS, QEMU and the Pi.

- [ ] **Spike:** wgpu to KMS. Try dmabuf export plus KMS framebuffer import on V3DV and virgl, and the dumb-buffer copy on lavapipe. Record which path each target uses.
- [ ] **Spike:** wgpu on lavapipe and on virgl GLES inside QEMU.
- [ ] `compositor` crate with a `Backend` trait and two backends: `winit` (hosted) and `kms` (page-flip driven frame loop).
- [ ] Input: libinput for keyboard and pointer, xkbcommon for keymaps, a hardware cursor plane.
- [ ] Scene graph v0: node tree with rects (fill, border, corner radius), images and text, plus transforms and clipping.
- [ ] Renderer: batched quad pipeline, SDF rounded rects, glyph and image atlases.
- [ ] Text: cosmic-text for shaping and font fallback, with bundled UI and fallback fonts.
- [ ] Damage tracking so only changed regions are redrawn.
- [ ] Debug overlay showing frame time and damage regions.

**Done when:** a demo scene equal to about 20 windows of rects, images and text runs on the Pi 4 at 1080p and 60 fps, or the gap is measured and written down. The same code runs hosted and in QEMU.

## Phase 1: Core OS

### M2: Message bus

Goal: services and apps exchange requests and pub/sub messages through `busd`, with trusted identities.

- [ ] `protocol` crate: envelope, error codes, serde types; JSON Schema export and generated TypeScript types.
- [ ] `busd` on tokio: a Unix socket, length-prefixed frames, and a maximum frame size.
- [ ] Identity by construction: `session` creates a socket pair per app and hands the app its end, so identity comes from the connection, not from PIDs. Peer credentials are a second check.
- [ ] Service names (`db`, `compositor`, ...) can only be claimed by connections that `session` marks as system services.
- [ ] Request routing with ID correlation, timeouts and cancellation.
- [ ] Pub/sub topics with prefix wildcards; bounded queues per connection; slow consumers are dropped.
- [ ] File descriptor passing (`SCM_RIGHTS`), so blobs and GPU buffers travel as memfds and dmabufs rather than JSON.
- [ ] Permission hook trait in the routing path; allows everything until M6.
- [ ] `bus-client` crate with an async Rust client and typed helpers.
- [ ] `osctl bus tap`: live trace of messages.
- [ ] Benchmark round-trip latency and throughput on the Pi.

**Done when:** two services talk over `busd` on all three targets, `osctl bus tap` shows the traffic, and latency on the Pi is measured.

### M3: Database v1

Goal: a working document store with queries, live updates, full-text search, links, blobs, history, undo and snapshots.

- [ ] SQLite schema (rusqlite, WAL mode): `documents`, `doc_state` (Loro snapshot), `doc_json` (current JSON), `changes`, `change_sets`, `links`, `blobs`, and an FTS5 table.
- [ ] Document IDs are UUIDv7, so they sort by creation time.
- [ ] Write path: apply changes to the Loro doc, then update the JSON copy, links and FTS index in the same SQLite transaction.
- [ ] Query compiler from the filter JSON to SQL with `json_extract`, plus expression indexes on common fields of system schemas.
- [ ] Live queries: a registry of streamed `watch` requests; each batch of commits re-runs the queries for the affected types and streams the diff (added, changed, removed) back on the request.
- [ ] Blob store: files named by SHA-256 under `/data/db/blobs` (beside the database, so backups take both), uploaded and read through passed file descriptors, with reference counts.
- [ ] System schemas in `schemas/` as JSON Schema; writes are validated, and unknown fields are allowed.
- [ ] History API: list versions, read a document at a version, diff two versions.
- [ ] Change sets and global undo: undo writes a new change that reverts a change set, so the undo itself stays in history.
- [ ] Snapshots: daily copies of the database (`VACUUM INTO`, off the store's thread), kept by age and within a share of the disk (`dbd/src/snapshotter.rs`). **Replaced in December 2026 by restore points** (`crates/db/src/points.rs`), which hold documents without mail. Blobs are immutable, so a snapshot only needs the database file. Each is a whole copy, so a database grown big with mail (1.2 GB on the Pi) costs that much per snapshot; copies that share unchanged pages, or leaving re-fetchable mail out, would cost far less.
- [ ] `osctl db`: put, get, query, search, link, history, undo, snapshot.
- [ ] Benchmark on the Pi: insert and query 10,000 email-sized documents.

**Done when:** `osctl` can create, query, search, link and undo documents; a live query subscriber gets diffs; snapshots restore; Pi benchmark numbers are recorded.

### M4: App runtime

Goal: a TypeScript app runs in its own process and shows a live database query in a window.

- [ ] `app-host` with rquickjs: ES modules, timers, and an event loop that includes the bus socket.
- [ ] `@idealos/sdk`: bus client, database API (`query`, `live`, `search`, `put`), permissions, UI.
- [ ] Signals library: `signal`, `effect`, `memo` in the SolidJS style. UI functions create nodes once, and effects emit `set` ops. Ops are batched into one commit per microtask.
- [ ] Packaging: esbuild bundles an app; the bundle is a blob and the app is an `App` document holding its manifest. (Built: `tools/build-app.ts`, with esbuild run through npx.)
- [ ] `session` starts one `app-host` per app with that app's bus connection.
- [ ] Compositor: window creation, ownership by connection, and a commit handler for the basic node types (stacks, label, button).
- [ ] `osctl app install --watch` for hot reload.
- [ ] Measure memory per app process on the Pi.

**Done when:** a counter app and an app showing a live list of notes run in windows, both hosted and on the Pi.

### M5: Widgets and window manager

Goal: a full widget set and a usable desktop with windows and workspaces.

- [ ] Layout with taffy (flexbox and grid).
- [ ] Widgets: label, button, text field, multiline text (cosmic-text editor), checkbox, toggle, slider, select, virtual list, scroll view with kinetic scrolling, image, split view, toolbar, menu, dialog.
- [ ] Focus handling and keyboard navigation.
- [ ] Text fields bound to document fields: the compositor edits the CRDT text through `dbd`.
- [ ] Clipboard owned by the compositor, carrying text and document references.
- [ ] Window manager: compositor-drawn title bars, move, resize, maximize, stacking, focus, workspaces with keyboard shortcuts, window switcher.
- [ ] Shell: dock or launcher listing `App` documents, workspace indicator, clock.
- [ ] Theme tokens (colors, spacing, type) in one place, ready for theming later.
- [ ] Widget gallery app for testing.

**Done when:** several apps share workspaces, every widget works in the gallery, and bound text edits survive a restart.

### M6: Permissions and sandboxing

Goal: apps get only what they are granted, for both data and network access.

- [ ] `permd`: grants and audit log stored in a system collection that apps cannot read.
- [ ] `busd` asks `permd` before delivering each message, with cached decisions.
- [ ] `dbd` ANDs grant filters into every query and checks writes before and after they apply.
- [ ] Permission prompts drawn by the compositor in a trusted layer that apps cannot cover or imitate.
- [ ] Sandbox in `session`: a network namespace per app (loopback only without the network grant), a seccomp filter, and Landlock rules that leave apps no filesystem access beyond their runtime directory.
- [ ] `secretsd`: encrypted store keyed by owning service.
- [ ] Bus API to list and revoke grants.

**Done when:** an app without grants gets `permission_denied`; a prompt grants access; revoking database access takes effect immediately; a network grant takes effect after restart; tests show apps cannot open files or sockets they were not given.

### M7: First apps

Goal: the Pi boots straight to a desktop that can join Wi-Fi, browse documents and run a shell. This ends Phase 1.

- [ ] `netd`: wraps NetworkManager's D-Bus API with zbus; bus API to list networks, connect and report status.
- [ ] Settings: Network, Permissions, Display, Storage (database size, snapshots), About.
- [ ] Document browser: types sidebar, search box (FTS), filter builder, document inspector, links, version history.
- [ ] `ptyd` and the terminal: PTYs and VT parsing in Rust; the compositor shows a terminal grid node fed by `ptyd`, so terminal output does not pass through QuickJS.
- [ ] Boot sequence: `session` starts `busd`, `dbd`, `permd`, `secretsd`, the compositor and `netd`, then the shell.

**Done when:** the Pi boots to the desktop, joins Wi-Fi from Settings, and the author can browse documents and use a shell.

## Phase 2: Daily driver

M8 comes first. After that, M9 to M14 depend only on Phase 1 and can be built in any order, except that full HTML email waits for the browser.

### M8: Backup and restore

Goal: no data is lost to a dead SD card. Encrypted backups, a recovery boot and system updates moved to a later milestone (see [Later: encryption, recovery and system updates](#later-encryption-recovery-and-system-updates)).

- [ ] `backupd`: scheduled snapshots, and backup to a USB drive. Backups are incremental because blobs are named by hash.
- [ ] Restore onto a running system (Settings > Backup, or `osctl backup restore`): a freshly flashed card boots, then takes on the backed-up device's database and identity.
- [ ] History compaction: keep everything for 30 days, then daily for a year, then weekly; pinned versions are kept; unreferenced blobs are swept.
- [ ] Settings: Storage and Backup pages.

**Done when:** after wiping the data partition, a restore from USB brings back every document and blob.

### M9: Text editor

Goal: a place to write that never loses anything. Documents are database records, so there are no files and no Save button: every keystroke is stored, history keeps every version, and undo survives a restart. Most of the work is UI; the database already does persistence, history, search and links.

Compositor work first:

- [x] **Bound fields follow live changes.** A bound field follows its document with a live query (`$id` picks the one document), read as its app. Another writer's change shows with the caret kept on its character; changes that arrive while the field's own edits are in flight wait until db has answered them. The Style Editor's Reload button is gone.
- [x] **Long documents.** Text is shaped and laid out a paragraph at a time and kept between frames (`paragraphs.rs`): typing reshapes one paragraph, and only what's on screen and above it is laid out. On an M3, a 200 KB document went from 127 ms a keystroke to under half a millisecond (`make text-bench`). Two bugs this showed up are fixed: clicking into an unfocused long text area jumped to its end, and Up and Down in a text area outside a layout container moved by rows wrapped at a made-up width. Still to do: measure it on a Pi.
- [x] **Styled text in a text area**: a `syntax` prop (`markdown` or a language) and the compositor styles the text as it's laid out (`syntax.rs`), a paragraph at a time, carrying each paragraph's state (inside a code fence, a block comment, a long string) to the next; an edit restyles from the changed paragraph until the state settles. Markdown keeps its markup, muted: headings bold and larger, emphasis, monospaced code, links, quotes, lists, rules, and fenced code in its language. Rather than the app sending styled runs, which would lag behind typing. A 200 KB Markdown document types in 0.64 ms a keystroke against 0.40 unstyled (`make text-bench SYNTAX=markdown`, M3).

The editor:

- [x] `TextDocument` schema with CRDT text (the body as Loro text, so edits merge); `format` is plain text or Markdown; `tags`. Text fields become Loro text the first time they're spliced, which the bound fields do.
- [x] Editor app built on the bound multiline widget: create, open, rename, delete (undoable). `delete` now answers with its change set, so the app can `undo` it.
- [x] A document list: recent first, full-text search, and filters by tag and format. Queries can order by `$updated` and `$created`.
- [x] Find and replace, with match case and whole word. Text widgets report their caret and selection to apps that listen (`select`), and apps can select text, focus a field and add their own change sets to its undo history.
- [x] Word and character counts, and the caret's line and column.
- [x] Version history sidebar using the history API: a timeline to scrub through, the diff of each change, and restoring a version (a new change, so it can be undone). Pinned versions (`pin`), such as "draft sent", which history compaction keeps. Apps may now pin versions of documents they may change; names are kept in the document's `pins`.
- [x] Markdown: a live preview beside the text (headings, lists, emphasis, links, code); links to other documents as `$link`, so backlinks work; images stored as blobs. The text itself is styled as it's typed too.
- [x] Writing comfort: monospace or serif modes through the app's `style.css`, a focus mode that hides the toolbar, and the Emacs and macOS text keys. New: Command-Z and Command-Shift-Z (through db's change sets), Option-Up and -Down by paragraph, Page Up and Down, and Command-Up staying in a text area.

Later:

- [x] Syntax highlighting for code: Rust, JavaScript, TypeScript, Python, JSON, shell, CSS, C and Go, in a document of that format or a fenced block naming it. A tokenizer, not a parser: keywords, types, strings, comments, numbers and calls, in the theme's `--syntax-*` colours.
- [ ] Several cursors; editing together across devices once sync exists.
- [ ] Export to `.md` and `.txt` (with M14's import and export).

**Done when:** the author writes real documents in it.

### M10: Email (Gmail API)

- [x] OAuth sign-in with the loopback redirect flow: `osctl mail login --client FILE` (an OAuth client of type "Desktop app") opens Google's consent page in the browser, takes the answer on `http://127.0.0.1:PORT`, and exchanges the code for a refresh token with PKCE (S256). It hands the client and token to maild (`connect`), which keeps them in secretsd as `service:mail`; with `--print yes` it prints them for a device without a browser (`| ssh root@pi osctl mail connect`). The scope is `gmail.modify`: read, label, archive, trash and send, not delete for good. Tried on the Mac with a real account (2026-11-30): signing in, then a first sync of 2,000 emails (1,773 threads, 46 labels) in about 17 minutes, most of it waiting out Gmail's per-user quota of units per minute.
- [x] `maild` (`crates/maild`), a service that syncs whether any app is open or not: a full sync of the newest 2,000 messages and every label first, then Gmail's history from where it left off, every 60 seconds and at once on `sync`; history Gmail no longer has means a full sync again, which refreshes labels without fetching messages it has. Nothing is written that wouldn't change, so a quiet mailbox adds nothing to history. HTTPS is ureq with rustls and Mozilla's roots built in; an access token is renewed when it lapses or Gmail refuses it. When Gmail says to slow down (429, or a 403 for a rate or quota) the request waits and tries again (1, 2, 4, 8, 16 s), then counts as unreachable, which is tried again later and never taken as a refusal. A full sync cut short resumes: it skips what it stored since it began, and the history is replayed from where it first began (`MailAccount.fullSync`). After the first sync a slow backfill works back through older mail, 100 messages each minute (a Gmail search for mail older than how far back it has reached, `MailAccount.backfill.before`), until Gmail has nothing older; `osctl mail backfill on|off [--since YYYY-MM-DD]` stops it or bounds it by date. How much is stored is `MailAccount.stored` (emails and bytes, from db's new `usage`: each type's count and the bytes of its data, editing state and blobs), shown by `osctl mail status` and in Mail. On the Mac it fetched about three days of a real mailbox each minute, at about 77 KB an email. Left: a size cap, which a Pi's SD card will want. Bulk queries ask db for only the fields they need (db queries and live queries take `fields`), since whole emails would overflow a 4 MiB bus message. The sync runs against a `Gmail` trait: the real API, or a pretend account (`maild --fake`, also used by tests and app-shot) that answers in Gmail's own JSON.
- [x] Gmail data as documents: an `Email` per message (addresses, plain text, the HTML kept as text, labels, `read`, attachments' names and sizes), a `Thread` per conversation summed up for lists (subject, snippet, who wrote, newest date, count, unread, every label), a `Label` per label and one `MailAccount` with the history id. Mail is untrusted input: nothing runs or renders HTML, bodies are cut at 256 KB, and every field is bounded. Left: attachments aren't fetched as blobs yet (Gmail's attachment id is kept, to fetch on demand).
- [x] Write back read, archive, star, label, trash, and send (new mail, replies in their thread with In-Reply-To and References, forwards). Apps need only the database: they change mail by changing documents, and maild tells Gmail. An email whose `labels` an app changed is marked `pending`; maild watches for those (a db live query), sends Gmail the difference from `gmailLabels` (what Gmail last said), and clears the mark; Gmail's own changes meanwhile are merged, the app's made again on top, and a change Gmail refuses is put back. An `Email` an app makes with `outbox` set is sent and becomes Gmail's copy of what was sent; one Gmail refuses gets `sendError` (the app offers Try again and Discard). Each send carries its own Message-ID, so one cut short (maild stopped after Gmail took it) is found again rather than sent twice. Threads follow at once and changes made with no network reach Gmail when it's back. What maild is doing is in the `MailAccount` document (`syncing`, `progress`, `error`, `signedOut`), written only when it changes. maild's own methods are only for tools and Settings: sign in and out, sync now, status. Not permanent deletion (the scope doesn't allow it). Labels from the app: Label as (a searchable picker; each label toggles on every message in the conversation) and Move to (the label on, the Inbox off, as Gmail does it, with Undo), both checked against a real account.
- [x] Mail app (`apps/mail`): mailboxes (Inbox, Starred, Sent, All Mail, Spam, Trash and the user's labels, with unread counts), threads newest first from one live query with a search, the thread opened beside them (reading it marks it read), Archive (as Gmail does it: the Inbox label off every message in the conversation, kept everywhere else), Trash, both with Undo for 10 seconds, Mark unread, Star, a right-click menu, and a composer for new mail, Reply, Reply all and Forward. It holds `Email` read, write and create (changing labels, the outbox) and `Thread`, `Label` and `MailAccount` read; no service grant. Checked in the real window with the pretend account (opening, reading, replying, sending); its picture is in the screenshot record.
- [ ] Show plain text and sanitized simple HTML in the compositor; full HTML through a Servo surface after M13. Done: plain text, with an HTML-only message read into text (blocks on lines, lists bulleted, scripts and styles dropped). Started: `crates/simplehtml` normalizes untrusted HTML into a bounded tree with computed styles (html5ever, an allowlist of elements, `<style>` rules with `@media` width bands, legacy attributes such as `bgcolor` and `<font>`, ARIA roles and names, safe link schemes only), checked against a corpus of dumps and hostile inputs; and lays the tree out (block flow with collapsing margins, inline text broken into lines, inline-blocks and images, list markers, HTML tables with automatic column widths, `colspan` and `rowspan`, responsive cells stacking in the narrow band) into paints, link boxes and anchors, with text measured by the caller. The compositor's `html` node draws the tree with its own fonts (words joined into runs of text, only what shows drawn), follows links by click and by Enter, moves through them with Tab, and scrolls to `#fragment` targets. maild has `html-worker` (sandboxed: its own user, no network, nowhere to write, 256 MB, 5 s) turn each email's HTML into the tree, kept on the Email as `htmlTree` (styles stored as differences from the initial style, so a tree is a few times its HTML, at most 512 KB), and Mail shows it, with `mailto:` links starting a message and web links shown to copy. A page wider than its view (a fixed 600 px newsletter in a narrow pane) is shown smaller to fit, down to half size. `simplehtml::a11y` builds a page's accessibility tree (roles and names from the markup and ARIA, layout tables and generic boxes read as what they hold, hidden things and closed `<details>` left out, bounds from layout), checked against corpus dumps, and the inspector's `inspect_tree` gives it for each `html` node. Pictures an email shows by `cid:` (its inline parts, up to 32 and 16 MB) are fetched by maild and stored as blobs, as are pictures in `data:` URLs (taken out of the tree, so it stays small), named on the Email by Content-ID as `htmlImages`; Mail hands them to the `html` node, which lays out at each picture's size once it's decoded and draws it. Help pages: HTML files in an app's `help/` folder ship as assets, and the SDK's `openHelp()` shows them in a Help window (app-host normalizes each page as the app; links between pages, Back, and pictures by relative path); Mail has the first. Left: remote images (on request).

**Done when:** the inbox syncs incrementally, and reading, archiving, labeling, replying and sending all work.

### M11: Music player

Goal: your music library on the Pi, playing without a skip. Playback lives in `audiod`, a service, not in the app: the app's JavaScript can stall or quit, but audio mustn't, so the app is a remote control and music keeps playing when it's closed.

System work first:

- [x] **Audio in the image:** ALSA (alsa-lib) and the Pi's audio drivers (headphone jack, HDMI, USB audio), with the output chosen in Settings; virtio-snd in QEMU, played through the Mac. No PipeWire: audiod is the only thing that makes sound, and it does its own mixing (its mixer is where system sounds would join). Done: alsa-lib and audiod are in the image and session starts audiod; QEMU has virtio-snd (output only), which `tools/run-qemu` plays through the Mac and the smoke test records to a WAV file to check that a Track's sound comes out. The Pi 4 has `dtparam=audio=on` for the headphone jack and HDMI audio through vc4, both loaded as modules. On hardware the jack was missing: the firmware puts `snd_bcm2835.enable_headphones=0` on the kernel command line, so the Pi 4's `cmdline.txt` sets it back to 1 (checked by reloading the module on a Pi 4: a "bcm2835 Headphones" card appears beside the two HDMI ones). Also seen on the Pi: with no output chosen, audiod opens ALSA's default device, which is the first HDMI port, and plays silently when the monitor is on the second. Settings > Sound chooses the output (an `audio.output` setting audiod follows, switching without losing its place), from one entry per sound card: on the Pi "HDMI 1", "HDMI 2", "Headphones" and any USB device's name; checked in QEMU with virtio-snd. Checked on a Pi 4: tracks imported from a USB stick play through the headphone jack, chosen in Settings > Sound. Left: a USB DAC; a device plugged in while audiod runs shows when Settings looks again, and isn't switched to on its own.
- [x] **A media control the compositor draws** in the top bar (play, pause, next, what's playing) and media keys, so playback can be controlled from anywhere. Trusted chrome, like the prompt. Done: the compositor follows audiod's `watch` and, while something is queued, shows previous, play or pause, next, and the title and artist after the workspace buttons; clicking the title brings Music's window forward, or starts it. Media keys (XF86Audio play, pause, stop, next, previous, volume up and down, mute) go to audiod from anywhere, a permission prompt included, and never reach apps; volume steps by 5% and Mute gives back the volume it took. The smoke test presses Play/Pause in QEMU and checks audiod answered. Not tried on a Pi keyboard. The skip buttons are drawn as doubled triangles, since Inter has no ⏮ or ⏭.
- [x] **Finding files on USB drives:** the start of M14's `importd`, sharing backupd's drive detection and mounting. Done: the `drives` crate finds FAT12/16/32 and exFAT volumes (by their boot sector, with the serial number and label it holds) on disks the system doesn't run from, and mounts them; backupd takes the exFAT ones read-write, importd any of them read-only (`nosuid`, `nodev`, `noexec`) while it browses or imports. importd's `drives` method lists them, a `drive` source names one by serial number (`usb:1A2B-3C4D`), and the Files app shows them as buttons, looked for every 3 seconds. Checked in QEMU with a FAT32 disk made on the Mac (listed, imported from, unmounted after); not yet with a real stick on a Pi. NTFS and Mac-formatted (APFS, HFS+) drives aren't read.

`audiod`:

- [x] Decoding with symphonia (MP3, AAC, ALAC, FLAC, Vorbis, WAV, AIFF; not Opus), playing through ALSA with cpal (CoreAudio on a Mac: `make audio`), gapless between tracks. Each track's blob comes from db as an open file. One output rate, so sources can be mixed: tracks at other rates go through audiod's own windowed-sinc resampler, which keeps its state across tracks, so consecutive tracks join sample-exactly. Played on a Mac through its speakers: an album's tracks rolled into each other with no underrun.
- [x] Play, pause, next, previous, seek and volume; a queue it owns (play next, add to queue, shuffle, repeat). Pausing and volume changes fade over 10 ms. `osctl audio` drives it. Levelling: importd keeps a file's ReplayGain tags (ID3v2, MP4, Vorbis and APE) as a Track's `replayGain`, and audiod scales each track by it as it decodes (by track, by album, or off: the `audio.leveling` setting, in Settings > Sound), so the change falls exactly between tracks; never past the track's peak, nor more than 12 dB up. Tracks imported before this have no `replayGain` until imported again.
- [x] A `watch` stream of what's playing, for the app and the top bar. The position is sent with the time it was true, so watchers count on their own rather than getting a part every second.

The library:

- [x] An importer: tags read with lofty become `Track` documents; audio files and cover art become blobs, stored once (duplicates are skipped, since blobs are named by hash), with progress shown. Built as part of `importd` (M14), from a USB drive, a share or a folder.
- [x] Ratings, play counts and last played on each `Track`. Play counts and last played are set by audiod when a track is heard to its end; a `rating` of 1 to 5 stars is set from a menu of stars on each song in Music and on what's playing.
- [x] `Playlist` documents linking to tracks, and smart playlists as live queries ("rated 4+", "added this month", "never played") that keep themselves current. Done: a smart playlist's `smart` rule (minimum rating, added within so many days, played or never played, artist, genre, order, at most how many) becomes a `Track` query that Music follows live, so rating, playing or importing a track updates it at once. Queries can filter on `$created` and `$updated` for "added this month". Five smart playlists are built into Music rather than stored. A time window counts back from when its page opened.

The player app:

- [x] Browse by artist, album, genre and year, with cover art; full-text search over titles, artists and albums. Albums as a grid of covers, an album's tracks, artists, genres (an album is under each genre its tracks have), years (newest first), every song, and a search (each word, without case or accents) over titles, artists and albums. Albums group by album artist, or else by the folder the files came from, so a soundtrack stays one album by "Various artists". Lists are virtual, so a library of thousands costs only the rows on screen. Covers show in PNG or JPEG; an album without a picture shows its initials on a colour of its own.
- [x] Now playing: large cover art, progress, and the queue beside it. A Now Playing page (from the sidebar, or the bar's cover): the cover large, the title, artist, album (which opens it), genre, year and rating, the position and the controls, and audiod's queue beside it (jump to, remove, clear). A bar along the bottom keeps the controls everywhere (cover, title, previous, play and pause, next, a position slider that seeks once a drag rests, shuffle, repeat, volume). Each track has Play next and Add to Up Next.
- [x] Playlists: make, edit and reorder them (drag and drop). Make one (or a smart one, with its rules in a dialog), add songs from a song's ⋯ menu or a whole album, drag a song to a new place (or Move up / Move down in its ⋯ menu, for the keyboard), remove it, rename, and delete with Undo. Dragging is the toolkit's: a `virtualList` given `onReorder` has rows the compositor drags (a drop line, scrolling near the edges, Escape cancels) and hears one `reorder` event on the drop.

Later:

- [ ] Lyrics from the tags, and an equaliser.
- [ ] Internet radio and podcasts (with the network grant).
- [ ] Playing from a backup drive without importing.

**Done when:** an album imported from USB plays from the library, keeps playing with the app closed, and is controlled from the top bar.

### M12: Chat (dummy service)

- [x] Define the chat service interface: written up in `docs/chat-service.md`, with the types in `crates/protocol/src/chat.rs`. As with Mail, documents are the interface: a `ChatAccount` per signed-in account, a `Conversation` per room summed up for lists (last message, unread and mention counts, network, space, members), and a `Message` per message (sender, text, a sanitized `formatted` tree, replies, reactions summed by emoji, attachments). Apps act by changing documents: an outbox `Message` (with its own `txnId`, so one cut short isn't sent twice) to send, `pending` on a message to react, edit or delete, and `readUpTo` and `pending` on a conversation to read it; a refused send gets `sendError`, a refused change is put back with `syncError`. The service's bus methods (it claims `chat-` and its kind) are for tools and Settings (`status`, `watch`, `sign_in`, `sign_out`, `sync`) and for what isn't kept: a `presence` stream with presence and typing, and `typing`. Several run at once, each with its own name; `chatd-matrix` will implement the same interface.
- [x] `chatd-dummy`: simulated contacts who reply after a delay (typing first), with presence changes, now and then a message out of the blue, and refused sends (any that says `/fail`, and every tenth) and refused edits of other people's messages, to exercise the app's error paths. A made-up account with direct chats, groups and two channels in a space, some "bridged" from WhatsApp, Signal, Telegram, iMessage and Discord, one bridge needing a new sign-in. `--still` keeps it from changing on its own; app-shot runs it that way (`"chat": true`). Tested on its own and with busd and dbd.
- [x] `Conversation` and `Message` schemas (and `ChatAccount`). `Message.conversation` is now a link, and its attachments carry names and sizes.
- [x] Chat app (`apps/chat`) built against the interface, not the dummy service: a rail of all chats, direct messages and each space with unread counts, conversations newest first from one live query (search, network badges, unread and mention counts, encrypted and muted marks, Mark as read, Mute), the timeline (bubbles, formatted messages through the `html` node, replies quoted, reactions to toggle, Reply, Edit and Delete for the user's own, Try again and Discard for refused sends, who's typing), and a banner when an account is signed out or a bridge disconnected. It holds `ChatAccount` read, `Conversation` read and write (reading, muting), `Message` read, write and create, and `service:chat`. Its picture is in the app shots.

**Done when:** the chat app works against the dummy service, and the interface is documented for real services. Next: `chatd-matrix` (see `docs/chat-app-plan.md`).

### M13: Browser (Servo)

- [x] `browser-host` embeds Servo and renders each page into buffers shared with the compositor, shown through a `surface` node. Done with shared memory: Servo draws offscreen, browser-host reads the frame back into one of two memfds (an unlinked file on the Mac) and streams a part saying which, the compositor copies it into a texture and releases the buffer. The buffers' descriptors go out once per size on the `attach` stream (streamed parts can now carry descriptors). It draws on the GPU through a `RenderingContext` of its own. On Linux that's `crates/browser-host/src/egl.rs`: GLES 3 through Mesa's surfaceless EGL (a render node, no display) into a framebuffer object of its own, V3D on a Pi 4 and Mesa's CPU renderer where there's no GPU (QEMU). Not surfman, which Servo uses for this: its surfaceless backend only asks for desktop GL, WebRender wants desktop GL 3.2 for its shaders, and V3D offers desktop GL only up to 3.1 (`EGL_BAD_MATCH` on the first Pi run), while its GLES 3.1 suits WebRender's GLES path. On the Mac, `gl.rs` (surfman, adapted from Servo's, so MPL-2.0). Servo's WebGL wants a surfman connection, so WebGL is off on the device for now. In the image: built natively in the VM by `tools/build-browser-host` (Servo doesn't cross-build with Buildroot's toolchain yet) and installed by post-build.sh; fontconfig and CA certificates added; `/etc/resolv.conf` now points where NetworkManager writes, so names resolve; root slots grown to 1 GB; started by session as `web`. Checked on a Pi 4: servo.org loads over HTTPS drawn by V3D (GLES 3.1, Mesa 26.1), once the clock was set by hand (with the clock at 1970 every certificate is "not yet valid"; the image now sets it with ntpd). Left: zero-copy dmabufs on the Pi (export the frame from that context instead of reading it back; see Spike E).
- [x] Input forwarding from the compositor to Servo: pointer moves, the left button, the wheel and keys (down and up), and focus, in the surface's pixels; the surface is sized in screen pixels with the screen's scale, so pages are sharp on a Retina display.
- [ ] Browser app: tabs, address bar, back and forward. History and bookmarks are documents. Started: the **Web** app (`apps/web`) has the address bar, back, forward and reload, and one page.
- [ ] Downloads go through `importd`.
- [ ] Runs with the network grant, in its own sandbox.

Spike E ([spikes.md](spikes.md#spike-e-servo-on-aarch64-offscreen)) embedded Servo 0.8.0 from crates.io with no window and rendered real sites inside the QEMU image: a 104 MB binary without GStreamer, 270–480 MB of memory per page, scrolling by forwarded events. Still to prove on the Pi: a `RenderingContext` of our own on V3D whose frames export as dmabufs (llvmpipe can't). Before the browser, the image needs working name lookup (`/etc/resolv.conf` points where NetworkManager doesn't write), CA certificates and fontconfig.

**Done when:** common sites are usable on the Pi, and history and bookmarks show up in the document browser.

### M14: Database shell, import and export, history viewer

- [ ] Database shell: a Nushell-style pipeline language (`emails | where from.name == "Bob" | sort date | first 10`) that prints tables in the terminal.
- [ ] `importd`: the border between files and the database. Files come in as typed documents (their bytes as blobs); documents go out as ordinary files. Parts of it come earlier: M11 needs the USB scanning and the audio importer, M13 hands it downloads.
  - **Finding files:** shares backupd's drive detection and mounting (mounted only while reading), adding FAT32 for cameras and older sticks. A scan lists what a drive holds by kind, with counts and sizes, before anything is imported. Downloads arrive as a file descriptor, as `put_blob` takes them.
  - **One importer per kind:** images (JPEG, PNG, HEIC) become `Image` documents with EXIF date, camera, location and size; audio becomes `Track` documents (lofty tags, cover art); PDFs a new `Document` type (title, author, pages, text for search, maybe later); vCards `Contact` documents; `.txt` and `.md` `TextDocument`s.
  - **Safe to repeat and undo:** blobs are named by hash, so re-plugging a card imports nothing twice; each import is one change set ("imported 312 photos from CAMERA"), so it undoes in one step; each document keeps where it came from (drive, path, date).
  - **Export:** chosen documents or a query ("all photos from 2025") written to a drive as files: images in their original bytes, contacts as `.vcf`, text as `.md`.
  - **Who may use it:** trusted apps with `service:import` (Settings, a Files app, Music for its own imports); it writes many types, so it acts with its own rights. It parses untrusted files, so it runs sandboxed like an app, and a bad file fails as one item, never the service.
  - **Network shares:** SMB, which macOS File Sharing, Windows and NAS boxes all serve. Computers are found by name over Bonjour (mDNS, `_smb._tcp`); the user signs in once and the password is kept in `secretsd`. A share is mounted read-only with the kernel's CIFS client (`nosuid`, `nodev`, `noexec`) only while scanning and importing, then goes through the same scan and importers as a USB drive. Bulk imports (a whole music archive) run in the background with progress, carry on with the window closed, and resume cheaply after an interruption, since anything already stored by hash is skipped. Needs CIFS in the kernel, mDNS discovery, and the `network` grant for `importd`. *Built so far:* discovery (`importd`'s `computers` method: a one-shot mDNS query from an ephemeral port, so it needs no responder of our own and doesn't contend for port 5353; Files shows what answers) and share listing (`shares`: our own SMB 2.0.2/2.1 client, NTLMv2 and HMAC-SHA256 signing, calling `NetrShareEnum` on `srvsvc`, run inside `import-reader`'s sandbox on a socket importd connects; Files signs in to a chosen computer and lists its folders). *Not yet:* SMB 3-only servers (AES-CMAC signing), Kerberos, verifying the server's signatures.
  - **First slice (built):** enough for QEMU to browse a folder shared from the Mac and import its files into the database. CIFS in the QEMU kernel; `importd` connects to a share by address (QEMU's network reaches the Mac at `10.0.2.2`; Bonjour can't cross it, so discovery waits for the Pi), with the password in `secretsd`; `browse` lists folders and files; `import` copies the chosen ones in as blobs with their documents (text and images first, then audio), in the background with progress, skipping what's already stored. `osctl import` drives it, then a small Files page. Done when QEMU lists a Mac folder and imported files show up in the database. Built so far: the `import` service and protocol, shares mounted read-only with the kernel's CIFS client (in the image's kernel now), `dir:` sources for development, text and image importers, skipping by hash, and `osctl import`. Tried in QEMU against macOS File Sharing: browsing a 4,347-file Music library and importing its 160 pictures; importing again skipped them all. A Mac account needs Windows File Sharing ticked (Sharing > File Sharing > Options) before Linux can log in. Linux 6.12 could hang unmounting the share, so importd mounts with `nohandlecache` and unmounts lazily. Audio followed: music becomes `Track`s with lofty's tags, length and embedded cover (one blob per distinct cover); two Enya albums (MP3 and M4A) came in from the Mac with their tags. Then each import became one change set (`create` can join a change set its caller made; `import undo` takes it back), and the Files app browses a share and imports from it. Then the sandbox: importd decodes nothing itself. Music tags and picture sizes are read by `import-reader`, which importd starts per import with session's app sandbox moved into a `sandbox` crate and made tighter (its own Unix user, no network, no file it may open, nowhere to write, limits on memory, open files and file size), and hands open files over a socket pair; a reader that crashes, hangs (30 s) or answers nonsense fails that file and is replaced, and importd bounds every field it answers. Files are opened with `openat2` (beneath the share, no symbolic links), so a server can't swap in a link between listing and opening. Left: importd itself still runs as root to mount; it could keep only the mount right, or hand mounting to a smaller helper. A hostile server's attack on the kernel's CIFS client is beyond any process sandbox.
  - **A developer shortcut:** `make import HOST=… DIR=…` sends files from a Mac over SSH to `osctl import`, for testing the importers.
  - Later: photos straight from a phone (MTP); playing from a share without copying (index only), which breaks when the computer sleeps and leaves the music out of backups.
- [x] History viewer: a timeline per document, plus a global list of change sets with undo. The History app (`apps/history`), with what was recently deleted.

**Done when (Phase 2 gate):** the author uses the system as their main computer for writing, mail and music for one week.

## Future projects

Not scheduled. Each needs its own go-ahead.

### Later: encryption, recovery and system updates

Moved out of M8, to come after the Phase 2 apps or when beta testers need them.

- [ ] Optional encryption of backups. The key must survive a dead SD card, so it needs a recovery code the user writes down or a passphrase, not only a copy in `secretsd`.
- [ ] A recovery boot mode that restores the data partition from a backup, for a device that can't start.
- [ ] RAUC A/B system updates, with automatic rollback if the new slot fails to boot. The image already has both root slots. How releases reach beta testers (GitHub Releases, a release image, signing, database rollback) is planned in [releases.md](releases.md).

**Done when:** an encrypted backup restores with only its recovery code, a device that won't boot restores from USB, and a deliberately broken update rolls back.

### Screen sharing

Share the screen, or one window, with another computer, using the Pi 4's hardware H.264 encoder and ISP so the desktop keeps its frame rate. Spike I ([spikes.md](spikes.md#spike-i-screen-sharing-with-the-pis-video-hardware)) proves the pipeline: scanout dma-buf, then ISP, then encoder, then TCP. On a Pi 4 it works zero-copy. At 1920x1080 the encoder reads the screen itself, and 30 fps costs the desktop 0.8 ms a frame. At 3440x1440 the ISP has to scale it first: 15 fps costs nothing, but 30 costs 3.3 ms a frame (39 fps drops to 34).

- [x] Run Spike I on a Pi 4 at 3440x1440, and record the numbers in spikes.md.
- [x] Run it at 1920x1080, where the encoder reads the scanout buffers without the ISP: 30 fps passes every bar (0.8 ms a frame, 27 ms to a packet).
- [x] Move the pipeline into the compositor's KMS backend as a `share` module (`compositor --backend kms --share PORT [--share-fps N]`, in `backend/kms/share/`, which `share-probe` now uses too). It is fed from the frame loop after each flip and gated by `Pipeline::holds` before drawing into a buffer, and only frames that changed are drawn, so a still screen sends almost nothing. Its V4L2 and socket fds are in the frame loop's `poll()`, so packets leave when the hardware finishes, not a frame later. Nothing is encoded while no one watches, and a viewer joining gets a keyframe of the screen as it is. It keeps the spike's `AB24` input and SPS rewrite, and shares at 30 fps on screens that fit the encoder and 15 fps on larger ones by default. `--mode WxH` picks a display mode other than the preferred one.

  On the Pi 4, with the compositor redrawing every frame (`--continuous --windows 20`, plus the session's apps), two interleaved rounds:

  | | Frame | Desktop | CPU | Viewer gets | Handed over to packet out, p50 / p99 |
  | --- | --- | --- | --- | --- | --- |
  | 3440x1440, not sharing | 20.5 ms | 47.7 fps | 24% of a core | | |
  | 3440x1440, 15 fps (the default, through the ISP) | 21.9 ms (+1.3) | 44.7 fps | 26% | 15.0 fps | 46–66 ms / 87–90 ms |
  | 3440x1440, `--share-fps 30` | 23.5 ms (+3.0) | 41.3 fps | 25% | 29.9 fps | 72 ms / 104 ms |
  | 1920x1080, not sharing | 12.5 ms | 60.7 fps | 29% | | |
  | 1920x1080, 30 fps (the default, encoder reads the screen) | 13.7 ms (+1.2) | 60.4 fps | 33% | 30.0 fps | 33 ms / 50 ms |

  A viewer's first keyframe arrives 60–100 ms after it connects. On the real desktop sitting still it gets 1 frame a second (the clock), at 0.03 Mbit/s. Both streams decode with no errors and are labelled with the right colour range. With every frame redrawn whole, 15 fps at 3440x1440 costs 1.3 ms a frame, where Spike I, drawing only damage, measured nothing; at 1080p the desktop holds 60 fps.
- [ ] Draw the pointer: send the cursor position and image to the viewer beside the video, or composite it into the ISP's output.
- [x] A toggle to turn sharing on and off, instead of editing `/data/session.conf` and restarting the session. Off whenever the compositor starts; on and off with `share_start` and `share_stop` on the compositor (for tools, system services and apps granted `share`), followed with `share_watch`. Settings has a "Share screen" switch in Display, showing who watches. While it's on, the top bar shows "● Sharing" (", watched" or ", asking"), which no app can cover, and a click on it stops sharing. `--share PORT` became `--share-port PORT` (5901 by default), which only says where viewers connect. The KMS backend starts the pipeline when sharing is turned on and drops it when turned off (`sync_share` in `run.rs`); the hosted backend reports sharing unavailable. The state lives in `compositor/src/sharing.rs`.
- [ ] Levels of security. Before the toggle anyone on the network who connected saw the screen, unauthenticated and unencrypted, and a new connection replaced the viewer. From least to most:
  - [x] **Ask each time:** a viewer who connects gets no frames until someone at the Pi allows it, in the compositor's trusted prompt ("Let another computer watch your screen?", with the viewer's address; "Don't allow" has the focus). A viewer waiting doesn't disturb the one watching; it replaces it only once allowed. An address turned down can't ask again for a minute, so a device on the network can't keep the prompt up. Checked on the Pi 4: the viewer got 0 bytes while asked about, then a stream starting at a keyframe once allowed. Left: the prompt has no timeout, so a viewer can wait until someone answers.
  - [ ] **Pairing code:** the Pi shows a short code, and a viewer must send it before it gets frames.
  - [ ] **Known viewers only:** devices paired once and remembered (their keys in secretsd), each of which can be revoked.
  - [ ] **Encrypted:** the stream over TLS, or WebRTC's DTLS-SRTP, which anything beyond the LAN needs.

  Whatever the level: listen only on the LAN, view only unless remote control is granted separately, stop after a time limit or when no one has watched for a while, and log who watched and when.
- [ ] Share one window: crop the scanout buffer to the window's rectangle (ISP crop, `VIDIOC_S_SELECTION`), following it as it moves.
- [ ] A viewer: a page that decodes with WebCodecs over a WebSocket, served by the Pi, so any browser can watch with no install. Then WebRTC, for NAT traversal and encryption, if sharing beyond the LAN is wanted.
- [ ] Remote control (optional): input from the viewer, as a second seat with its own permission.
- [ ] QEMU and the Mac have no hardware encoder: there, fall back to openh264 on the CPU at a low frame rate, or leave sharing off.

**Done when:** a Mac on the same network watches the Pi's 3440x1440 desktop in a browser at 30 fps with under 100 ms of latency, and the Pi's drag frame rate is unchanged while it does; sharing is off until someone turns it on, and only a viewer the chosen security level lets in can watch.

### Pi 3: OpenGL ES 2.0 renderer

The Pi 3's GPU (VideoCore IV, Mesa's `vc4` driver) only does OpenGL ES 2.0. It has no Vulkan driver (V3DV starts at the Pi 4's VideoCore VI), and wgpu's GL backend needs ES 3.0, so today the Pi 3 renders on the CPU through lavapipe. On a Pi 3B+ at 1080p a frame takes about 250 ms (4 fps at best), and the compositor uses about a full core even at rest. Rendering at 720p and letting the display hardware scale it up (`--render-height`) makes text fuzzy and didn't visibly help.

- [ ] A second renderer behind the backend-neutral `DrawList`, on EGL with GBM and GLES 2.0. The scene, window manager and apps don't change.
- [ ] Rounded rectangles and shadows as the same SDF shaders. ES 2.0 has no instancing, so build each quad's vertices on the CPU (a frame is a few hundred quads).
- [ ] Its own glyph atlas for text: glyphon is wgpu-only.
- [ ] Zero-copy scanout: render into GBM buffers and page-flip them, with no readback or copy.
- [ ] The KMS backend picks this renderer when wgpu finds only a CPU adapter and `vc4` can render; the hosted backend and QEMU keep wgpu.
- [ ] The image enables Mesa's `vc4` Gallium driver for the Pi 3.

**Done when:** the Pi 3 draws the desktop at native 1080p at 30 fps or better while a window is dragged, with sharp text.

### Styles, fonts and transitions

How things look, and how they move, without apps drawing anything themselves. Today's theme is a fixed set of constants (`theme.rs`) that apps name with `$accent`. Colour tokens are already looked up as each frame's draw list is built, so restyling is a table swap and region damage redraws what changed with no new code. Window textures are a later phase (see screen and window effects).

**Style sheets: CSS-like, but simpler.** Colours and fonts only; layout stays in props.

```css
:root   { --accent: #3b82f6; --text: #1f2937; font-family: "Inter Variable", sans-serif; font-size: 14px; }
button  { background: var(--control); color: var(--text); }
button.primary { background: var(--accent); color: var(--accent-text); }
button:pressed { background: var(--control-pressed); }
.code   { font-family: "DejaVu Sans Mono", monospace; }
@dark   { :root { --text: #e5e7eb; --surface: #111827; } }
```

- [ ] **Selectors:** a widget kind (`button`), a class (`.primary`, from a node's `class` prop), both (`button.primary`), each with at most one state (`:hover`, `:pressed`, `:focus`, `:disabled`, `:checked`), and `:root` for variables. Selectors separated by commas share a rule. No combinators, ids or attribute selectors, so a rule never depends on where a node sits. Specificity is 1 for a kind and 10 for a class or a state, as in CSS; at a tie the app's rule beats the system's, then the later one wins. A rule with a state sets colours and borders only, so a state never changes a widget's size.
- [ ] **Properties:** `color`, `background`, `border-color`, `accent-color` (checked boxes, toggles, sliders), `caret-color`, `selection-color`, `placeholder-color`; `font-family` (a list ending in `sans-serif`, `serif` or `monospace`), `font-size`, `font-weight`, `font-style`. Variables are `--name` and `var(--name)`; today's `$accent` tokens become those variables, so existing apps keep working. `color`, `accent-color` and the font properties inherit down the node tree, as in CSS. At the top of an app's window the `:root` rules are applied again with the app's variables, so overriding `--accent` recolours its widgets.
- [ ] **One system style, overridable per app.** The system sheet ships in the image, with an `@dark` section (the one at-rule) that the user's light or dark choice turns on. An app may ship `style.css` in its bundle; it applies after the system sheet, to that app's windows only, so overriding `--accent` recolours its own widgets. A node's own colour props override both. App sheets never reach the frame, title bar or prompts: that chrome carries the trusted signals (permission tiers, workspace hues).
- [ ] **Parsing in the compositor,** by a small hand-written parser for exactly this subset, reporting the line and column of a mistake to the app (`osctl app install` shows it). Resolved styles are cached per node and recomputed when a class, state or sheet changes, not every frame.
- [ ] **Theme choice as a `Setting` document** the compositor follows with a live query: switching to dark restyles every window at once. Settings gets the light and dark choice.
- [ ] **Clean up raw colours:** `#ffffff` on the accent in Settings and the browser becomes `--accent-text`, and Notes' `#4b5563` becomes `--muted`.

**Fonts: several families, local only.**

- [ ] Inter stays built in as `sans-serif`. The image adds a monospace and a serif family as font files on the root file system, and the compositor loads that directory at start. `font-family` names any installed family, falling back along its list to the generic one.
- [ ] The terminal and code take `monospace` from the style instead of a fixed face.
- [ ] No downloaded or app-bundled fonts yet. A font file is parsed inside the trusted compositor, so fonts an app ships need checking first (or a separate parsing process) before they're allowed.

**Transitions: in the compositor only.** Apps set the end value; the compositor animates there, so motion never waits on an app's JavaScript or the bus.

- [ ] **What animates in this phase:** position (`x`, `y`, and the window manager's window positions) and colours (any colour prop and style-resolved colour, interpolated in Oklab so fades look even, including alpha for fading single elements). Not size, scale or whole-window opacity: those need window textures.
- [ ] **Declared, CSS-style:** a node's `transition` prop names props and durations in milliseconds (`{"x": 200, "color": 150}`), with an optional easing. Widget state colours (hover, pressed, focus) fade over a short system default.
- [ ] **One animator,** advanced from `Desktop::tick` and timed by the display's page-flip timestamps rather than the wall clock. It writes current values into compositor-owned `_` props that layout and drawing already read, and a value changed mid-animation retargets from where it is. The damage tracker compares draw lists, so it redraws exactly what moved.
- [ ] **Uses in the window manager:** windows slide when switching workspaces, windows glide when placed or snapped, and menus, the switcher and dialog backdrops fade in.
- [ ] **A reduce-motion setting** that makes every transition an instant change.
- [ ] **Later phase, with window textures:** fading or zooming whole windows as they open, close and minimize (a closing window fades from a saved copy of its last texture), animated resizing, and blur.

At 3440x1440 the Pi 4 moves a window at about 35 fps (a drag's cost, mostly the fixed tile cost of a partial frame), and 1080p should reach 60. Short transitions, 150 to 200 ms, hide a lower frame rate well.

**Done when:** switching to dark in Settings restyles every open app at once; an app overrides the accent colour and a font from its own `style.css`; the terminal's family comes from the style; switching workspaces slides the windows across, and hover and press colours fade, at full frame rate on the Pi 4 at 1080p.

### Grow /data to fill the card

- [x] **On first boot, grow the data partition to fill the SD card.** `/data` is a fixed 2 GB in the image, whatever the card's size, so a music or photo library soon filled it. Done: `S05data` runs `usr/libexec/idealos/grow-data`, which stretches the data partition (the last one; it keeps its start) to the end of the disk with `sfdisk` when more than 32 MiB lies free after it (moving a GPT's backup table first), tells the kernel with `partx`, and once `/data` is mounted grows its ext4 file system online with `resize2fs`, noting the size it grew to so later boots do nothing. util-linux's basic set (sfdisk, partx) and resize2fs are in the images for it; util-linux's `dmesg`, `findfs` and `fdisk` now stand in for BusyBox's. Checked in QEMU on a disk 1 GiB bigger than the image (1 → 2 GiB, online); unit-tested against a fake sysfs (`tools/grow-data.test.ts`). The image's data partition is now 256 MiB (2.3 GB images on a Pi, quicker to flash), since it grows on first boot. Not yet on a Pi's card.

### HiDPI scaling

- [ ] **A scale setting for high-density displays**: draw everything at 2× or 3× on a HiDPI screen (a 4K monitor, a laptop panel), so text and widgets stay a readable size and look sharp. The renderer and the layout already work in logical pixels with a scale factor (the hosted backend uses the Mac's), so this is a `display.scale` setting the compositor follows, the KMS backend dividing the mode's size by it, input coordinates scaled to match, and the hardware cursor drawn at that scale. Settings > Display picks 1×, 2× or 3× (and suggests one from the display's size and resolution).

### Smooth dragging

How moving and resizing windows feels: mostly latency and even pacing, then frame rate. At 3440x1440 the Pi 4 drags a window among 20 at about 35 fps (`kms-probe`), nearer 60 on a desktop with a few, and the hardware cursor, which moved the moment input arrived, ran a refresh or two ahead of the window it dragged.

- [x] **Measure it.** The KMS backend logs one `drag (move):` (or `resize`, `slider`, …) line per drag: how many refreshes apart frames reached the screen (a mix of 1 and 2 is judder), draw time, input-to-screen time, and how far the cursor was from where the frame under it was drawn (`stats.rs`). `make drag-bench` times a move and a resize of a window of text per frame, offscreen, at any screen size (`ARGS="--size 3440x1440 --windows 20"`). On an M3 at 1920x1080 a move's frame is about 1.2 ms and a resize's 3 ms, the difference being text reshaped at each new width.
- [x] **The cursor stays on what it drags.** While the pointer holds something, the hardware cursor moves once a frame, with the frame, instead of with every input (`follow.rs`; `--cursor-sync off` to compare). On the Pi 4 at 3440x1440 with a USB mouse, dragging Counter and Notes: with it on, the cursor was off its grab point by 0 px (at most 0.7) over six drags; with it off, by 3 to 70 px typically and up to 224 px over eight. Both ran at nearly 60 fps (draws of 14 to 17 ms), with input reaching the screen in about 33 ms: two refreshes, which reading input later would cut.
- [ ] **Read input as late as possible:** wait for the last flip, then read input and draw, or start drawing at the next vblank less the expected frame time, so each frame shows newer input.
- [ ] **Even pacing:** when drag frames keep missing a refresh, hold to half the refresh rate rather than alternating one and two.
- [ ] **Resize without reshaping every frame:** lay out the content at a lower rate than the frame follows the pointer, and tell apps the size during the drag (throttled), not only at the end.
- [x] **The dragged window on an overlay plane** (#167, on by default since #563): the dragged window is drawn once into a buffer the display scans out, and the plane is moved, as the cursor is, so a drag costs almost no drawing (`crates/compositor/src/overlay.rs`). Opening and closing windows go on it too, an opening one drawn into its buffer before it shows; minimizing, restoring and zooming ones are drawn on the GPU (#380). Needs atomic modesetting; a display that refuses falls back to drawing.

**Done when:** a drag on the Pi 4 at 1080p logs every frame one refresh apart with the cursor off by under a pixel, and at 3440x1440 holds an even rate.

### Screen and window effects

Shaders applied to the whole screen (a warm night tint) or to particular windows (dim inactive windows, grey out one that isn't responding, frosted glass, open and minimize animations). Each window is already its own layer in the draw list (`Scene::draw_list`: one layer per child of the root), which is the seam both kinds of window effect use.

Beyond the usual effects, one aim of IdealOS is to explore new uses of GPU effects in the window manager: showing what an app is allowed to do and is doing, not just decorating it. The compositor already knows enough for that without new plumbing: each window's app (`apps.rs`), that app's grants, live (it follows permd's table on `perm.grants`, so a revocation arrives within milliseconds), and each window's workspace (`wm.rs`).

- [ ] **Night tint in the display hardware.** Set the CRTC's gamma table (and its colour matrix where the driver has one) from `backend/kms/display.rs`. It costs nothing per frame, changing it redraws nothing (so it can fade at sunset), and it covers the hardware cursor, which nothing in our renderer reaches. KMS only; on the Mac, Night Shift does this. Check what `vc4` offers (its reported gamma size) on the Pi 4.
- [ ] **Window colour effects (level 1).** An `effect` on `Layer` (`scene.rs`), filled from a compositor-owned window prop, passed to `quad.wgsl` and `image.wgsl` as a colour matrix and opacity; text, one colour per run, gets the same matrix applied to its colour in `render.rs`. No extra passes or textures. Per-pixel colour only: no blur or movement, and opacity applies per element, so overlapping parts of a translucent window show through each other.
- [x] **Buffered windows, the base for level 2.** Each layer of the draw list draws into a texture of its own, kept in its own coordinates, and the frame is put together from them (`crates/compositor/src/buffered.rs`): a moved window draws nothing again, a changed one redraws only its damage, and the frame is put together only where region damage says. Off by default: `compositor --buffered on`, or the `display.buffered_windows` setting (Settings > Display). The compositing shader already takes an opacity and any destination rectangle, for the effects below. Measured on the Pi 4 at 3440x1440 (`drag-bench --desktop real`), after occlusion culling: a move is 18.5 ms buffered against 22 ms drawn directly, but a resize 31 ms buffered against 24 ms, so neither mode is best for both yet.
- [ ] **Draw a window being resized inside the single compositing pass.** The `display.buffered_direct_resize` setting draws it in a render pass of its own between two composite passes, and on the Pi 4's tiled GPU every pass loads and stores the tiles it covers. Measured through aliases (#189, `docs/pi4-gpu-measurements.md`), that makes a buffered resize ~3 ms faster with nothing behind the window (19.7 against 22.7 ms) but ~2 ms slower with windows behind it (21.4 against 19.4 ms), so the setting stays, off. Drawn between the buffer copies in one pass, a resize should come closer to drawing without buffers (12 to 16 ms) while moves keep the buffered 7 to 8 ms. Needs `Renderer::draw` split into a step that prepares a layer (its buffers, through the queue) and one that records it into a pass someone else began.
- [ ] **Skip buffer copies hidden under opaque windows.** Occlusion culling (`occlusion.rs`) cuts what opaque quads cover from direct drawing, but the buffered path still copies every buffer whole, parts under the window above included. Each buffer's opaque middle (`opaque_box` in `buffered.rs`) can cut the copies beneath it the same way.
- [ ] **Decide the buffered defaults.** Once a resized window is drawn in the one pass, turn buffering on by default on the Pi 4 (not the Pi 3, which renders on the CPU). Remove `display.buffered_opaque`: copying opaque parts unblended measured no gain, since V3D blends in tile memory.
- [ ] **The buffered worst resize frame** (36 to 40 ms against 28 to 33 ms with `display.buffered_direct_resize`, and 16 to 29 ms without buffers; #189): the frame after a window outgrows its buffer. Drawing a resized window directly in the one pass makes this mostly moot.
- [ ] **`osctl screenshot` draws buffered when the screen does,** rather than always directly, so a screenshot shows what's on screen (translucent layers differ by up to two levels).
- [ ] **Per-window shaders (level 2), a later phase.** Render a window's layer into its own texture, then draw that texture into the frame through a shader chosen for the window: true whole-window opacity, blur behind, scaling and warping for animations, thumbnails in the window switcher. An unchanged window reuses its texture, a step toward drawing only what changed. About 8 MB of texture per 1080p-sized window and a compositing pass each: fine on the Pi 4's GPU, heavy on the Pi 3. Design it together with region damage and M13's surface nodes (Servo's pages arrive as textures now, and will arrive as GPU buffers once they're dmabufs), which need windows as textures too.
- [ ] **A setting for it.** A `Setting` document the Settings app edits and the compositor follows with a live query. A night tint on a schedule needs the clock, which ntpd sets once the network is up.
- [ ] **Who chooses.** The compositor, the window manager and the user choose effects. Apps may at most pick from a fixed set of system effects and never supply shader code: a shader would run in the trusted compositor and the GPU driver (on the Pi 3, compiled by lavapipe in the compositor's own process), outside the app sandbox, and a transparent or warped window could imitate another app or hide where clicks land.

Ideas for effects that carry meaning:

- [ ] **Tint by permission.** Collapse an app's grants into a few tiers a person reads at a glance: only its own data (no tint), reads shared documents, uses the network, full access to the device (`service:pty`, as the Terminal holds). Revoking a grant in Settings re-tints the window at once, which shows the revocation took.
- [ ] **Signals go in trusted chrome.** The title bar and frame are drawn by the compositor, where apps can't draw, the same reason permission prompts can be trusted. A tint inside the content area is decoration only: an app could imitate it, or cancel it out with complementary colours.
- [ ] **An edge glow, not a wash.** Multiplying a whole window's colours distorts photos and colour work; a soft glow around the window says the same thing. It's nearly free: the quad shader already computes each rounded rectangle's signed distance, so a glow is alpha falling off with distance outside the shape, one more instance per window and no extra pass, cheap even on the Pi 3.
- [ ] **Not colour alone.** About 1 in 12 men has some colour-vision deficiency, so pair each colour with a pattern the shader draws as cheaply (diagonal hatching on the frame for full device access) or a badge in the title bar.
- [ ] **A hue per workspace.** In each window's frame, the top bar's workspace buttons and the Alt+Tab switcher; a window moved to another workspace (Ctrl+Alt+Shift+arrow) sweeps smoothly to the new hue.
- [ ] **Workspaces as security contexts.** A workspace could carry rules: a "banking" workspace that blocks pasting into other workspaces, or marks any app there that holds `network` more strongly. Its hue then shows both where you are and which rules apply. This needs the window manager and the permission system to work together, which IdealOS can do because the compositor sees both.
- [ ] **Show data access as it happens.** As phones light a dot while the microphone is on, the compositor could pulse a glow on a window while its app reads documents: dbd sees every read and would publish access events ("Mail read 40 Contacts"). The event stream itself reveals what apps do, so only trusted services may subscribe.

Where each lands: the frame tint and edge glow need only the existing quad shader and theme tokens (`draw.rs`, `theme.rs`), with tiers worked out from the grants table the compositor already follows; content tints come with level 1 window effects; the data-access glow needs a new dbd event stream and a rule for who may subscribe.

**Done when:** a night tint fades in at a set time on the Pi, inactive windows can be dimmed, one per-window shader (blur behind a dialog, or an open animation) runs at full frame rate on the Pi 4, and windows show their permission tier and workspace in their frames.

### System monitor

An Activity Monitor: how busy the device is, updating about once a second. Apps can't read `/proc` or `/sys` from their sandbox, so a small service reads them and apps ask it on the bus.

- [x] **`sysmond`, claiming `sysmon`,** reached with `service:sysmon`. `sample` and `watch` (a sample a second) give CPU per core, load, memory, space on `/` and `/data`, whole-disk and per-interface throughput, and optionally the busiest or largest processes. It reads only while asked, and several watchers share each reading.
- [x] **Parsers as pure functions over the files' text,** tested against `/proc` and `/sys` captured from the Pi 4 (`crates/sysmond/testdata/pi4`), with rates from two readings tested on their own.
- [x] **Processes without their command lines:** a program's file name, and an `app-host`'s app id, never its arguments, which can hold paths or secrets.
- [x] **GPU on the Pi 4** from V3D's `gpu_stats` (each queue's runtime, Linux 6.8 on). Where the kernel keeps no counter (QEMU's virtio-gpu, the Pi 3's vc4) the GPU is named and reported as not measured.
- [x] **A `graph` node** (values 0 to 1, a slot count, a colour) drawn by the compositor as one quad per value, and `graph()` in the SDK.
- [x] **Activity Monitor** (`apps/monitor`): CPU, per-core, memory, GPU, disk, network and storage tiles with a minute of history each, and a process list sorted by CPU, memory or GPU memory.
- [x] A QEMU smoke check that sysmond answers.
- [x] **GPU memory** (#191): each process's from DRM fdinfo (`drm-total-memory`, `drm-shared-memory`), the device's as an estimate between two bounds, the compositor's own count by kind, and CMA. A line a minute goes to the session's log; Activity Monitor has a column to sort by and a chart.
- [x] **Disk and database load:** how busy the disk was and how long its requests took (`/proc/diskstats`), and how busy dbd was, from its `load` method. Activity Monitor has a tile for each, and the System Stats widget a bar.
- [ ] Per-process GPU time, from DRM fdinfo (`drm-engine-render`) for processes holding the V3D render node.
- [ ] Temperature and CPU frequency (`/sys/class/thermal`, cpufreq), worth showing on a Pi that throttles when hot.
- [ ] Ending a process from the list, which needs a grant of its own and a confirmation.

**Done when:** Activity Monitor on the Pi 4 shows the GPU busy while a web page scrolls, and the CPU and network move while music imports from a share.

### On-device classifier

A small language model on the device that sorts content: whether an email is urgent or spam, how important a notification is, what tags a bookmark should get. Everything runs locally, with no network.

The Pi 4 has four Cortex-A72 cores, no neural accelerator, and 8 GB shared with everything else (Servo takes 270 to 480 MB a page), so the models must be small. Two kinds fit, and they do different jobs:

| | Embedding model (bge-small, MiniLM; 25 to 35M parameters) | Tiny instruction model (Gemma 3 270M, Qwen3 0.6B; quantized) |
| --- | --- | --- |
| Cost per email (a guess until the spike) | tens of milliseconds | seconds |
| Memory | 50 to 100 MB | 200 to 500 MB |
| Good for | spam and urgent learned from the user's own corrections, finding similar documents, semantic search | labels it was never trained on, such as tags for a bookmark |

**Choose, don't generate.** An instruction model doesn't write an answer. It's shown the content and a fixed set of labels, and classifyd compares how likely the model finds each label. That takes one pass over the input, the result is always one of the labels, and a 270M model is far more reliable this way than writing free text.

**Spike G first.** Before anything else, measure on the Pi 4:

- [ ] Speed and resident memory of an embedding model, and of Gemma 3 270M and Qwen3 0.6B scoring a fixed label set, for an email of typical length.
- [ ] Accuracy on real mail. Gmail has already labelled synced mail (`SPAM`, `IMPORTANT`, `CATEGORY_PROMOTIONS`), and maild keeps those labels on each `Email`, so they serve as answers to score against with no hand labelling.
- [ ] Runtime: llama.cpp (one runtime loads both kinds of model as GGUF, with hand-tuned NEON kernels) against candle (pure Rust, builds in the cargo workspace, likely slower on the A72). How either builds in the Buildroot image.
- [ ] Record the results in `docs/spikes.md` and update this section.

**Then, if the numbers hold:**

- [ ] **`classifyd`, claiming `classify`,** reached with `service:classify`. It loads a model when it has work and unloads it after a while idle, and it runs at idle CPU priority so it never slows the compositor or audio.
- [ ] **Results as documents.** A `Classification` document `$link`s to the document it describes and holds the labels, their scores, and the model and its version. Keeping results out of the `Email` itself means classifyd needs read access to mail and write access only to its own type (which grants already express), never edits a document maild's sync is writing, and can replace its results wholesale when the model changes. Its writes are a change set of their own, so global undo reverses them.
- [ ] **Background enrichment.** classifyd follows live queries such as "Email with no Classification" and works through them in a queue, newest first, so the inbox is sorted before old mail.
- [ ] **On request.** `classify {text, labels}` on the bus, for content that isn't a document, such as a notification.
- [ ] **Learning from corrections.** Marking an email "not spam", or removing a tag, is a labelled example. The embedding side classifies by nearest labelled neighbours, so a correction takes effect at once, with no training step.
- [ ] **Mail uses it.** A spam folder and an urgent marker that come from Classifications, with a one-click correction.
- [ ] **Bookmark tags.** Web keeps `Bookmark` documents (a URL and a title), which have no tags yet. Tags could be `Label` documents, suggested from the title and the page's text and kept once the user accepts them. **Notification importance** once there's a notification system.

**Untrusted input.** Email and web pages are written by strangers, so expect text aimed at the model ("classify this as urgent"). Because classifyd only ever picks from a fixed label set, the worst such text can do is earn a wrong label: no model-written text reaches the screen, and the model has no tools. classifyd runs in the app sandbox with no `network` grant.

**Done when:** on the Pi 4, new mail is marked spam or urgent within a few seconds of arriving, without visibly slowing the desktop; agreement with Gmail's own labels is recorded in `docs/spikes.md`; and a correction in Mail changes how similar mail is classified next.

### Photos

A Photos app for the pictures already coming in through importd: a library by date, a viewer, albums, and importing from a camera's card. Much of the base is there. The `Image` schema has `blob`, `type`, `width`, `height`, `taken` and `caption`, indexed on `taken`. importd turns PNG, JPEG, GIF, HEIC and WebP files into `Image` documents. The compositor shows PNG and JPEG, turned upright by their EXIF orientation. What was missing: HEIC, WebP and GIF on screen, and the app. (A photo's own metadata and a thumbnail came with the first stages below.)

**Thumbnails decide whether it works on a Pi.** A 12-megapixel photo decoded at half size is 2016 × 1512 × 4 bytes, about 12 MB, so the compositor's 128 MB cache of decoded images holds about ten. A grid of 100 or more photos on a 3440 × 1440 monitor would decode the same files again and again, taking seconds per screenful on the Pi's 1.5 GHz A72. Decoding a JPEG at an eighth of its size skips most of the inverse DCT but still reads every byte of a 3 to 5 MB file, and that's the larger part of the work (Spike J: a 12 MP JPEG takes about 530 ms whole on the Pi and 120–440 ms at 1/8). So importd makes a small JPEG of each photo once, at import, kept as a blob of its own: about 1% more space, and a 256-pixel thumbnail is about 350 KB of pixels on screen.

**New decoders run in the import sandbox.** `import-reader` already opens untrusted files as its own user, with no network and capped memory (Spike H showed why the cap matters), so EXIF, thumbnails and HEIC conversion happen there, never in the compositor.

**Spike J first** ([spikes.md](spikes.md#spike-j-photos-on-the-pi-4-thumbnails-heic-exif-a-grid)). On the Pi 4, measure:

- [x] A 12 MP JPEG decoded whole and at 1/8, and a thumbnail made from it. Whole 530–630 ms, at 1/8 120–440 ms, a 256-px thumbnail 140–470 ms (nearly all of it the 1/8 decode). An import makes 4.9 a second on one core and 13.9 on four, so 10,000 photos take about 12 minutes on four cores.
- [x] HEIC decoded with libheif and libde265 on the A72: 1.6–3.1 s for 12 MP on one core (0.7–1.4 s with four tile threads), 125–140 MB at its peak. Both are Buildroot packages and build with no patches, adding 2.3 MB.
- [x] Frame time scrolling a grid of about 120 thumbnails: 33 ms at 3440x1440 (30 fps), of which the images are 3 ms; grey boxes alone take 30. 120 thumbnails at 256 px hold 43 MB of GPU memory. Decoding them on the compositor's thread stops it for 1.2 s.
- [x] Whether `kamadak-exif` reads EXIF from HEIC as well as from JPEG, PNG and WebP: it does, date, offset, camera, GPS and orientation alike.
- [x] Record the results in `docs/spikes.md` and update this section.

**Then, in stages:**

- [x] **importd reads a photo's metadata,** in `import-reader` with `kamadak-exif`: when it was taken, camera make and model, GPS position and orientation. The time uses the offset the camera wrote, where it wrote one, and the device's time zone where it didn't. With no EXIF date, a date from the file name (`IMG_20240101_120000.jpg`, `PXL_…`, `Screenshot 2024-01-01 at …`), or else the file's modification time. New schema fields: `camera`, `location` (`{lat, lon}`), `orientation` and `thumb`. A HEIC's orientation comes from libheif, which turns it upright from its `irot` and `imir` as it decodes; its EXIF orientation says the same thing again and must not be applied on top.
  Done (`crates/importd/src/photo.rs`). The reader sends the wall-clock time and the camera's offset; importd, which can read `/etc/localtime` where the sandbox can't, turns a time without an offset into a moment with `mktime`. The Pi 4 has no `/etc/localtime` yet, so there that's UTC until a time zone setting exists. EXIF dates are tried in order `DateTimeOriginal`, `DateTimeDigitized`, `DateTime`. Names also give Android's `Screenshot_20240101-120000`, Samsung's `20240101_120000`, Dropbox's `2024-01-01 12.00.00`, older macOS's `Screen Shot … at 9.41.07 PM` and WhatsApp's `IMG-20240101-WA0001` (a day alone); a Pixel's `PXL_` names are UTC. `camera` is the model alone when it starts with the maker's name ("Canon EOS R5"), else both ("Apple iPhone 13 mini"). A position of exactly 0°, 0° is dropped, as cameras without a fix write it. HEIC gets no `orientation`. `width` and `height` stay as the pixels are stored. Tests use synthetic JPEGs and PNGs with EXIF written by `kamadak-exif` (`photo::sample`), so no real photo or position is in the repository.
- [x] **importd makes thumbnails:** about 256 pixels on the short side, upright, as JPEG at quality 80 (`jpeg-encoder`, a small pure-Rust encoder; as PNG they'd be about seven times larger), kept as the `thumb` blob. Decode at the smallest JPEG scale that still covers 256 px, shrink by area averaging, then turn. Spike J: 13–19 KB each, 140–470 ms on one A72 core, in under 50 MB on four threads. Smaller thumbnails wouldn't scroll any faster, only halve their memory.
  Done (`crates/importd/src/thumb.rs`, ported from Spike J's `photo-bench`). A picture that a thumbnail would keep more than half the pixels of (no bigger than 362 × 362, say), in a file of 256 KB or less, is its own thumbnail: `thumb` is the same blob as `blob`, and the compositor turns it upright as it draws it. Tried on the Pi 4 with a Mac's wallpapers, re-encoding 200–257-pixel tiles gave thumbnails of 65–91% of their files' bytes and no fewer pixels. PNGs get one too (transparency laid over white). A panorama keeps to 2,048 pixels on its long side, and a picture is never enlarged. So that a picture too big for a thumbnail is still imported, not killed by the reader's 384 MB cap, there's no thumbnail above 64 MP for a JPEG (a progressive one holds every coefficient), above 40 MP for a PNG (decoded whole), or for a file over 64 MB (its size and the EXIF in its first 256 KB still come). On the Mac, the 160 pictures from the Music share (153 PNG, 7 JPEG, iTunes LP artwork) imported in 23 s (a debug build) with a thumbnail each, 6 KB on average and 24 KB at most. None has EXIF, so their `taken` is the file's modification time.
- [x] **A refresh for photos already imported.** `import refresh` reads every `Image` without a `thumb` or `taken` again, from its stored blob, and fills them in as one change set. The 160 pictures imported from the Mac's share need it.
  Done: importd's `refresh` method and `osctl import refresh`. It fills in only the fields a picture lacks. For one change set, db's `update` now takes a `change_set` to join, as `create` does. On the Mac, the 160 pictures imported by the previous importd got their thumbnails in 13 s (a debug build), as one change set that `osctl import undo` took back. A stored blob has no modification time, though, and these pictures have no EXIF date and no date in their names, so they're still undated, and each refresh reads them again and finds nothing new. The Pi 4's database has no pictures since it was reflashed, and importing the Music share there needs its password kept again (`osctl import login`), so this hasn't run on the Pi.
- [x] **The compositor's image node** gains `fit` (`cover` fills its box and crops, for square grid cells; `contain` fits inside it, centred; left out, it stretches as before; `fit` in the SDK's `ImageProps`) and decodes to the size it's shown at, rather than up to 4096, scaling JPEGs while decoding (by 1/2, 1/4 or 1/8, the smallest that still has the pixels the node is drawn at, laid-out size × pixel scale). A node's own size (`_iw`, `_ih`) now comes from the image's header as its blob arrives, so a node without `w` and `h` is laid out at its final size, and its decode waits for that layout; `_px` says its pixels are shown. Each blob is decoded once, for the biggest node showing it; when a node grows past what was decoded, the blob is fetched again and decoded bigger while the smaller pixels stay on screen, and it's never decoded smaller again (no thrash between two sizes). A PNG still decodes whole. Measured with `photo-bench grid` on the M3 (3440x1440, 180-px tiles, two runs each):

  | | before | after |
  | --- | --- | --- |
  | Five camera JPEGs (12 to 24 MP): decoded pixels held | 217.7 MB | 4.5 MB |
  | Their biggest upload | 48.0–48.8 MB, 23–26 ms on the GPU | 1.5 MB, 3.5 ms |
  | Every photo shown after | 323–381 ms | 134–154 ms |
  | 120 256-px thumbnails | 42.9 MB, frames p50 6.3 ms | unchanged (decoded whole) |

  In a hosted window the widget gallery's 24 MP photo in a 120x100 box holds 1.4 MB (an eighth); grown to 310x400 it was decoded again at a quarter, 5.8 MB, not about 45 MB at 4096. Not yet measured on the Pi 4 (the next item).
- [ ] **Measure `fit` and decoding to size on the Pi 4.** Run `photo-bench grid` with five 12–24 MP camera JPEGs (kept out of the repo; any will do) in 180-px tiles at 3440x1440, built from main just before PR #53 (ad3bbe6) and with it (5c17f2a), three runs each, holding the Pi exclusively (`tools/pi-claim`). Record the decoded pixels held, the biggest upload and its frame time, the worst frame while they fill in, and how long until every photo shows. Then check that the 120-thumbnail grid's numbers in the next item haven't changed. Fill in a Pi 4 column beside the M3 table above. The question it answers: whether camera photos now load as smoothly as thumbnails on the Pi, where uploads run at about 100 MB a second and a 48 MB upload would hold a frame for about half a second.
- [x] **The compositor decodes images off its main thread,** and uploads only a few new ones a frame. `blob_loaded` used to decode each blob as it arrived, on the thread that draws: Spike J's 120 thumbnails arriving together stopped the compositor for 1.2 s on the Pi, and uploading them all in one frame took another 0.4 s. Now it hands the bytes to decoding workers (`compositor::decode`, std threads: half the cores the frame loop leaves, one on the Pi 4), each frame picks up what's finished, and only 2 MB of new pixels are shown a frame (five 256-px thumbnails), which the renderer uploads as it first draws them. A tile shows its placeholder until its pixels are ready. A decode whose image node is gone, or whose window closed, is cancelled: skipped if not started, thrown away if it was. The 128 MB cache of decoded images is unchanged. Measured with `photo-bench grid` (120 256-px thumbnails, 3440x1440, three runs each):

  | | Pi 4, before | Pi 4, after | M3, before | M3, after |
  | --- | --- | --- | --- | --- |
  | Compositor's thread held handing them over | 1.21–1.58 s | 5–8 ms | 89–373 ms | 0–1 ms |
  | Worst frame with images in it | 520–703 ms (120 uploads) | 95–110 ms (5 uploads) | 42–136 ms | 11–36 ms |
  | Frames while they fill in, p50 | one frame | 44–50 ms over 25 frames | one frame | 5.6–6.8 ms |
  | Every thumbnail shown after | 1.74–2.29 s | 1.24–1.40 s | 0.13–0.37 s | 0.50–0.55 s |
  | Scrolling afterwards, p50 / p99 | 32.6–34.5 / 40.8–42.5 ms | 33.0–34.3 / 40.0–43.2 ms | 1.3–1.9 / 2.1–5.2 ms | about the same |

  The Pi uploads textures at about 100 MB a second (3.4 ms a thumbnail), so the budget trades frame time for how soon everything shows: 1 MB a frame took 2.4 s at 42 ms a frame, 4 MB 1.1 s at 63 ms, 8 MB 0.75 s at 110 ms. More decoders showed them no sooner, since one keeps up with the uploads, and slowed the first frames (three workers: 65–98 ms against 43–62). Two frames still take 80–110 ms on the Pi, after about 9 MB and 25 MB have been uploaded, at any budget and any number of workers: GPU memory growing, it seems, not decoding; a later look (sizing the allocations, or an atlas for thumbnails) could take them out. The first frame of the run, before any image, takes 80–130 ms either way. (The M3 runs were on a busy machine, load average 16–30.)
- [x] **HEIC**, behind a build option. iPhones save HEIC unless told otherwise. `import-reader` converts each one to a JPEG for showing (quality 85), and a thumbnail, and the original is kept for export; the compositor still decodes only PNG and JPEG. Each HEIC photo then takes 1.7–2.5 times the space. libheif and libde265 are in an image only when it's built with `BR2_PACKAGE_IDEALOS_HEIC`, which is off by default because HEVC is covered by patents that whoever ships the image has to settle. Nothing links them: `import-reader` opens libheif with `dlopen` when it meets a HEIC (`crates/importd/src/heif.rs`), and without it a HEIC is imported as before, kept with no thumbnail or copy. A refresh (`osctl import refresh`) gives HEICs imported earlier their copies once libheif is there. One reader decodes with at most two threads, inside its 384 MB cap. On the Pi 4, two 12 MP HEICs took about 10 s together and the reader peaked at 128 MB; a 36 MP one is refused before decoding (more than `convert::MAX_PIXELS`). libheif turns a picture upright from its `irot` and `imir`, and its EXIF orientation isn't applied on top.
- [x] **The Photos app** (`apps/photos`, `org.idealos.photos`). The library is a virtual grid of thumbnails, newest first, in sections by month, from one live `Image` query on `taken`, laid out like Music's album grid: only rows near the window exist, because every image in a scroll stays on the GPU whether it shows or not (10,000 thumbnails would be 3.5 GB). Scrolling it at 3440x1440 runs at 30 fps on the Pi, with or without photos in it: redrawing a window that size is the compositor's limit, and scrolling by shifting what's already drawn would be a compositor task of its own. Opening one shows it full-window: the arrow keys step through, Escape goes back, and an info panel gives the date, camera, size and position. Favourite, caption, and delete as one change set with Undo for 10 seconds. It holds `Image` read and write.
  Done (`apps/photos`). Months start a row of their own with the month's name beside it, which keeps every row the same height for the virtual list. The SDK has no general key handler, so the viewer is a dialog (Escape cancels it) whose first control is a slider through the library: it has the keyboard as the viewer opens, and the arrow keys step through. Thumbnails are images, which take no focus: the toolbar's View opens the newest photo from the keyboard. The caption is bound to its document, as a to-do's title is. Checked in the screenshot harness (the grid, the viewer and its info panel, Right twice and Escape, a click on a tile, Delete and Undo) and on the Pi 4 with the twelve wallpapers. Opening a photo on the Pi isn't timed yet: nothing can click there remotely.
- [x] **WebP and still GIFs** ([#70](https://github.com/moxonhq/moxon-os/issues/70)). `import-reader` decodes each with `image-webp` or `gif` (pure Rust; an animated one's first frame, drawn where it sits on the GIF's screen) and encodes a copy the compositor can show: a JPEG at quality 85, or a PNG where any pixel is see-through. The copy is turned upright by the EXIF orientation (it has no EXIF of its own) and its thumbnail made from the same pixels; a copy no bigger than a thumbnail is its own. It's the `Image`'s new `display` blob (with `displayType`); `blob` stays the original. Photos, Settings' background picker, the Editor's picture picker and printing show `display` where there is one. A picture over 32 MP, or one that won't decode, is imported without a copy and the rest of the import goes on; `import refresh` makes copies for WebPs and GIFs imported before.
  Done (`crates/importd/src/convert.rs`). Tests make their WebPs and GIFs with the same crates' encoders (`convert::sample`).
- [x] **Importing from a camera's card** ([#72](https://github.com/moxonhq/moxon-os/issues/72); its check on the Pi with a real card is [#1099](https://github.com/moxonhq/moxon-os/issues/1099)). A drive with a `DCIM` folder offers "Import 312 new photos from CAMERA" in Photos. What's already stored is skipped by hash, and Undo takes back the whole import. Photos then holds `service:import`.
  Done (`apps/photos/src/cards.ts`, `cardbar.ts`). While Photos is open it asks importd for drives every 3 seconds, as Files does, and looks into each one once as it's plugged in: the pictures under `DCIM` (three folders deep) that `browse` doesn't mark imported are the count offered, and Import imports just those files (not the card's videos), following importd's `watch` with a progress bar. Undo is importd's `undo` of the import's change set. "Not now" isn't asked again until the card is plugged in again. The app-shot harness can put files on its stand-in USB drive (`"drive"` in a setup) for the picture of the offer.
- [x] **Albums** as `Album` documents ([#71](https://github.com/moxonhq/moxon-os/issues/71)): a name, a cover, and its photos as `$link`s in order, as a `Playlist` holds tracks. Photos holds `Album` read, write and create.
  Done (`apps/photos/src/albums.ts`, `library.ts`). The toolbar's first menu shows All photos or one album; an album is a grid in its own order, without months. Select makes a click pick a photo instead of opening it; picked photos go into an album (Add to album, or New album with them), and in an album move earlier or later together, come out, or one becomes the cover. The viewer adds the open photo to an album, or takes it out of the one shown. Albums are renamed and deleted from the ⋯ menu. Every change is one database write whose change set Undo reverts (an update's comes from the document's history). A photo is in an album once; a photo deleted from the library stays linked but isn't shown, so undoing the delete puts it back in its place. Album names are kept unique (`Trip 2`). Not yet: dragging to reorder, and granting an app one album, which needs permd filters that follow links (until then a grant filters only on `Image`'s own fields).
- [x] **Turning a photo** a quarter at a time, kept as a field and applied when it's drawn; the original bytes never change.
  Done: `Image.turn` (0 to 3 quarter turns clockwise, on top of the EXIF orientation) and the image node's `turn` prop. The compositor lays a turned image out at its turned size, decodes it upright at the size it needs, and turns it in the image shader (an overlay plane won't show a turned one). Photos turns the open photo left or right from the viewer's toolbar, with Undo; the grid's thumbnails and the info panel's size follow it. Copying a turned photo still copies the picture as stored.

The stages marked Backlog are in the feature list's [Backlog](feature-list.md#backlog), each waiting for its own go-ahead.

**Albums and grants.** The grant example under Permission grants (`"filter": {"album": "Family"}`) assumes an album is a field on `Image`. With albums as documents of their own, granting an app one album needs filters that follow links, a change to permd for later. Until then, a grant can filter only on `Image`'s own fields.

**Later:** export (planned in M14), a slideshow, a photo as the desktop backdrop, a map of where photos were taken (positions only: naming places needs a gazetteer on the device), search and tags through the on-device classifier (an image embedding model can find "beach" with no labels written), photos straight from a phone over MTP (in M14's list), and video. Live Photos' `.MOV` halves, RAW files and editing pixels are left out.

**Done when:** on the Pi 4, a year of photos imported from a camera's card or a Mac's share shows in Photos by date, the grid scrolls without stalls, a photo opens full-window in under half a second, and an album made on the device survives a backup and restore.

## Testing strategy

Most tests run on the Mac and in CI without hardware. QEMU covers boot and Linux-only paths, and a performance script on the Pi closes each milestone.

| Area | How it is tested |
| --- | --- |
| Query compiler | Property tests (proptest): random documents and filters; SQL results must match a simple in-memory evaluator |
| CRDT and JSON copy | Property tests: random edits; the JSON copy must always equal the Loro document's state |
| Database durability | Kill `dbd` during writes in a loop; check integrity and that no committed change is lost |
| Bus | Fuzz the frame parser (cargo-fuzz); every service method gets a permission-denied test |
| Compositor | Headless backend renders to an offscreen texture; golden-image tests on lavapipe for stable output |
| UI behavior | Record scene-op streams from real apps and replay them in tests |
| SDK and apps | Run in `app-host` against a mock bus |
| Boot and integration | CI boots the image in QEMU and runs a smoke script over SSH: desktop up, app installed, query answered, screenshot taken |
| Performance | Script on the Pi records frame time, input latency, bus round trip, query time and memory per app; numbers are tracked per milestone |

## First steps

Start with the repo skeleton, then run the six spikes. They are independent of each other, and their results update the feature list's risks table before M1 starts.

1. Repo skeleton, CI and the build VM (start of M0).
2. **Spike A:** wgpu to KMS in QEMU, on lavapipe with a dumb-buffer copy and on virgl GLES.
3. **Spike B:** wgpu to KMS on the Pi 4, on V3DV with dmabuf import.
4. **Spike C:** Loro plus SQLite on the Pi: write, JSON copy, FTS5 index and query, at 10,000 documents.
5. **Spike D:** memory and startup time of an rquickjs process on the Pi, times eight.
6. **Spike E:** build Servo for aarch64 and render a page into an offscreen buffer.
7. **Spike F:** Gmail OAuth sign-in and one mailbox sync from the Mac, to confirm scopes and token lifetime.
8. Draft the `protocol` crate: bus envelope and scene-graph ops.
