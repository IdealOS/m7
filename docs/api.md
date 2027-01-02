# API reference

Everything in Moxon talks over one message bus. This page lists what each
service on it offers, how apps build their windows, how style sheets work, and
the TypeScript SDK apps are written with. The Rust types in `crates/protocol`
are the source of truth: `make protocol` generates `sdk/src/protocol.ts` and
`crates/protocol/schema.json` from them, and each module's documentation there
has the full detail. For how the pieces fit together, see the
[architecture map](architecture.html).

## The bus

`busd` is the broker. Every process connects to its Unix socket
(`/run/moxon/bus.sock` on the device). A frame is a 4-byte big-endian length
and one JSON message. The broker stamps each message's sender on it (a system
service, a tool, or an app by its id), so no one can pretend to be someone else.

- **Requests** go to a service by name and get one answer: a result, or an
  error with a `code` and a `message`. A **streamed** request gets any number of
  parts until either side cancels it, which is how live queries, windows and
  terminals work. The service's answer ends it.
- **Progress**: a method that can take a while (a big picture from the web,
  files from a share) tells how it's going the same way everywhere. Asked as a
  streamed request, it sends `{"progress": {"done", "total"?, "unit"?, "step"?,
  "item"?}}` parts (`unit` is `bytes`, the default, or `items`; `item` is the
  item under way, for an import), at most every 100 ms, then answers. Asked as
  a plain request it just answers. Services throttle with
  `protocol::progress::Reporter`. Progress goes on streams, never into documents.
- **Descriptors** (open files, shared memory) can travel with a request, a
  response, a publication or a streamed part, passed by the kernel, never as JSON:
  blobs go to and from db this way, and a surface's frame buffers.
- **Topics** carry publications to every subscriber (`perm.grants`, for one).
- **Names**: a service claims a name (`db`, `net`, ...). System services and
  tools may claim names; apps may not.
- **Grants** decide what an app may reach. An app calls a service `NAME` only
  with the `service:NAME` capability, and reads or writes documents only as its
  data rules allow (see [perm](#perm-permissions)). System services and tools are
  trusted.

From a shell, `osctl` speaks the bus: `osctl bus list`, `osctl bus call TO
METHOD [JSON]`, `osctl bus stream TO METHOD [JSON]`, `osctl bus sub PATTERN`, and
shorthands for the services below. Error codes the broker sends:
`bad_request`, `no_such_service`, `name_taken`, `permission_denied`, `timeout`,
`service_gone` and `limit_exceeded`; services add their own.

The broker's own methods, to `bus`: `hello` (who am I), `claim` and `release`
(a name), `list` (connections and names), `adopt` (session hands a connection
an app identity).

## db: documents

`dbd` serves the document store. Every piece of data is a document: an id
(UUIDv7), a type, its data (JSON, at most 1 MiB), and its history. Bulk data
lives in blobs, named by their SHA-256.

| method | params | result |
| --- | --- | --- |
| `create` | `{type, data, change_set?}` | the new document; with `change_set`, it joins that change set (one the caller made, not undone), so they undo together |
| `create_all` | `{type, docs}` | `{docs}`: a document for each of `docs` (at most 200), in one change set, or none if one can't be made. For system services that bring in a lot, as it writes far less than a `create` for each |
| `get` | `{id}` | the document |
| `update` | `{id, patch}` (a JSON merge patch) | the document |
| `splice` | `{id, path, at, delete, insert}` | `{change_set}`: an edit to a text field, as collaborative text |
| `delete` | `{id}` | `{change_set}`: its history stays, and `undo` of that brings it back |
| `sync_types` | none | `{types}`: of the types an app may read all of, those that sync with the user's other devices |
| `erase` | `{ids, dry_run?, everywhere?}` | `{docs, synced, bytes, blobs, blob_bytes}`: documents gone for good, with their files (below); with `dry_run`, what that would free |
| `query` | a query (below) | `{docs}`; `limit_exceeded` if the answer is over 4 MiB, the most a bus message holds (`search` and `find` too): ask for fewer documents or only some `fields`, or use `watch`, whose result comes in parts |
| `search` | `{text, type?, limit?, fields?}` | `{docs}`: every word matches; each has its id, type, title, a snippet and the `fields` asked for |
| `watch` | a query, streamed | the result, then each change: `{kind: "initial", docs}`, then `{kind: "diff", added, changed, removed, order?}` |
| `links` | `{id}` | `{outgoing, incoming}` |
| `history` | `{id}` | `{versions}`: each change, with `pinned` |
| `at` | `{id, change_set}` | `{data}` as it was then |
| `diff` | `{id, from, to}` | `{changes}`: fields that differ |
| `changes` | `{limit?}` | `{change_sets}`, newest first |
| `undo` | `{change_set}` | `{change_set}`: the undo, itself undoable |
| `timeline` | `{before?, limit?, type?, origin?, system?}` | `{entries: [{id, at, origin, undoes?, undone?, docs, count}], next?}`: every app's change sets, newest first, with the first few documents of each by title; with `system`, services' too. `next` is the `before` of the next page |
| `deleted` | `{skip?, limit?, type?, system?}` | `{docs: [{id, type, title?, at, origin, change_set}], more}`: deleted documents, the latest first |
| `put_back` | `{id, change_set}` | `{change_set}`: the document made what it was just after that change set, and brought back if it's deleted |
| `undo_edits` | `{id, from, to}` | `{change_set}`: one app's run of edits to a document undone as one change; later ones stay |
| `put_blob` | a file descriptor | `{hash, size, ...}` |
| `get_blob` | `{hash}` | the blob's info, and a read-only descriptor |
| `blob_info` | `{hash}` | `{hash, size, created, refs}` |
| `schemas`, `types`, `stats` | none | the system schemas; types and counts; sizes (and `device`) |
| `pin` | `{id, change_set, pinned?}` | null: history compaction keeps that version |
| `restore_points` | none | `{points: [{taken, change_set, docs}], bytes}`, newest first |
| `take_restore_point` | none | `{taken?}`: the new one, or nothing if nothing changed |
| `go_back` | `{taken, docs?, file?, replace?}` | `{change_set?, changed, brought_back, deleted, same}`: documents put back as they were |
| `compact` | none | `{versions, change_sets, blobs, blob_bytes}`: what it removed |
| `load` | none | `{up_ms, reads, writes, store_busy_ms, readers_busy_ms, readers, waiting, disk_read?, disk_written?}`: what dbd has done since it started, answered at once even while a request holds up the rest |

`go_back`, `compact` and `load` are for system services and tools (an app may `pin`
versions of documents it may change); `stats` and
the restore point methods need the `storage` capability. `timeline` and `undo_edits` need
the `history` capability, with which an app may also use `deleted`, `put_back`, `history`,
`at`, `diff`, `pin`, `changes` and `undo` on what any app did (the History app). Without it,
an app may list the `deleted` documents of a `type` it may change all of, see what one held
(`at`) and `put_back` one, as the Notes app does; and `put_back` those it made.

**Queries** look like `{"type": "Email", "where": {"from.address": "a@x"},
"orderBy": [["date", "desc"]], "limit": 50}`. Filters use `$eq`, `$ne`, `$gt`,
`$gte`, `$lt`, `$lte`, `$in`, `$nin`, `$contains`, `$exists`, `$and`, `$or`,
`$not`, and for links `$linksTo` and `$linkedFrom`; `$createdBy` matches the app
that made a document, and `$id` one document by its id (to follow it with
`watch`) or a list of up to 10,000 ids; `{"$created": {"$gte": t}}` and `$updated`
compare when a document was made or last changed (milliseconds since the epoch). `orderBy` takes field paths, and `$updated` and `$created` for when a
document last changed and when it was made. Documents alike in every key go by
when they were made, in the last key's direction: newest first after a `desc`
key, and oldest first after an `asc` one, or with no `orderBy`.

**Links and blobs** live in document data: `{"$link": "<id>"}` and `{"$blob":
"<sha-256>"}`. A blob must be stored before a document refers to it.

**History** keeps every version for 30 days; older, each document's last
version of each day, and after a year, of each week. Creations and pinned
versions always stay. dbd compacts once a day and then deletes blobs no live
document and no kept version uses.

**Restore points** hold every document but mail and chat as it was at a moment, in a small
file beside the database. dbd takes one an hour when anything changed, and keeps
them all for a day, the last of each day for 30 days and the last of each week for a
year. `go_back` puts all of a point's documents, or only those named, back as they
were, as one change set that `undo` takes. Documents made since stay, and so does
mail. Files a kept point needs aren't deleted. Emails still to be sent are in points
and backups too, as Gmail doesn't have them. Going back never makes one unsent again;
where the email isn't known at all (a new device), it comes back held, and Mail offers
to try again, which looks for it in Gmail first.

**Deleted documents** keep their state and history, so a delete can be undone.
Deleted mail (Email, Thread, Label and MailAccount) is the exception: Gmail has it,
so dbd erases it for good a week after it was deleted.

**Erasing** (`erase`) is for getting the space back, which deleting doesn't: a deleted
document's history keeps its blobs. It removes documents by id, live or already
deleted, with every version (pinned ones too). The answer comes as soon as they're gone.
In the seconds after it, dbd takes them out of this device's restore points and deletes
the blob files nothing else needs: no other document, kept version, cache entry or
document in a restore point (one of those last may keep a file the answer counted). If
it's stopped before that, it goes on when it next starts. It can't be undone. Up to 1,000
ids at a time, and either all go or none. An app may erase what it may delete; of
deleted documents, those it made, or any of a type it may write without a filter.
Types this device syncs are refused, unless `everywhere`: a delete travels in the
document itself, so its state stays, marked erased, and every device that syncs the type
lets go of the file as it hears. Nothing brings it back on any of them, so the app says
so when it asks (`synced` is how many of the documents that is; Moxonkit's `eraseDialog`
does it). Erasing a `Document` also erases its `DocumentText`s and `DocumentOcr`, which
each device makes for itself, here and on each device that hears of it; while one is only
deleted, search leaves its pages out. Backups already on a drive keep what they hold. The sync server removes its
sealed copy of the files 30 days later (`docs/backup-server.md`).

**System types** have JSON Schemas (`schemas/`): Album, App, Contact, Email, Image,
Message, Palette, Playlist, Setting, Sound, SpellingWord, StyleSheet, TextDocument and Track. Writes of those types are
checked against them.

Shorthands: `osctl db create TYPE JSON`, `get`, `update`, `delete`, `query`,
`search`, `watch`, `history`, `at`, `diff`, `undo`, `links`,
`restore-points`, `take-restore-point`, `go-back`, `pin`, `unpin`, `compact`, `put-blob`, `get-blob`.


### sql: read-only SQL over email, contacts and music

`request("db", "sql", {sql, limit?})` answers `{columns, rows, truncated}`. It
runs one SQLite statement that only reads, over views of live documents. The first
three are shaped like the tables the on-device model learned to write SQL for:

- `emails (id, sender_name, sender_address, subject, date, is_read, is_starred, category)`:
  `date` as `'YYYY-MM-DD HH:MM'` local time; `category` is `sent` for mail with
  SENT, else the email's `category` (Mail's Classify) or Gmail's category label.
- `contacts (id, name, email, phone, birthday, city)`: the first email, phone and
  address city.
- `tracks (id, title, artist, album, genre, year, duration_seconds, play_count)`.
- `photos (id, caption, taken, camera, width, height, latitude, longitude, type)`.
- `albums (id, name, photo_count)` and `playlists (id, name, track_count)`.
- `pdfs (id, title, author, subject, summary, pages, created, tags)`.
- `videos (id, title, duration_seconds, width, height)`.
- `todos (id, title, notes, day, deadline, completed, tags)`.
- `notes (id, title, body, format, tags)`.

`emails` reads `email_rows`, a small table dbd keeps in step with every email
write, so questions over all mail are quick (12,000 emails counted in 10 ms on a
Pi). `id` is the document's id. Names and words compare without case. Anything else
(other tables, pragmas, writes, attaching) is refused while the query is
prepared; it's stopped after 5 s, and at most `limit` rows (200, up to 1,000)
come back. A query can't get round that by giving a part of itself a view's name. An
app may read a view only if it may read every document of its type.

## backup: backups to a USB drive, and offsite

`backupd` copies the database and its blobs to a USB drive formatted as exFAT,
and restores them; and backs them up, encrypted, to a backup server
([offsite-backup.md](offsite-backup.md)). Apps need `service:backup` (Settings has it).

| method | params | result |
| --- | --- | --- |
| `status` | none | `{drives, busy?, error?, offsite, sync, went_back?, places}`: `went_back` while it can be undone; `places` below |
| `watch` | none, streamed | the status now, then at each change (progress included) |
| `setup` | `{drive}` | null: the drive is now a backup drive |
| `back_up` | `{drive}` | `{backup, blobs_copied, bytes_copied, pruned}` once done |
| `backups` | `{drive}` | `{backups}`, newest first, every device's |
| `restore` | `{drive, name}` | `{taken, changed, brought_back, deleted}` |
| `go_back` | `{taken}` | `{taken, changed, brought_back, deleted}`: dbd's `go_back` to one of its `restore_points`, for apps |
| `forget_drives` | none | null: no more reminders about USB drives, until one is used again |
| `undo_go_back` | none | null: the last `go_back` or `restore` is undone |
| `offsite_setup` | `{server, invite, name?}` | `{recovery_code, advice}`: the code, shown this once |
| `offsite_back_up` | none | `{name, taken, docs, blobs, left_out_docs, left_out_bytes, pieces_uploaded, objects_uploaded, bytes_uploaded, bytes_total}` once done |
| `offsite_test` | `{keep?}` | `{name, taken, tested, docs, blobs, bytes_downloaded, same, changed_since, added_since, deleted_since, problem_count, problems}` once done: the newest backup restored into a scratch directory and compared with the live data |
| `offsite_check_code` | `{recovery_code}` | null: it's this vault's, and can reset the password vault's passphrase (`failed` says what's wrong with it) |
| `offsite_settings` | `{leave_out_mail?, limit?}` | the `offsite` status |

A drive (`sda1`) is a backup drive once it holds a `moxon-backup` folder (or `idealos-backup`, on one set up before the rename). It
gets a backup when it's set up, whenever it's plugged in and its newest backup
is over an hour old, and daily while it stays in. A backup is a restore point (see
`db`) in a file of its own: every document but mail Gmail holds, plus the
blobs they refer to that the drive doesn't have yet. Each device keeps a day's
backups, then the last of each day for 30 days and of each week for a year.

`places` lists where backups go that's in use, `drive` and `server`: each `{place,
good?, restored?, problem?}`. `good` is when the newest good backup there was taken (known
for a drive that's unplugged too), `restored` when a test restore last worked, and
`problem` what the person should look at: nothing on the server for 3 days, nothing on a
drive for 14, a test that found problems, or none that worked for 21 days. While there's
a `problem`, the top bar shows "Check backups", which opens Settings at Backup. Some of
each backup is read back before it counts, and a damaged blob on a drive copied again.

Restoring a backup of this device puts its documents back as they were, and leaves
ones made since. A backup of another device replaces every document but mail with
its own, so a new SD card gets its data back; the device keeps its own name for
backups. It also keeps its own settings for its screen, pointer, sleep, sound output and microphone
(`of_one_device` in `crates/protocol/src/backup.rs` has the list), as another's would be
wrong here. A new card counts as another device, so those start afresh on it. Either way it's one change, which `undo_go_back` undoes. Saved passwords come
back too (`passwords: {brought_back, problem?}` in the result; see passwordsd's
`restore`), and undoing leaves them.
Error codes: `not_found`, `busy`, `not_set_up`, `failed`.

On the drive: `moxon-backup/<device>/backup-<ms>-<change set>.docs` and
`moxon-backup/blobs/ab/cdef…`. Backups used to be whole databases (`.db`); those
still restore, without their mail. Beside each, `.passwords` holds the password vault as
passwordsd keeps it, sealed under its passphrase. Secrets and Wi-Fi passwords aren't
backed up, and nothing else on the drive is encrypted.

Offsite: `offsite_setup` enrols the device with an invite code made on the server
and returns its recovery code. Then backupd backs up daily, and on
`offsite_back_up`, sending only what changed. The `offsite` status is
`{set_up, server?, leave_out_mail, limit, last?, busy?, error?}`. Mail is left out
unless `leave_out_mail` is false; `limit` is the upload rate in bytes a second
(1 MB/s at first, 0 for none). Error codes besides the drive ones: `set_up`,
`unreachable`, `refused` (a revoked key or a bad invite code), `full` (the vault's
quota).

A `SentFile` is a file the user sent from another computer (the Companion app): `{name,
blob, size?, from?, error?}`. With that type syncing, backupd downloads its blob after each
round of sync, has importd import it, and deletes the document, which tells the other
computer that it arrived. One that can't be imported gets an `error` instead, and isn't tried
again; when the server or importd can't be reached, or an import is running, the next round
tries again. With two devices in one vault, turn it on for one.

Shorthands: `osctl backup status`, `setup DRIVE`, `now DRIVE`, `list DRIVE`,
`restore DRIVE NAME`, `forget-drives`, and `osctl backup offsite setup SERVER INVITE [NAME]`,
`offsite now`, `offsite test [keep]`, `offsite mail leave-out|include`, `offsite limit BYTES`.

## import: files into the database

`importd` copies files in as typed documents, their bytes as blobs. Apps need
`service:import` (Files, Mail, Music, Passwords, Sheets and Writer have it); importd writes with its own rights.
Mail may ask only for `drives`, `computers`, `logins`, `shares`, `browse` and `copy_file`.

| method | params | result |
| --- | --- | --- |
| `drives` | none | `{drives}`: `{serial, label?, bytes}` for each USB drive plugged in |
| `login` | `{host, user, password}` | null: the password is kept in secretsd |
| `browse` | `{source, path?}` | `{entries}`: `{name, kind, size}`, folders first |
| `copy_file` | `{source, path}` | `{name, mime, size, blob}`: a file of at most 25 MB, its bytes put in db and nothing imported, to paste or attach |
| `import` | `{source, paths}` | the status: the import has started |
| `read_text` | `{source, path}` | `{text}`: a text file of at most 2 MB, kept nowhere (the Passwords app only, for other managers' exports) |
| `save_text` | `{serial, name, text}` | null: a new file at the top of that USB drive (the Passwords app only) |
| `delete_text` | `{serial, path}` | null: a `.csv` or `.json` file on that USB drive is deleted (the Passwords app only) |
| `save_pdf` | `{title, from}` and the PDF as a descriptor | `{doc}`: a PDF printd made, stored as an imported one is (printd only) |
| `save_capture` | `{name, from}` and a file as a descriptor | `{doc, blob}`: a picture of the screen, stored as an imported one is, or a recording of it (`.mp4`), stored as a `Video`; even while an import runs (the compositor only) |
| `save_csv` | `{doc, text}`, a `Spreadsheet` and its file's text | `{doc}`: a `SheetFile` of it, which saving it as CSV again replaces (Sheets only; Sheets may ask for only this and `save_excel`) |
| `save_excel` | `{doc, sheet}`, a `Spreadsheet` and its cells, with what their formulas come to | `{doc}`: a `SheetFile` of it, which saving it as Excel again replaces (Sheets only) |
| `save_word` | `{doc}`, a `Writing` | `{doc, left_out}`: a `WordFile` of it, which saving it again replaces (Writer only, and all Writer may ask for) |
| `import_file` | `{name, from}` and a file as a descriptor | `{doc}`: a file of at most 1 GB sent from another computer, imported (backupd only) |
| `status` | none | `{running, source?, total, done, imported, skipped, failed, ignored, change_set?, current?, errors?}` |
| `find_covers` | `{text, track}`, streamed | parts: `{title, artist, blob}`, an album found and its cover; ends with `{missing?}` |
| `undo` | `{change_set}` | `{change_set}`: an import taken back |

`find_covers` looks for an album's cover for someone to pick from: it searches
iTunes and MusicBrainz (with the Cover Art Archive's pictures) for `text`, and
nothing but `text` is sent. The covers are cached blobs for a day, for `track`, one
of the album's tracks; it changes no document, so the app sets `artwork` on the
album's tracks itself (Music does). `missing` names a place that didn't answer.

A source is `{"drive": {serial}}`, a USB drive (FAT or exFAT) by its volume
serial number (`1A2B-3C4D`, which stays the same from one plug-in to the next),
`{"share": {host, share, user, port?}}`, an SMB share by address, either mounted
read-only (`nosuid`, `nodev`, `noexec`) only while it's browsed or imported from,
or `{"dir": {path}}`,
a folder inside the root importd was started with (`--dir`, for development;
none on the device). `.txt` and `.md` files become `TextDocument`s; PNG, JPEG,
GIF, HEIC and WebP files become `Image`s, with their size where the header
gives it; music (MP3, FLAC, AAC/M4A, Ogg, Opus, WAV, AIFF) becomes `Track`s with
what their tags say (read with lofty), their length, and their embedded cover as
an `artwork` blob, stored once however many tracks share it. A music file without
tags it can read comes in by its name. Videos (MP4, M4V, MOV, MKV with H.264)
become `Video`s with their size, length and frame rate and a `poster` (a JPEG
frame a tenth of the way in, at most 640 pixels on its long side), which videod
reads and decodes for importd (`probe`); a video videod can't play fails, and
one comes in without a poster when the decoder is busy. Other files are counted as `ignored`. Each document
has `source: {from, path, hash, imported}`; a file whose hash is already there
is skipped, so an interrupted import resumes cheaply. A file that can't be read
or stored fails alone. One import runs at a time, and everything it makes is one
change set (`change_set` in the status), which `undo` takes back in one step. A Mac shares over SMB once
Windows File Sharing is ticked for the account (Sharing > File Sharing > Options).
Error codes: `not_found`,
`unreachable`, `busy`.

Shorthands: `osctl import drives`, `login HOST USER` (the password from standard input),
`browse SOURCE [PATH]`, `run SOURCE PATH... [--detach yes]`, `status`, `undo
CHANGE_SET`, with a
source written `usb:SERIAL`, `smb://user@host[:port]/share` or `dir:/path`.

## audio: playing music

`audiod` plays `Track` documents and owns the queue, so music keeps playing when
the app that started it closes. Apps need `service:audio`; tracks are read as the
app that asked, so an app can queue only the tracks it may read.

| method | params | result |
| --- | --- | --- |
| `status` | none | `{state, queue, current?, position, at, duration?, volume, shuffle, repeat, output?, error?}` |
| `watch` | none, streamed | the status now, then each change |
| `play` | `{tracks, start?}` | the status: the queue replaced by these `Track` ids, playing from `start` |
| `enqueue` | `{tracks, next?}` | the status: added at the end, or after the current track |
| `pause`, `resume`, `toggle`, `stop` | none | the status |
| `next`, `previous` | none | the status; `previous` goes back to the start of a track more than 3 s in |
| `jump`, `remove` | `{index}` | the status |
| `clear` | none | the status: stopped, nothing queued |
| `seek` | `{position}` | the status (seconds) |
| `volume` | `{volume}` | the status (0 to 1) |
| `shuffle` | `{on}` | the status: what follows the current track shuffled, or put back in order |
| `repeat` | `{repeat}` | the status: `off`, `all` or `one` |
| `outputs` | none | `{outputs: [{id, name}], current?}`: the sound outputs there are now, and the one in use if it's one of them |

`state` is `playing`, `paused` or `stopped`. `queue` is in play order, each entry
`{id, title, artist?, album?, duration?, artwork?}` (the cover's blob hash). The
current track is `position` seconds in at `at` (milliseconds since the epoch):
while playing, add the time since, as watchers aren't sent a part every second.
Tracks follow each other without a gap. When one is heard to its end, its
`playCount` goes up by one and `lastPlayed` is set. A track that can't be played
is skipped, and said in `error`. Formats: MP3, AAC (M4A), ALAC, FLAC, Vorbis, WAV
and AIFF (not Opus). Error codes: `not_found`, `empty`, `too_many`.

These `Setting` documents steer audiod, which follows them live (Settings > Sound
writes the output and levelling):

- `audio.input`: the `id` of a microphone from `inputs`, or `null` (or no setting) for
  the first there is. A chosen one that isn't there isn't replaced by another.
- `audio.output`: the `id` of an output from `outputs`, or `null` (or no
  setting) for the system's default. Changing it closes the old output, opens the
  new one and goes on from where the music was. An output that isn't there plays
  to the default instead. On Linux, `outputs` offers one entry per sound card (of
  ALSA's many names for each: `hdmi:`, else `sysdefault:`, else `plughw:`), the
  Pi's named "HDMI 1", "HDMI 2" and "Headphones". Each output says what it
  plays through as its `kind`: `hdmi`, `headphones` (the Pi's jack),
  `bluetooth`, `usb` (ALSA lists a `usbid` for the card) or `other`.
- `audio.leveling`: `off`, `track` (the default) or `album`. Each track's
  samples are scaled by its ReplayGain (a `Track`'s `replayGain`, which importd
  reads from the file's tags), the album's gain with `album` (falling back to the
  track's, and the other way round), never so far that the track's peak would
  clip, nor more than 12 dB up. Tracks without it play as they are.

`chime` (no params) plays a short, soft two-note chime over whatever is playing,
at the volume, and answers with the status; the queue isn't touched. Settings
plays it when an output or a volume is chosen, so the choice can be heard.

A video's sound is played by audiod too, for videod (and speechd's speech) only
(apps are refused): a second voice mixed over the music, which pauses when the
video plays.

| method | params | result |
| --- | --- | --- |
| `sound` | none, with the video file as a descriptor (or as below); streamed | `{event: "opened", id, duration?}`, then `{event: "clock", position, at, playing, seq}` parts, `{event: "ended"}` at the end; the error `no_sound` for a file without audio, or `replaced` when another video's sound opens |
| `sound_set` | `{id, position, playing, seq}` | null: play or pause from `position` seconds; a nearby position on the same set pauses or resumes in place |

A clock says the sample at `position` seconds is heard at `at`, in
`CLOCK_MONOTONIC` nanoseconds (the output's latency included), and which
`sound_set` it follows (`seq`), so an older one can be told apart. It's sent when
the sound drifts more than 2 ms from what the last one implied, and every second
while playing. videod shows frames by it.

For a film on a server, `sound` has a socket for its descriptor and `{served: true}`.
videod downloads the film once, for its picture and its sound: audiod asks for the
bytes it needs through the socket. Paused at a new place, it's decoded from there, held
still, so that it starts at once. A film runs out for both together, so videod alone
decides when enough is here to play.

`sound` can also be sent `{url, start, first?}` instead of a descriptor: the address of
a live stream, for sound the server converts as it's read.

synthd's sounds (see [synth](#synth-synthesized-sounds)) are mixed in by audiod
the same way, over everything, at the volume: synthd opens a `synth` stream
(services only) with the reading end of a pipe, and writes stereo `f32` frames to
it at the rate the stream's first part, `{rate}`, says. audiod reads only as fast
as it plays (keeping about 60 ms queued), and the stream ends with
`output_changed` when the output changes, for synthd to open another.

An app that makes its own sound as it goes, such as a game, opens a `samples` stream
the same way: its pipe carries stereo `f32` frames (left then right, each -1 to 1) at
the stream's `rate`. It's mixed over the music at the volume, and ducks under alarms.
What doesn't come in time is silence. Up to 4 play at once (`too_many`), and one ends
with `output_changed` as `synth` does. A WebAssembly app has this from its host, as
`sound` and `play` in [app.wit](../sdk/wit/app.wit), with no pipe to see to.

audiod also records. `inputs` lists the microphones (`{inputs: [{id, name, kind}],
current?}`), and `record` (streamed, params `{rate?, for_app?}`) listens with the current one: its
pipe, whose writing end is the descriptor given, gets mono `f32` samples at `rate` Hz (8000
to 48000, or 16000 when not said, as speech recognition takes), whatever the microphone's own
rate and channels. The stream's first part is `{rate, input}`, and recording stops when it's
cancelled or the pipe's reading end closes. audiod never waits for the reader: sound that
doesn't fit in the pipe is dropped. One caller records at a time (`busy`); with no microphone, or
one unplugged while recording, the error is `no_input`. An app needs the `microphone`
capability as well as `service:audio`, and losing it stops a recording at once. A service
recording because an app asked it to gives that app's id as `for_app`: the app then needs `microphone`
just the same, and is the one `status` names. While something
records, `recording` in the status says who. The microphone is open only then. The top bar
shows a microphone and the app's name meanwhile, which no app can cover, and a press opens
Settings at Permissions. Over a full-screen window, a note says it as recording starts.

A recording of the screen gets what's playing from `tap` (streamed, and refused to apps: the
compositor asks). Its pipe gets everything audiod mixes, as if the volume were all the way up,
in blocks: when the first frame is heard (`u64` nanoseconds of the monotonic clock), how many
frames (`u32`), then stereo `f32` frames at 48000 Hz, all little-endian. The first part of the
stream is `{rate}`. Blocks that don't fit in the pipe are dropped, and there are none while the
output is closed: their times show the gaps. It goes on when the output changes, and ends when
it's cancelled, the reading end closes or another `tap` takes over (`replaced`).

Shorthands: `osctl audio status`, `watch`, `play ID... | --album NAME [--artist
NAME] [--start N]`, `enqueue ID... [--next yes]`, `pause`, `resume`, `toggle`,
`stop`, `next`, `previous`, `clear`, `jump N`, `remove N`, `seek SECS`, `volume V`,
`shuffle on|off`, `repeat off|all|one`, `outputs`, `inputs`, `record FILE
[--seconds N] [--rate HZ]` (a WAV file, and how loud it was).

## synth: synthesized sounds

`synthd` plays sounds made from an oscillator, filters and envelopes, for apps'
sound effects and alarms (epic #650). Apps need `service:synth`. A sound is a
list of nodes, named after the Web Audio API's, connected in order: an
`oscillator` first (`type` sine, square, sawtooth or triangle; `frequency` in
Hz; `detune` in cents), then any `filter`s (`type` lowpass, highpass, bandpass,
lowshelf, highshelf, peaking, notch or allpass; `frequency`, `q`, and `gain` in
dB for shelves and peaking) and `gain`s (`gain` 0 to 1, and an `envelope`
`{attack, decay, sustain, release}`, times in seconds and `sustain` a share of
the gain). It's held for `length` seconds (or until its envelopes' decay is
over, if later), then released.

```json
{"nodes": [
   {"node": "oscillator", "type": "sawtooth", "frequency": 220},
   {"node": "filter", "type": "lowpass", "frequency": 1200, "q": 4},
   {"node": "gain", "gain": 0.3,
    "envelope": {"attack": 0.01, "decay": 0.1, "sustain": 0.6, "release": 0.3}}
 ],
 "length": 0.4}
```

| method | params | result |
| --- | --- | --- |
A melody is a `voice` (a sound's nodes) and `notes`, each playing the voice with
its oscillator at the note's pitch: a name such as `C4` (middle C), `F#5` or
`Bb3`, or a MIDI note number. Each note has a `start` and `length` in seconds
from the melody's start, and a `velocity` 0 to 1 (1 if not given). synthd
builds each note half a second before it starts, so a long melody doesn't fill
the graph with notes waiting.

```json
{"voice": [
   {"node": "oscillator", "type": "triangle", "frequency": 440},
   {"node": "gain", "gain": 0.3,
    "envelope": {"attack": 0.01, "decay": 0.05, "sustain": 0.6, "release": 0.1}}
 ],
 "notes": [
   {"note": "C5", "start": 0, "length": 0.1},
   {"note": "E5", "start": 0.12, "length": 0.1},
   {"note": "G5", "start": 0.24, "length": 0.2, "velocity": 0.8}
 ]}
```

Sounds can be saved by name, as `Sound` documents: `{name, sound}` or `{name,
melody}`. A `play` by name finds the one of that name changed last, read as
synthd (saved sounds are for every app to play), and with none, one of synthd's
starter sounds: `notification`, `alarm`, `success`, `error` and `click`
(`SYNTH_STARTER_SOUNDS`).

A sound plays as an effect or as an **alarm**: `play` with `alarm: true`, or a
saved sound with `alarm: true` itself (the `alarm` starter is one). While an
alarm is heard, and for a second after, audiod ducks the music and a video's
sound to a fifth of their level. Alarms play at the volume, like effects,
unless the `audio.alarms_at_zero` setting is on ("Play alarms when the volume
is zero" in Settings): then they're heard at half volume (`AUDIO_ALARM_FLOOR`)
at least. synthd sends audiod effects and alarms side by side, so it can.

| method | params | result |
| --- | --- | --- |
| `play` | one of `{sound}`, `{melody}` or `{name}`, and `alarm` (default false) | `{id, duration}` as it starts; `duration` is how long it plays, release included |
| `stop` | `{id}` | null: it releases from where it is (or fades over 10 ms with no envelope); a melody's notes not yet started don't play |

Sounds play over each other, up to 32 at once (`too_many` past that), each up
to 16 nodes and 30 seconds long; a melody's voice has up to 15 nodes and 256
notes. Error codes: `too_many`, `not_found` (`stop` of a sound that has ended,
or a name nothing has), `no_output` (audiod isn't taking synthd's sound yet),
and `bad_request` for a sound out of range, or a saved one that is.

In the SDK, `sound.play(name)` or `sound.play({sound})` / `({melody})`, with
`{alarm: true}` as a second argument for an alarm, and
`sound.stop(id)`. An app's own sounds, shipped as JSON it imports
and names with `sound.define({...})`, are found by name before saved and
starter ones. synthd renders with web-audio-api-rs
on its own clock, with no sound device, and streams to audiod (see `synth` in
[audio](#audio-playing-music)); with nothing playing for two seconds it stops
rendering.

Synth Lab (a developer tool, #655) designs sounds: a voice's waveform, filter
and envelope, a melody, and Randomize for sfxr-style blips. It saves them as
`Sound` documents, keeping its own design under `lab` to open them again, and
copies the JSON an app ships for `sound.define`.

## spell: checking spelling

`spelld` checks text for misspellings, in any language it has a dictionary for, and
suggests what a word was meant to be. Apps need `service:spell`. The text checked is
neither kept nor logged, and never leaves the device.

| method | params | result |
|--------|--------|--------|
| `languages` | none | `{languages}`: tags, such as `en-US` |
| `check` | `{language, texts}` | `{misspellings: [[{start, end}]]}`: for each text, where its misspelled words are, in UTF-16 code units (what JavaScript's `slice` takes). At most 1 MB of text |
| `suggest` | `{language, word}` | `{suggestions}`: up to 8, likeliest first |
| `learn`, `forget` | `{word}` | null: adds a word to the person's own, or takes it out |
| `words` | none | `{words}`: the person's own |
| `licence` | `{language}` | `{text}`: the dictionary's licence and credits |

A language is a tag: `en` takes whichever English there is, but `en-GB` only that, since
American spellings would be wrong. One there's no dictionary for is refused
(`no_language`). American English is built in. Another is a pair of Hunspell files, such as
`fr_FR.aff` and `fr_FR.dic` in UTF-8, in `/data/dictionaries`, with its licence in
`fr_FR.license`.

Web and email addresses, paths, file names, words with digits or in capitals, names like
`iPhone`, and words in another alphabet are never called wrong. The person's own words are
`SpellingWord` documents, so they're backed up, and right in every language: `moxon` is
right with a capital too, but `Moxon` only with it.

A dictionary is read when it's first asked for and let go after 5 minutes without use. In
the SDK:

```ts
import { spelling } from "";
const [wrong] = await spelling.check("en-US", ["I beleive you"]);   // [{ start: 2, end: 9 }]
await spelling.suggest("en-US", "beleive");                         // ["believe", …]
```

## sched: waking apps at a time

`schedd` wakes apps at times they set, starting them through session if they
aren't running: the Clock app's alarms and timers (epic #951). Apps need
`service:sched`, and see and change only their own wakeups.

| method | params | result |
|--------|--------|--------|
| `set` | `{key, at, note?}` | null: sets the app's wakeup `key` for `at` (milliseconds since the Unix epoch), replacing one with that key. A time already past comes due at once |
| `cancel` | `{key}` | null, whether or not it was set (or due and not yet heard) |
| `list` | none, or `{all: true}` | `{wakeups: [{key, at, note?}]}`: those not yet due, soonest first. With `all`, every app's, each with its `app`: for tools, and apps holding the `wakeups` capability (the Activity Monitor), which get no notes |
| `wakeups` | none, streamed | a `{key, at, note?}` part as each comes due, those already due first |

A key is 1 to 128 bytes and a note at most 2 KB of JSON; an app may have 100
wakeups set (`too_many` past that). When one comes due, schedd sends it on the
app's `wakeups` stream. If the app isn't listening, schedd asks session to
`launch` it (again each minute until it listens) and holds the wakeup, so an
app listens as it starts. A wakeup is sent once: a repeating alarm sets its
next one when it goes off. Wakeups are kept in `/data/sched/wakeups.json`, so
they survive restarts; one that came due while the device was off arrives
when schedd starts, with its own `at`, for the app to tell that it's late.
One no app collects is dropped after a day. schedd never sleeps more than 10
seconds, so the clock being set (by ntpd at boot) is noticed.

Tools and system services act for an app by naming it in `as`, and may `list`
with `{all: true}` for every app's wakeups, each with its `app`. Without `as`,
a tool's wakeups are its connection's own, and nothing is launched for them. In the SDK:
`wakeups.set(key, at, note?)`, `wakeups.cancel(key)`, `wakeups.list()` and
`wakeups.onWake(fn)`.

## remote: files on other machines

`remoted` opens files on other machines over SSH (SFTP) as `TextDocument`s and
writes edits back (#959, epic #960). Apps need `service:remote`.

| method | params | result |
|--------|--------|--------|
| `key` | none | `{public_key}`: the device's SSH key (ed25519), made on first use and kept in secretsd; one `authorized_keys` line |
| `servers` | none | `{servers: [{id, name, host, port, user, host_key, fingerprint}]}` |
| `probe` | `{host, port?}` | `{host_key, fingerprint}`: the server's host key, to show before adding it |
| `add` | `{name?, host, port?, user, host_key}` | the server kept, with the host key the user agreed to; adding the same user, host and port again replaces it |
| `remove` | `{server}` | null |
| `sign_in` | `{server, password, add_key?}` | `{key_added}`: logs in once with the user's password (password or keyboard-interactive login); with `add_key`, adds the device's key to `~/.ssh/authorized_keys` there, as `ssh-copy-id` does |
| `list` | `{server, path?}` | `{path, entries: [{name, dir?, size, mtime}]}`: a folder (the home folder by default), folders first |
| `open` | `{server, path}` | `{doc}`: the `TextDocument` holding the file, made for the caller, or the one made before |
| `theirs` | `{doc}` | `{text}`: the file as it is on the server now |
| `resolve` | `{doc, keep: "mine" \| "theirs"}` | null: ends a conflict, writing the document over the file or taking the file |
| `status` | `{doc}`, streamed | a `{state, error?}` part now and at each change: `saved`, `unsaved`, `saving`, `offline` or `conflict` |

A server lets the device in with the key from `key`. Until it does
(`auth_failed`), `sign_in` logs in once with the user's password, which goes to
the sandboxed helper for that one login and is never kept or logged; with
`add_key` it then appends the device's key to `~/.ssh/authorized_keys` (making
`~/.ssh` with mode 700 and the file with 600 if they're missing, never
rewriting what's there, never adding the key twice), so later logins need no
password. Settings › Servers asks for the password when a server refuses the
key, and the Editor's Manage Servers… opens it (`settings:servers`).
Adding a server is two steps, so the user checks the fingerprint `probe` shows;
remoted then connects only while the server's host key is still that one
(`host_key_changed` otherwise). Other errors: `no_such_server`, `unreachable`,
`auth_failed` (the key isn't in `authorized_keys`), `no_such_file`, `not_text`
(not UTF-8), `too_big` (over 10 MB) and `not_remote`.

A remote document's `remote` field is `{server, path, hash, mtime, conflict?}`:
`hash` is the SHA-256 of the file as remoted last read or wrote it. remoted
watches every such document and writes its body back a second after it last
changed, one write at a time. It reads the file first: if its hash isn't
`hash`, someone changed it on the server, so remoted leaves it alone, sets
`conflict` to the server's hash and waits for `resolve`. A write that can't
reach the server is tried again every 5 seconds (`offline`), so edits made
offline go out when it's back, with the same check. Opening a file again
brings its document up to date if only the server's side changed, and marks a
conflict if both did. Servers and their host keys are kept in
`/data/remote/servers.json`.

remoted parses nothing a server sends. For each connection it opens the TCP
connection itself and starts `remote-helper` on it, in the tightest sandbox
(its own user, no new sockets, nowhere to write, 256 MB of memory), which
speaks SSH and SFTP and answers remoted over a Unix socket. The helper never
has the device's key: remoted signs its one login, after checking that what it
signs is a login as the server's user with that key, and nothing else. Every
answer is checked again in remoted: files within 10 MB and UTF-8, listings
bounded, error codes ones it knows. (A helper taken over by a hostile server
could still use that one signature on a login it relays elsewhere; it gets one
per connection.)

## computers: another computer's mouse, keyboard and messages

`computersd` lets the user's other computers control this one, as if their mouse
and keyboard were plugged in here (#1284, epic #1279). Apps need
`service:computers`, which Settings has.

| method | params | result |
|--------|--------|--------|
| `status` | none | `{on, messages, problem?, computers: [{key, name, control?, controlling, messages?, sharing, seen}]}` |
| `watch` | none, streamed | the same, now and on each change |
| `set` | `{on?, messages?}` | the status; `not_set_up` if there's no vault (offsite backup isn't set up) |
| `allow` | `{key, permission?}` | the status; `not_found` if it hasn't asked for that |
| `remove` | `{key, permission?}` | the status; ends that computer's control, or erases its messages here |

`on` lets computers control this one, and `messages` lets a Mac show its messages here.
Each computer is allowed one or the other (`permission`: `control`, unless it says
`messages`), and `control` and `messages` in the list say whether it is, if it asked.

While either is on it listens on TCP port 7381, to addresses of a home network only, and
answers those looking for `_moxon-control._tcp` (or `_idealos-control._tcp`, its name before the rename) over Bonjour. The connection is
`crates/computer-link`'s: Noise (`XXpsk0`), whose shared key comes from the vault's,
so a computer that doesn't sync with this one is refused at its first message. One
that does is listed under its own key, and waits until the user allows it: in a prompt
(the compositor's `ask_computer`) when it first asks, or in Settings. At most 16 are
listed.

An allowed computer asks for control, and computersd passes its input to the
compositor (`control_start` and `control_input`, for this service alone). The top bar
says "Controlled" meanwhile, and pressing that ends it. It ends too when the
connection closes or is silent for 4 seconds, and held keys and buttons are let go.
Shared input can't answer a permission prompt.

A Mac shares conversations from its Messages the same way, on a connection of its own
(#1335, `crates/computer-link/src/messages.rs`). computersd hands them to
`chatd-imessage`, the device's chat service (see [chat-service.md](chat-service.md)),
which keeps them for the Chat app. If the user allows it on the Mac, text
written in Chat is sent through the Mac too. They're erased when the Mac stops sharing them, when
it's removed here, and when `messages` is turned off.

## model: the on-device language model

`modeld` runs on-device models: in the background it reads scanned PDFs (OCR),
and it answers people's questions with a small language model (Qwen3.5-0.8B,
fine-tuned for Moxon's tasks; epic #1020). Apps need `service:model`.

| method | params | result |
| --- | --- | --- |
| `chat` | `{messages, max_tokens?}` | `{finish, tokens, read, first_token_seconds, seconds}`; streamed, `"loading"` (only if the model wasn't in memory), `"writing"` once it has read the conversation, then `{text}` for each piece of the answer as it's written |
| `chat_status` | none | `{model, loaded}`: the model's file name (null if none is installed), and whether it's in memory |

`messages` is the conversation so far, oldest first, each `{role, content}` with
`role` `user` or `assistant`, ending with the person's: at most 200 messages of
16,000 characters. `max_tokens` is 512 unless given, at most 1,024. `finish` is
`stop` (the model finished) or `length` (it reached `max_tokens` or filled the
4,096-token context). `read` is how many tokens of the conversation the model had
to read: it keeps what it read and wrote last time, so the next turn of the same
conversation reads only the new message. Cancel the request to stop an answer.
Errors: `no_model`, `low_memory` (less than 750 MB free to load it), `too_long`,
`failed`.

One conversation at a time; another waits. The model runs in `llm-worker`,
sandboxed (its own Unix user, no network, read-only access to the models, a
1.5 GB cap on its memory), through llama.cpp (v1.2.0, in the image as
`libllama`, opened through `libmoxon-llm`, `crates/modeld/llm/llm.c`). It's
loaded when first asked (about 0.7 GB) and let go after 5 minutes unused. It's
the first `.gguf` file in `/data/models/llm` on a device, or
`~/.local/share/moxon/models/llm` for `make mac` (which builds
`libmoxon-llm` over Homebrew's `llama.cpp` if it's installed). On a Pi 4 it
reads about 20 tokens a second and writes about 3.5.


### classify_email

`request("model", "classify_email", {from, subject, text})` answers `{category,
seconds}`: which of `personal`, `social`, `promotions`, `updates` or `forums` the
email is (Gmail's tabs), as the language model sorts it. `from` is
`Name <address>`; only the start of `text` is read (1,500 characters, links as
`[link]`). It uses the same prompt the model was trained with
(moxonhq/model-training) and the likeliest answer, so the same email gets the
same category. The first question loads the model (~20 s on a Pi 4): give the
request a longer timeout. Errors are `chat`'s codes. Mail's Classify button keeps
the answer on the email as `category`.


### write_sql

`request("model", "write_sql", {question})` answers `{sql, seconds}`: one SQLite
query that answers a question in plain words ("jazz songs from before 1960")
over the tables db's `sql` reads, written with the prompt the model was trained
with and today's date. The model is small and sometimes wrong, so show the
query. Run it with db's `sql`. Database's Ask panel does both.


### summarize

`request("model", "summarize", {text})` answers `{summary, seconds}`: two to
four sentences, at most about 80 words, on what the start of `text` says (4,000
characters; up to 64 KB may be sent). It uses the prompt the model was trained
with. The model is small, so its summary is a draft: show where it came from and
let it be edited. Reader's Write a summary (in Details) saves it as the
Document's `summary`; Mail's Summarize shows it above the message, unsaved.


### install_model

`requestWithProgress("model", "install_model", null, onProgress)` fetches the
language model Moxon uses (`idealos-0.8b-v2-q4_0.gguf`, about 500 MB, from the
`llm-idealos-0.8b-v2` release of moxonhq/moxon-os) into the models directory's `llm`,
sending progress as it comes. It's checked against its SHA-256 and size before
it's renamed into place, so a cut-off download never looks like a model, and
cancelling stops it. `chat_status` says what it would fetch (`download: {file,
size, installed}`) and whether it's `installing`. Ask shows an Install button
when no model is there, and Update when an earlier Moxon model is: installing
removes earlier `idealos-*.gguf` models, but not other models put there by hand.

## speech: text to speech and speech to text

`speechd` turns text into speech on the device and has audiod play it, as its
`sound` (so music pauses while it's heard), and turns speech into text. Apps need
`service:speech`; Voice Lab (a developer tool) is the one that uses it. The
compositor does too, for Speak Selection in the Edit menu and on a secondary click on
text (the action `speak`): it says what's selected with `heart`, longer text in parts
of up to 2,000 bytes one after another, and the item is Stop Speaking until it ends.

| method | params | result |
| --- | --- | --- |
| `voices` | none | `{voices}`: each `{id, name, description, license, sampleRate, installed}` |
| `speak` | `{voice, text, stream?}` | `{timing, firstSound, pieces}` once the speech has been heard; streamed, `{state: "synthesizing"}` then `{state: "speaking", timing, piece?}` (one for each piece with `stream`) first |
| `stop` | none | null: the utterance under way stops (listening to the microphone finishes what was said) |
| `recognizers` | none | `{recognizers, clips}`: each recognizer `{id, name, description, license, installed}`, each clip `{id, name, text, installed}` |
| `listen` | `{recognizer, source}` | `{text, timing, speech?}`; streamed, `{state: "synthesizing"}` (a round trip only) then `{state: "recognizing", speech?}` first. From the microphone, always streamed: `{state: "loading"}`, `{state: "listening", input, speaking, ready}` and `{state: "heard", text, timing}` |
| `install` | none | null once the voices, recognizers and runtime are in; streamed, `{progress}` parts first |

`timing` is `{total, generate, audio, rtf}` in seconds: from asking for
the speech to having it (`total`, loading the voice included if it wasn't loaded), making it
(`generate`), how long it is (`audio`), and `generate / audio` (`rtf`, under 1 is
faster than it's spoken). `firstSound` is the seconds from the request to the
speech starting to play. The text is 1 to 2,000 bytes.

With `stream: true`, `speak` makes the speech a piece at a time, a sentence each
(very short ones after the first go together, and one over 400 bytes is cut at a
comma), and plays the first while it makes the next. It starts as soon as the
rest can be expected to be made in time, going by how the pieces so far went: a
voice faster than it's spoken starts after a sentence or so, and a slower one
waits just long enough not to pause. Each piece's `speaking` part has its own
`timing` and `piece: {index, count}`; the answer's `timing` adds the pieces' up,
and `pieces` is how many there were (1 without `stream`). A piece that fails ends
the `speak` with `failed` after the ones before it have been heard.

One utterance at a time: a new `speak`, `stop`, or cancelling a streamed `speak` stops the one under way,
whose request ends with `stopped`.

The voices are neural models run on the CPU. `heart` is built into speechd, so
it's always installed: Heart v4 (US English, 24 kHz, 1.3 MB with all it needs),
about 30x faster than it's spoken on a Pi 4. Its WebAssembly runs in Wasmtime, and
its scripts, which turn text into sounds, in QuickJS (`third_party/heart/MOXON.md`).
The others are run by the sherpa-onnx runtime (1.13.8, the last with a phonemizer
built in). speechd speaks with its engine, itself run again as `speechd --engine`,
which loads Heart or opens sherpa-onnx's C library, and keeps one voice loaded: the first utterance waits for that, later ones don't. It's let go
after 5 minutes unused. It's sandboxed: no network, its own Unix user, and
nowhere to write (the speech comes back over a pipe). A `stop` while speech is
being made ends it, and the next `speak` loads the voice again.
`piper-lessac-medium` is Piper (VITS) at 22 kHz, about 2.3x faster than it's
spoken on a Pi 4; `kitten-nano` is Kitten TTS 0.8 nano (fp32) at 24 kHz, a
little faster than it's spoken there (int8 models are slower still on a Pi 4).
These two, the runtime and the recognizers aren't in the image (about 340 MB): `install` fetches them (Voice Lab's
Install button asks for it), as `tools/install-voices HOST` does from a Mac, into
`/data/voices` on a device, or `~/.local/share/moxon/voices` for `make mac`
(`tools/install-voices --local` too). It streams the same archives from the
sherpa-onnx releases on GitHub (about 300 MB) through bzip2 and tar, keeps only the files it needs, checks each
archive's SHA-256 and size, and swaps the new directory in only once all are in:
a failed or cancelled install leaves the voices there as they were. Its progress
counts the archives' bytes, with the archive being fetched as its `step`. One at
a time: another while one is under way gets `busy`. A voice that isn't there is listed with `installed: false`, and
`speak` answers it with `not_installed`. Other error codes: `failed` (the
runtime failed, with its last words) and `stopped`. `speechd --fake WAV`
"speaks" every utterance as WAV, without the runtime.

`listen` hears a `source` with a recognizer. The
source is the microphone (below), a sample clip, `{kind: "clip", id}` (its `text` is what's said in it),
or speech speechd makes and doesn't play, `{kind: "speech", voice, text}`: a
round trip, to test a voice and a recognizer together (`speech` is then its
`timing`). The answer's `timing` is `{total, decode, audio, rtf}`, as `speak`'s
with `decode` for `generate`. A `listen` is an utterance like a `speak`: it stops
the one under way, and `stop` stops it. The recognizers are Moonshine v2 (MIT),
run by the same runtime's `sherpa-onnx-offline`, sandboxed the same way:
`moonshine-v2-tiny` (43 MB) hears about 5x faster than it's spoken on a Pi 4 in
150 MB, and got 7% of words wrong on 40 audiobook clips; `moonshine-v2-base`
(141 MB) about 3x faster in 380 MB, with 4.6% wrong. `tools/install-voices` puts
them, and the clip `jfk`, beside the voices (about 190 MB more). Parakeet and
Whisper were tried too: Parakeet is more accurate but needs over 800 MB, and
Whisper tiny is about 3x slower than Moonshine tiny on a Pi 4.

With `{kind: "microphone"}`, `listen` hears the microphone audiod has chosen until
it's stopped, and must be a streamed request. speechd opens it with audiod's `record`
(`loading`, then `listening` with its name as `input`) while the recognizer loads,
which takes seconds on a Pi: what's said meanwhile, up to a minute, is kept in memory
and heard once the recognizer is `ready`. `listening` comes again then, and as
someone starts and stops `speaking`. Silero VAD, built into speechd (`third_party/silero-vad`), splits the
sound at pauses of half a second, or after 20 s, and each utterance is recognized and
sent (`heard`) soon after it's said, with the model kept loaded. `stop` closes the
microphone, and the answer, with all the text, comes once the last words are
recognized; a second `stop`, a cancel, or a newer utterance ends it at once with
`stopped`. An app needs the `microphone` grant as well as `service:speech`: speechd
records `for_app`, so audiod checks the app's grant, ends the recording when it's
taken away, and names the app in `recording`, as the top bar shows. audiod's errors
(`no_input`, `busy`, `permission_denied`) are the answer's. The sound goes through a
pipe from audiod straight to the recognizer's sandboxed process
(`speechd --hear`), and is written nowhere.

## net: networking

`netd` wraps NetworkManager. Apps need `service:net`.

| method | params | result |
| --- | --- | --- |
| `status` | none | `{state, connections, wifi_enabled, wifi_present}` |
| `watch` | none, streamed | the status now, then each change |
| `networks` | `{rescan?}` | `{networks}`: Wi-Fi networks in range |
| `connect` | `{ssid, password?}` | null, once connected |
| `disconnect` | none | null |
| `forget` | `{ssid}` | null |
| `set_wifi` | `{enabled}` | null |
| `set_band` | `{ssid, band}` | null, once on that band |
| `ssh_status` | none | `{state}`: `off`, `on`, `always` (a dev image) or `unavailable` |
| `ssh_on` | none | `{user, password}`: on, with a new password |
| `ssh_off` | none | null; every SSH connection ends |

A network's `bands` are the ones it's heard on (`"2.4"` and `"5"`, in GHz), each
with its `strength`; `on_band` is the one in use. `set_band` keeps a saved
network to one band, its `band`, or lets NetworkManager choose (null). If the
device is on that network it joins again, and if that fails it goes back to how
it was. Asked for the band it's kept to already, it joins again if it's on the
other, and by any band if that fails.

The `ssh_*` methods turn signing in to the device over SSH on and off, and need the
`remote_login` capability too, which only Settings has: whoever signs in is root.
It's off until it's turned on, then stays on across restarts, before the desktop
starts. The password is random, made anew by each `ssh_on`, and only its hash is
kept (`usr/libexec/moxon/ssh-login` in the image).

## weather

`weatherd` finds places by name and says what the weather is like at one,
from [Open-Meteo](https://open-meteo.com) (no account), fetched through
`net-fetch`: HTTPS only, sandboxed. It sends only a place's name for
`search`, and a latitude and longitude rounded to hundredths of a degree for
`now`, whose answers it keeps 10 minutes. Apps need `service:weather`.

| method | params | result |
| --- | --- | --- |
| `search` | `{name}` | `{places}`: each `{name, region?, country?, latitude, longitude, zone?}`, at most 10 |
| `now` | `{latitude, longitude}` | `{temperature, feelsLike?, humidity?, windSpeed?, code, description, isDay, high?, low?, time}`, in °C and km/h |

Settings keeps where the device is in the `location.place` setting, a place as
`search` gives it; `weather.fahrenheit` says whether to show °F. `weatherd
--fake` answers without the network.

## social: posting to Bluesky

`sociald` posts to Bluesky for apps (LinkedIn later, see #613). Each account's
session lives in secretsd under sociald's name; apps never see a token or a
password, and name an account by its id, `bluesky:DID`. An account connects
with its handle and password, on the device, no browser needed: sociald signs
in, has Bluesky make an app password named "Moxon" and the date
(`com.atproto.server.createAppPassword`), signs in with that, ends the first
session, and keeps only the app password's session. The password is never
kept. An app password given instead is used as it is. Apps need `service:social`.

| method | params | result |
| --- | --- | --- |
| `accounts` | none | `{accounts}`: each `{id, network, handle, signed_out?}`, by handle |
| `connect_bluesky` | `{handle, password, code?, server?}` | the account (`refused` for a wrong password, `code_needed` when Bluesky emailed a sign-in code) |
| `disconnect` | `{account}` | null; ends the session at Bluesky too |
| `post` | `{account, text, images?}` | `{uri, url}` (`too_long`, `too_big`, `signed_out`, `refused`, `unavailable`) |
| `schedule` | `{doc, at, post}` | null: posts `post` (what `post` takes) at `at`, ms since the Unix epoch, telling the app's document `doc` how it went (`too_many` past 100, and `post`'s errors) |
| `unschedule` | `{doc}` | null, whether or not it was scheduled (`refused` if it's being posted now) |
| `timeline` | `{account, cursor?, limit?}` | `{posts, cursor?}`: the Following timeline, newest first, 30 a page (at most 100); each post `{uri, url, author, text, date, replies, reposts, likes, reposted_by?, reply_to?, images?, link?, quote?}` |
| `picture` | `{url}` | `{hash}`: a timeline picture, as a PNG or JPEG in db (`not_found`, `unavailable`) |

A post is plain text of at most 300 graphemes; links (`https://…`), mentions
(`@alice.bsky.social`, looked up) and tags (`#moxon`) in it are made live.
It may have up to 4 `images`, each `{blob, alt?, width, height}`: the hash of a PNG or
JPEG in db of at most 2 MB (`too_big`), a description of at most 2,000 graphemes, and its
size in pixels. With pictures the text may be empty. sociald reads them as the app that
asks, so a document the app may read has to name each blob: Social keeps its SocialPost
before it posts. They're posted byte for byte, so an app posting photos draws them again
first (`export_canvas`), which drops where they were taken.
A scheduled post is kept by sociald (in secretsd), so it goes out whether or not the app is
running. sociald sets `scheduled` (the time) in `doc`, and when it's done with removes that
and sets one of `url` (with `date`), `error` in words, or `missed` (the time it was for). A
post whose time passed while the device was off or offline goes out when it can, up to an
hour late; after that it's `missed`, for the user to decide. Its key on Bluesky is chosen
before it's first sent, and looked for before it's sent again, so it never goes out twice.
Deleting `doc` takes the post back too.

On the timeline, each of a post's `images` is `{alt, thumb?, width?, height?, video?}`; a
`video` has only its picture. Give a `thumb` to `picture` to fetch it, as a JPEG, through
the sandboxed net-fetch; only Bluesky's own picture servers are asked. The app that asks
may read the blob for a day. Nothing else is kept between pages. An expired session is refreshed once; if Bluesky refuses that too, the account
stays listed with `signed_out` until it's connected again. `sociald --fake`
answers from a pretend Bluesky without the network (the hosted session on a
Mac runs it so).

## sysmon: how busy the device is

`sysmond` reads `/proc` and `/sys`, which apps can't see, and reports CPU, memory,
GPU, disk, database, network and processes. Apps need `service:sysmon` (Activity Monitor has
it). It reads only while asked: for a `sample`, or while a `watch` is open.

| method | params | result |
| --- | --- | --- |
| `sample` | `{processes?, sort?}` | a sample |
| `watch` | `{processes?, sort?}`, streamed | a sample now, then one every second |
| `battery` | none; streamed or not | `{battery?}`: the battery alone, now, then as it changes |
| `activity` | none; streamed or not | `{activities}`: the background work going on now, then as it changes |

`processes` is how many processes to list (0, the default, lists none; at most
200), busiest first, largest first with `sort: "memory"`, or most GPU memory first
with `sort: "gpu"`. A sample is
`{uptime_secs, interval_secs, cpu, memory, gpu?, volumes, disks, database?, battery?, net,
process_count, processes}`, rates over `interval_secs` since sysmond's previous
reading:

- `cpu`: `{busy, cores, load}`: the fraction of time not idle (0 to 1), overall
  and per core (from `/proc/stat`; iowait counts as idle), and the 1, 5 and 15
  minute load averages.
- `memory`: `{total, available, used, cached, swap_total, swap_used, cma?}` in
  bytes, `used` being `total - available` (`/proc/meminfo`). `cma` is `{total,
  free}` of the kernel's contiguous area, where a Pi keeps the display's buffers; it's
  part of `total`. The kernel lends free CMA to the page cache and takes it back
  when a buffer needs it, so a small `free` doesn't mean it has run out.
- `gpu`: `{driver, busy?, engines, memory?}`, or absent with no DRM device. On a Pi 4
  (V3D, Linux 6.8 on) `busy` is the busiest engine's share of the time and
  `engines` lists each queue (`bin`, `render`, `tfu`, `csd`, `cache_clean`,
  `cpu`), from the driver's `gpu_stats`. Elsewhere (QEMU's `virtio_gpu`, a
  Pi 3's vc4) the kernel keeps no busy counter: `busy` is absent and nothing is
  guessed. Per-process GPU time isn't reported.
- `gpu.memory`: `{at_least, at_most, clients}`, the bytes of every process's GPU
  buffers, read along with the processes (so ask for some). It comes from the DRM
  `fdinfo` of each open client, counted once by its `drm-client-id` and device
  however many descriptors are on it. The kernel gives sizes and not which buffers
  they are, so buffers two clients share can't be matched up and the total is an
  **estimate between two bounds**: `at_least` is every client's private memory plus
  the largest client's shared memory, and `at_most` adds every client's shared
  memory. `at_least` is right when one client has every shared buffer, as the
  compositor does. Absent where the driver doesn't say (nothing is guessed, and it's
  never 0 for that). Memory allocated only on the Pi's display device (vc4), which
  has no such counter, isn't in it; the display's buffers are, as the GPU opens them.
- `volumes`: `{mount, total, available, used}` for `/` and `/data` (statvfs).
- `disks`: `{name, read_rate, write_rate, busy, wait_ms, read_total, written_total}` for
  whole disks (`mmcblk0`, `vda`; not partitions, RAM disks or loops), in bytes
  (`/proc/diskstats`). `busy` is the share of the time (0 to 1) the disk had anything to
  do, and `wait_ms` how long a read or write took on average, queueing included. An SD
  card near 1 can't keep up; an SSD, which does many things at once, may still.
- `database`: `{busy, store_busy, readers_busy, reads, writes, waiting, read_rate?,
  write_rate?}`, how busy dbd was, from its `load` method; absent when it hasn't answered
  within 250 ms, or has only just begun to. `store_busy` is the share of the time its one
  writing thread worked, `readers_busy` that of its reading threads together, and `busy`
  the larger: near 1, requests wait, and `waiting` were when it was asked. `reads` and
  `writes` are requests a second, and the rates the bytes a second the kernel says dbd
  had the disk read and write (absent on a kernel that doesn't count them).
- `battery`: `{percent, state, plugged_in, secs_left?, watts?, health?, cycles?}`, or
  absent on a device without one (`/sys/class/power_supply`; a mouse's or a headset's own
  isn't it). `state` is `charging`, `discharging`, `full`, `not_charging` (plugged in, and
  held where it is) or `unknown`. `secs_left` is until it's empty, or full when charging,
  at the present rate, `watts` that rate, and `health` (0 to 1) what it holds when full of
  what it did when new. Several batteries count as one. What a battery doesn't say is
  absent.
- `net`: `{name, rx_rate, tx_rate, rx_total, tx_total}` per interface but
  loopback (`/proc/net/dev`).
- `processes`: `{pid, name, app?, cpu, memory, threads, gpu_memory?}`. `name` is the
  program's file name; an `app-host` also carries its `app` id. Nothing else
  from a command line is sent. `cpu` is in cores (1.0 is one core kept busy), and
  `memory` is resident bytes. `gpu_memory` is `{total, shared, resident?}` in bytes,
  its DRM clients added up; `shared` buffers (a web page's frames, the display's) are in
  `total` and count in each process that has them, so adding up the processes counts
  them more than once. V3D's `resident` leaves out imported buffers. Absent for a
  process without the GPU open, and where `gpu.memory` is.

**The battery.** Follow `battery` rather than `watch` for the battery alone: sysmond reads
it when the kernel says a power supply changed, and once a minute as its charge creeps.
Without a battery it says so once, and reads nothing until one appears. The top bar
follows it: an icon and the percentage, red from 20% and filled red from 10% unless plugged
in, and a press opens Activity Monitor, which has the rest. `osctl battery` prints it.

**Background work.** A service doing slow work for apps (an import, a mail sync,
loading pictures) publishes `{service, id, title, progress?, ended?}` on
`activity.<service>` when it starts, as it goes (at most every 250 ms) and with
`ended: true` when it stops. Only services and tools may publish there.
`bus_client::activity::follow` does this from a service's own `watch` channel
of status. sysmond follows `activity.*`, sets `service` to the name the
publisher holds, forgets a job not heard of for ten minutes, and lists what's
running for `activity`, oldest first; Activity Monitor shows it on its
Activity tab. importd, maild (syncs and web pictures), feedd, jellyfind and
backupd (drive and offsite) publish. It's for showing only: nothing here
cancels work.

`sysmond --fake` serves a pretend Pi 4 whose numbers move, for a computer without
`/proc`; `--root DIR` reads a directory laid out like `/`.

## perm: permissions

`permd` keeps the grants and the audit log, and asks the user through the
compositor's trusted prompt.

| method | params | result | who |
| --- | --- | --- | --- |
| `grants` | `{app?}` | `{version, grants}` | anyone; an app sees its own |
| `request` | `{rules, reason?}` | `{granted}` | apps: prompts the user |
| `grant` | `{app, rules}` | the new grants | managers |
| `revoke` | `{ids}` or `{app}` | what was revoked | managers |
| `audit` | `{limit?}` | the log, newest first | managers |

A rule is a data rule, `{"type": "Note", "access": ["read", "write",
"create"], "filter": {...}}`, or a capability, `{"capability": "network"}`
(also `clipboard`, `permissions`, `storage`, `service:NAME`). Managers are
system services, tools and apps with `permissions`. permd publishes the whole
table on `perm.grants` whenever it changes; dbd, the broker and the compositor
follow it, so a revocation takes effect at once.

An app's manifest lists the rules it's granted when installed; `osctl perm
list`, `grant`, `revoke` and `audit` manage them by hand.

## secrets

`secretsd` keeps secrets for whoever stored them, encrypted at rest. Only
services and apps may keep secrets (each sees only its own).

| method | params | result |
| --- | --- | --- |
| `put` | `{name, value}` | null |
| `get` | `{name}` | `{value}` |
| `delete` | `{name}` | null |
| `list` | none | `{names}` |

## passwords: the password vault

`passwordsd` keeps website logins (#780). Each is sealed under a random vault
key, which is kept wrapped under a key from the person's passphrase (Argon2id)
and held in memory only while the vault is unlocked. It starts locked, and
`lock` drops the key. Locked, everything but `status`, `lock`, `setup` and
`unlock` answers `locked`. After three wrong passphrases in a row, each more
try waits twice as long as the last (`try_later`), up to five minutes.

Who may do what is decided by passwordsd itself: the Passwords app
(`org.moxon-os.passwords`, with `service:passwords`) manages logins; Web
(browser-host) reads and saves only the logins of an origin it names; the
compositor's prompt and tools give the passphrase; anyone may ask for the
`status` and `lock` it. Other apps are refused even if granted the service, and
nothing but the Passwords app and Web sees a password.

| method | params | result | who |
| --- | --- | --- | --- |
| `status` | none | `{set_up, locked, can_reset}` | anyone |
| `lock` | none | null | anyone |
| `setup` | `{passphrase}` | null; unlocked | compositor, tools |
| `unlock` | `{passphrase}` | null | compositor, tools |
| `change_passphrase` | `{old, new}` | null | compositor, tools |
| `reset_passphrase` | `{recovery_code, new}` | null; unlocked | compositor, tools |
| `set_reset_key` | `{key}` | null | backupd |
| `list` | none | `{entries}`: `{id, title, origins, username, modified, last_used?}` by title | Passwords app, compositor, tools |
| `matches` | `{origin}` | `{entries, related?}`: those for exactly that origin, and those for another address of its site | Passwords app, Web |
| `get` | `{id, origin?, related?}` | the login, with `password`, `notes` and `otp?` | Passwords app; Web with the page's `origin` |
| `put` | `{id?, title, origins, username, password, notes, otp?, origin?}` | `{id}` | Passwords app; Web with the page's `origin` |
| `delete` | `{id}` | null | Passwords app |
| `import` | `{logins, replace?, preview?}` | `{added, updated, same, older, unsure, refused}` | Passwords app |
| `restore` | `{file}` | `{brought_back, other_vault}` | backupd |

The passphrase is typed in the compositor's trusted prompt: the Passwords app
(or Web) calls the compositor's `ask_passphrase` (`{setup?}`), and the
compositor sends what was typed to `setup` or `unlock` itself, asking again in
the same prompt when it's wrong; the asker hears only `{unlocked}`. The vault
locks when the display goes to sleep and after an hour unused (`status` and
`lock` don't count as use).

`restore` takes a vault from a backup, still sealed, which backupd left in passwordsd's
directory. On a device with no logins it becomes the vault, locked, with the passphrase
it had. Into the same vault it adds the logins that are missing, the newer of two
versions of one staying, and keeps the current passphrase. If the device has logins in
another vault, it changes nothing (`other_vault`).

A forgotten passphrase is reset with the backup recovery code: "Forgot It…" in the
prompt asks for its twelve words and a new passphrase (`reset_passphrase`; `wrong_code`,
or `no_code` if none can). The vault key is sealed to a public key that comes from the
code (`docs/backup-encryption.md`), which backupd gives passwordsd (`set_reset_key`) at
setup, and it counts from when the vault is next unlocked. Nothing on the device can
open it without the code. `can_reset` in `status` says whether there is one.

`import` takes logins from another password manager's export (which the Passwords app
reads), all in one write. Each is `{title, origins, username, password, notes, otp?,
modified?}`. One the vault has (the same username for one of the same origins, or the
same title where neither has an origin) isn't added again: it gains the origins, notes
and one-time-code setup it lacked, and of two passwords the one changed last stays.
If the export doesn't say when (no `modified`), the vault's stays unless `replace`, and
its title is in `unsure`. `older` has the titles whose password here is newer, and
`refused` those that can't be kept, with why. `preview` changes nothing and answers the
same.

A login saved for another address of a page's site (`google.com` on
`accounts.google.com`) is in `related`, and Web gets it only with `related: true`,
once the person has agreed. A site is what's registered under a suffix of the public
suffix list, so neighbours under `co.uk` or `github.io` aren't one, and neither are IP
addresses or local names. A page that isn't https has no `related` logins.

Origins are `scheme://host[:port]` (`http` or `https`), and a whole URL is cut
down to one. From Web, `put` without an `id` saves a login for its `origin`
only; with an `id`, it changes only the username and password of a login
already for that origin. `osctl passwords (status | setup | unlock | lock |
passphrase | list)` reads passphrases from standard input and never prints a
password.

## pty: terminals

`ptyd` runs shells on pseudo-terminals and parses their output into screens.
Apps need `service:pty`.

| method | params | result |
| --- | --- | --- |
| `open` | `{cols, rows}`, streamed | `{event: "opened", id}`, then `title` and `exited` events |
| `attach` | `{id}`, streamed | screen frames |
| `write` | `{id, data}` | null |
| `resize` | `{id, cols, rows}` | null |

An app usually opens a session and shows it with a `terminal` node, which the
compositor attaches to itself; the app never sees the screen.

## web: pages

`browser-host` runs Servo and draws web pages. Apps need `service:web`; it
fetches pages itself, so they need no network grant.

| method | params | result |
| --- | --- | --- |
| `open` | `{url?}`, streamed | `{event: "opened", id}`, then `url`, `title`, `load` (`started`, `parsed`, `complete`), `history` (`{back, forward}`), `no_room` (it was let go while hidden, and there isn't memory to load it again: `reload` tries), `stopped` (it took too much memory: `reload` loads it again) and `crashed` events |
| `navigate` | `{id, url}` | null (an address without a scheme gets `https://`) |
| `back`, `forward`, `reload` | `{id}` | null |
| `logins` | `{id, unlock?}` | `{origin?, form, locked, logins: [{id, title, username, site?}]}`: the vault's logins for the page's origin, then those for other addresses of its site (`site` says which), and whether it has a field to fill; `unlock` asks for the passphrase first |
| `fill` | `{id, login, related?}` | `{fields}`: how many fields of the page's sign-in form it filled |

Saved passwords go from the vault (passwordsd) into the page through
browser-host, never through the app: the origin is browser-host's own for the
page, and the app sees titles and usernames only. A fill runs only when asked,
in the top-level page, and only for a login saved for that origin, or for another
address of its site when `related` says the person agreed.

An app shows a page with a `surface` node (`service: "web"`, `id`); cancelling
`open` closes the page. A page belongs to whoever opened it. At most 8 are open.
Servo can't interrupt a closed page's script, so if browser-host is still busy
about 20 seconds after the last page closed, it exits and session starts it
again (which forgets the cookies, kept only in memory).

### Surfaces

A `surface` node shows pixels another process draws. The compositor attaches to
the session as the node's app and gets frames and sends input itself, so they
never pass through the app. Every surface service has these methods:

| method | params | result |
| --- | --- | --- |
| `attach` | `{id, width, height, scale}`, streamed | `{part: "buffers", width, height, stride, count}` with `count` shared-memory descriptors, then `{part: "frame", buffer, seq}` per frame |
| `resize` | `{id, width, height, scale}` | null; new buffers come on the attachment |
| `release` | `{id, buffer, seq}` | null: the frame is copied out, draw into the buffer again |
| `input` | `{id, event}` | null |

Sizes and positions are in the surface's pixels; `scale` is how many make one of
the screen's logical pixels (a page's CSS pixel). Buffers are 8-bit RGBA, top row
first. Input events: `move {x, y}`, `button {x, y, button, pressed}`, `wheel {x,
y, dx, dy, mods}` (positive `dy` goes down the page), `key {key, pressed, mods}`
(`key` as the web's `KeyboardEvent.key`; a held key is pressed again as it repeats,
and is always let go, just before `focus` goes if it's still down), `focus {on}` and `edit {action,
text}`. `mods` are the modifier keys held: `{shift?, ctrl?, alt?, logo?}`. An `edit` is the person's Copy, Cut, Paste or Select All (`action`
`copy`, `cut`, `paste`, `select_all`), from Command or Ctrl with C, X, V or A
or from the Edit menu, sent to `web` surfaces instead of those keys; a paste
carries the clipboard's `text`, so the service never reads the clipboard
itself. A service puts text it copied or cut on the clipboard with a
`{part: "clipboard", text}` on the attachment. Only a system
service may act for an app (`as`, an app id or `conn:N` for a tool's connection).
An app can also draw a surface itself: a `surface` node with an `id` and no
`service`. It has no name on the bus to attach to, so it goes to the compositor:

| method | params | result |
| --- | --- | --- |
| `offer_surface` | `{id}`, streamed | what happens to it: `{kind: "size", width, height, scale}` once a node shows it and when that changes, `{kind: "visible", visible}`, `{kind: "input", event}` |
| `draw_surface` | `{id, width, height}` with a shared-memory descriptor | null, once the frame is copied out and the memory may be drawn into again. It's stretched to the node's size: on a Pi 4, by the display hardware while the frames keep coming (10 or more a second), are opaque, and have nothing over them, so a small frame shown big costs no more |

app-host does this for apps: `ownSurface(name, onEvent)` in the SDK, `surface` and
`draw` in `sdk/wit/app.wit` for WebAssembly. It adds a `{kind: "drawn"}` event
when it's time for the next frame. At most 16 are offered at once.

A `surface` node with `input: false` takes none of this: the pointer, the wheel
and the keys go to what's under it (a PDF page lets its list scroll).

## pdf: documents on screen

`pdfd` draws a `Document`'s pages. Apps need `service:pdf` (the Reader has
it). It reads the document from db as the app that asked, so an app opens only
a document it may read: the Reader may read only those session opened in it.

| method | params | result |
| --- | --- | --- |
| `open` | `{doc}`, streamed | `{event: "opened", id, pages, sizes}`, then `failed` (`{page, reason}`) and `crashed` (`{reason}`) events; or `locked` or `unreadable` |

`sizes` lists the pages' sizes in points as runs, `{width, height, count}`, in
order. Each page is a surface of its own: show page `n` (from 1) in a `surface`
node with `service: "pdf"` and `id: "<id>/<n>"`. A page is drawn to fit the
surface, centred on white, and drawn again on `resize`; it has one buffer, and
`input` does nothing yet. Cancelling `open` closes the document and ends its
pages' attachments. A session belongs to whoever opened it. At most 8 documents
are open, 16 pages of one attached, and the pages attached share 256 MB of
buffers (`limit_exceeded` past that).

Each document is read by a `pdf-worker` of its own, sandboxed as importd's
reader is (384 MB, 20 s a page). A page that crashes it or takes too long fails
alone (`failed`) and the worker starts again; three in a row close the document
(`crashed`). Pages drawn are kept (64 MB in all), so scrolling back costs
nothing. `osctl pdf render DOC PAGES [--width W[,W2...]] [--height H] [--out FILE.png]`
draws pages (`3`, `1-14`, `1,5`) the same way, in one document as the Reader does,
and says how long each took; further widths resize each page as zooming does, and
`--hold SECS` keeps them all attached that long, to look at pdfd's memory.

## print: printers and print jobs

`printd` finds the AirPrint and IPP Everywhere printers on the network and prints
`Document`s (PDFs) and `Image`s (JPEG and PNG, filling a page) on them. Apps need
`service:print`, and print with `ask`: printd reads the document from db as the app,
so an app prints only what it may read, then the compositor shows the user the print
dialog, where no app can draw or press. What they choose there is what prints, and the
app hears only the job's id. It can quit once the job is in the queue. What isn't a
document yet (`page`) the user may save as a PDF there instead of printing it.

| method | params | result |
| --- | --- | --- |
| `printers` | none | `{printers, missingDefault?}`: each `{id, name, model?, place?, uri, color?, duplex?, usable, default}`. Takes about 2 s, unless it looked in the last 10 |
| `printer` | `{printer?}` | what that printer can do and how it is: `{id, name, color, sides, copies, paper, loaded, usual?, stopped, problems}` |
| `ask` | `{doc}` or `{page}` | `{job}` once the user has pressed Print, `{saved: true}` once a `page` they chose to save is stored (`not_saved` if it couldn't be), or `{}` if they cancelled. One dialog for each app at a time (`limit_exceeded`) |
| `print` | not for apps (`permission_denied`): `{doc, printer?, pages?, copies?, sides?, color?, paper?, dpi?}` | `{job}`, once it's in the queue |
| `jobs` | none | `{jobs}`, oldest first |
| `watch` | none, streamed | `{jobs}` now and at each change |
| `cancel` | `{job}` | none |

`printer` is an `id` from `printers`; left out, it's the default printer: the one the
`print.default` setting names (`{id, name}`), or with no such setting the only one
there is. The dialog starts with it too. `pages` is `[first, last]`, `sides` is `one`, `long` or `short`, and `paper` a
PWG name (`iso_a4_210x297mm`). What's left out suits the printer. An app can't give an
address of its own, only a printer printd found (`no_printer` otherwise); a tool may.

A job is `{id, title, app?, printer, printerName, state, pages, sent, problem?, error?,
created}`. Its `state` goes from `waiting` to `sending`, `printing` (the printer has all
of it) and `done`, or ends as `cancelled` or `failed`, with `error` saying why.
`problem` says in words what holds it up for now (`out of paper`, `paper is jammed`): it
waits for as long as that takes. A printer that says nothing for 2 minutes fails it. An
app sees and cancels only its own jobs, unless it has the `printers` capability
(Settings), which is everyone's. Each printer does one job at a time, at most 2
are drawn at once, 50 wait, and the last 20 finished are listed. Jobs don't outlast
printd.

`page` is for what has no pages of its own, an email or a note: `{title, heading?, html?,
images?, firstParty?, text?, font?, table?}`. `html` is a tree, as an `html` node's `doc` is, and
`images` its pictures' blobs by name, read as the app (one it can't read is a box);
without `html`, `text` is printed, in `font` (`sans`, `serif` or `mono`). `heading`, if
given, prints the title and its lines (`{label, text}`) above. printd hands it all to a
`page-worker` of its own, sandboxed like `pdf-worker`, which lays it out with the fonts
and layout the compositor uses, splits it between lines, pictures and table rows, numbers
the pages if there are several, and writes a PDF with its text as text. The dialog counts
Letter pages; for other paper it's split again, unless a range of pages was chosen. It
must take under 60 s and 1,000 pages (`unprintable` otherwise). Web and mail links
(`http`, `https` and `mailto`) can be clicked in the PDF, over what's drawn of them: at
most 5,000 of them, of 4,096 bytes each; other links, and those to a place in the page,
are left out.

`table` is a spreadsheet's, in place of `html` and `text`, with no `heading`: `{columns,
rows, rowHeight, tallRows?, textSize, headRows?, headColumns?, fitWidth?, sideways?, cells,
drawings?}`.
`columns` are their widths, and lengths are CSS pixels. `tallRows` are those of another
height, `{row, height}`, for text with a `\n` between its lines. A cell is `{row, column, text?,
span?, align?, bold?, italic?, color?, fill?, borders?}`; its text may go across `span` columns.
Its pages go down, then across, with the first `headRows` and `headColumns` on each
(unless those would take half a page). `fitWidth` makes a wide one smaller instead, and
`sideways` turns the paper. `borders` are lines at a cell's sides, `{top?, right?, bottom?,
left?}`, each `{width, color?}`. At most 300,000 cells. `drawings` lie over the cells, such
as charts: `{x, y, w, h, shapes, words}`, from the table's top left. A shape is `{d, fill?,
stroke?}` with SVG path data in `d`, and words are `{x, y, w, text, size, align?, bold?,
color?}`, both from the drawing's own top left. Pages are split beside a drawing, not
through it, if it fits on one.

For a `page`, the dialog offers Save as PDF beside the printers, also while they're
looked for and when there are none or one doesn't answer. It's for Letter, A4 or Legal
paper, and always all the pages. printd sends the PDF to importd's `save_pdf`, which makes
the same `Document` of it as of an imported file, with its thumbnail and page text; its
`source.from` is the app's name. The app isn't told which document that is, and needs no
grant for `Document`s, nor gets one.

A page that fits the paper keeps its size, a bigger one is shrunk inside the margins,
and a landscape one is turned. Each page goes to the printer as PWG raster while a
`pdf-worker` draws it, so a job is never held whole. A printer that doesn't take PWG
raster, or only offers `ipps://`, is listed but isn't `usable` yet.

`osctl print DOC [--printer NAME]` prints one and follows it to the end; also
`--pages 2-5`, `--copies N`, `--sides one|long|short`, `--color yes|no`, `--media NAME`
and `--dpi N`. `--out FILE.pwg` asks the printer but writes the job to a file instead.
`osctl print jobs`, `osctl print cancel JOB` and `osctl print default [NAME|none]` do
the rest. `osctl printers` looks for `_ipp._tcp` and `_ipps._tcp` over Bonjour
(`crates/mdns`) by itself, without printd, and lists each printer's address and formats.

## video: videos on screen

`videod` plays a `Video`'s H.264 stream into a surface, decoded by the device's
hardware (or by the processor, on a PC whose graphics can't, in an image with FFmpeg). Apps need `service:video` (the Videos app has it). It reads the video
from db as the app that asked, so an app plays only a video it may read.

| method | params | result |
| --- | --- | --- |
| `open` | `{doc}`, streamed | `{event: "opened", id, width, height, frameRate, frames}`, then `position` (`{frame, playing}`), `ended` and `failed` (`{reason}`) events; or `unreadable`, `no_decoder` or `limit_exceeded` |
| `play` | `{id}` | null |
| `pause` | `{id}` | null |
| `seek` | `{id, frame, exact?}` | null: go to the keyframe at or before `frame` (from 0), or if `exact` to `frame` itself, playing or paused as before |
| `decodes` | none | `{h264?, hevc?}`, each `{width, height, ten_bit, large_rate}`: the most this device's decoder takes; one it doesn't decode is left out |
| `describe` | `{doc}` | `{container?, duration?, size?, bitrate?, picture?: {codec?, profile?, bitDepth?, width?, height?, frameRate?, range?}, sound: [{language?, codec?, channels?, title?}], subtitles: [...]}`: what the file holds, read from its header; it needs no decoder |
| `cut_points` | `{doc}` | `{frame_rate, frames, points, exact}`: the frames it can be cut at (its keyframes), and whether any other will do too; it needs no decoder. `not_cuttable` if it isn't H.264 in an MP4 file |
| `cut` | `{doc, title, parts: [{from, to, speed?, fade_in?, fade_out?}], covers?: [{from, to, x, y, w, h, kind}], overlays?: [{from, to, x, y, blob}], cards?: [{before, frames, blob, fade_in?, fade_out?}]}` | `{doc}`: a new `Video` made of those frames, once it's stored; or `no_space` |
| `probe` | none, with the file as a descriptor | `{width?, height?, frameRate, frames, duration?, sound, poster}`, with a JPEG poster as a descriptor when `poster`; for services only |

Show the picture in a `surface` node with `service: "video"` and the session's
`id`. A video opens paused on its first frame. `position` says which frame is
showing and whether it's playing: after each play and pause, when a seek lands
(the frame it landed on), at the end, and every quarter of a second while
playing, so a player's slider can follow it without a clock of its own. At the
last frame it sends `ended` and pauses there. Cancelling `open` closes the
video. At most 2 videos play at once, for every app together (the decoder's
memory): close one before opening the next. A container's sound plays through
audiod (above), and frames are shown by its clock.

`cut` copies the coded pictures and sound of the parts asked for, so nothing is lost and
it takes about as long as copying the file; each part goes from one cut point up to
another, or to the end (`frames`), and they're in order and apart. If `cut_points` says
`exact`, a part can start and end at any frame: the pictures from its start up to the next
keyframe are decoded and coded again (`crates/h264-encoder`, the Pi's video hardware for
now), which takes one of the two places for videos while it lasts, so it's
`limit_exceeded` when both are taken. `covers` (also only with `exact`) are boxes to hide
for some frames of the original, their places and sizes parts of the picture's (0 to 1):
`fill` leaves nothing of what was there, `blur` only coarse averages. They're worked into
the pictures, and all from the first covered up to the next keyframe are coded again, as
those after a cover are coded by what was under it. `overlays` are PNGs the app may read,
laid over the picture pixel for pixel, their top left at `x`, `y`: captions are drawn by the
app that way (`exportCanvas`). At most 1000, and 64 MB of them. `cards` (at most 100, also
only with `exact`) are PNGs shown by themselves for `frames` frames, with no sound, before
part `before`, or after the last: titles, say. A part or a card with `fade_in` or `fade_out`
(also only with `exact`) comes up from black over that many frames of the new video, or goes
to it at its end: the picture, not the sound. A part with a
`speed` (2 to 64, only with `exact`) is that many times faster: one picture in so many is
kept, and none of its sound. The app needs
`create` access to `Video`: the new one is made as the app. One video is cut at a time,
the rest wait. The MP4 reading and writing is `crates/mp4`.

`describe` answers in codes (`hevc`, `mkv`, `eng`) and leaves out what isn't known.
The `jellyfin` service has a `describe` too, `{item}`, with the same answer for a
film on the server.

## session

`session` starts and supervises the services and runs each app in its own
sandboxed `app-host`.

| method | params | result | who |
| --- | --- | --- | --- |
| `launch` | `{app}` | null; a running app starts again, except when an app asks: then its window comes forward (restored if minimized, on its workspace) if the asking app is on top, and it's never restarted | system, and apps with `service:session` |
| `stop` | `{app}` | null | system |
| `apps` | none | the running apps | system |
| `info` | none | version, hostname, kernel, machine, uptime, services | apps with `service:session` |
| `about` | none | session's build stamp; each system binary's path, size, file time and build stamp; the third-party crates (from Cargo.lock); the displays plugged in (from /sys/class/drm, named from their EDID) | apps with `service:session` |
| `open` | `{doc}` | `{app}` | system, tools, and apps with `service:session` |
| `open_url` | `{url, app?}` | `{app}` | system, tools, and apps with `service:session` |
| `windows` | `{workspace, windows}`: each app window's app, place, size and state, bottom to top | null | the compositor |
| `saved_windows` | none | the same, as last reported: the windows of the apps session is starting again | the compositor |
| `suspend` | `{lid_closed, wake_after}` or none | `{secs, timed}`: how long it slept, and whether `wake_after` seconds being up woke it, once the device is awake again; `unavailable` where it can't sleep, and for 5 s after waking | system |
| `kept` | none | `{windows}`: what each window the app had before a restart kept (`keep_window`), in the order they opened, null for nothing; once, and empty unless session started the app again after a restart | apps with `service:session` |
| `opens` | none, streamed | `{doc, type}` per document opened in the app, `{url}` per address | apps with `service:session` |

Every binary that uses the bus carries a build stamp, `{version, branch, commit,
committed}`, in an ELF section of its own (`.moxon_build`, see
`crates/protocol/src/build.rs`), which `about` reads off disk without running
it. A device build gets the branch and commit from `build-stamp.env`, which
`tools/_vm.sh` writes beside the source it syncs to the build VM.

Apps with windows open when session, the compositor or the device restarts are
started again, and their windows open where they were: same place, size,
workspace and order, maximized or minimized as before. The app itself starts
afresh, showing what it shows whenever it starts. session keeps the
compositor's last `windows` report in `/data/session/windows.json` (or where
session.conf's `windows PATH` line says). If session or the compositor dies
within a minute of starting them, they stay closed the next time.

`open` shows a document in the app whose manifest lists its type in `opens`
(the first by app id, if several do), and starts the app if it isn't running.
An app may open only a document it can read itself. The app is granted read
access to that one document (`{"type": T, "access": ["read"], "filter": {"$id":
DOC}}`, in the audit log like any grant), so the Reader needs no standing grant
to read every PDF. It keeps its access to the 500 documents opened in it last;
opening an older one grants it again. The app hears of each document on its
`opens` stream; those opened before it listens wait for it (at most 16).

`open_url` shows an `https:` or `http:` address in the app whose manifest lists
its scheme in `schemes` (the Web app: `"schemes": ["https", "http"]`), in the
same way, with no grant. With `app` it opens in that app instead, which must list
the scheme too: Mail opens links in Web Lite so, if the user chose that. Feeds opens items' pages in Web with it. It also
takes a Settings section, `settings:` and its name (`settings:bluetooth`),
which opens in Settings (`"schemes": ["settings"]`): help pages link to them. A `mailto:`
address starts a message in Mail, which isn't sent until the user sends it.

`osctl app install DIR`, `list`, `launch ID`, `stop ID` and `open DOC` use these.

## compositor: windows, widgets and styles

The compositor owns the screen and input. Apps describe their windows as a tree
of nodes; the compositor lays them out, draws them and drives the widgets
itself, so typing, scrolling and dragging never wait on an app.

| method | params | result |
| --- | --- | --- |
| `open_window` | `{title, width?, height?, style?, floating?, widget?, x?, y?, on_top?}`, streamed | `{kind: "opened", window, width, height, style_errors?}`, then the window's events |
| `commit` | `{window, ops}` | null, or `{style_errors: [{node, errors}]}` if a node's `style` has mistakes |
| `answer_close` | `{window, answer}`: `holding` or `refuse` | null: what the app does about a `close` event, other than closing the window |
| `get_clipboard` | none | `{text, doc?, html?, image?, files?}` (needs `clipboard`) |
| `set_clipboard` | `{text, doc?, html?, image?, files?}` (`files`: `{name, mime, size, blob}` each, at most 100) | null |
| `activate` | `{app}` | null: raises the app's window (or launches it) and hides the assistant's floating window. Only the assistant (`org.moxon-os.assistant`) may ask |
| `keep_window` | `{window, state}` | null; keeps a string (at most 8 KB; null for none) of what one of the app's own windows is showing, for `session`'s `kept` to hand back after a restart. The SDK's `openWindow({keep})` and `windowsKept()` |
| `full_screen` | `{window, on}` | `{full_screen}`: whether the asking app's own window now fills the screen, below. The SDK's `setFullScreen` |
| `raise_app` | `{app, asker}` | `{raised}`: brings a running app's window forward for app `asker`, if `asker`'s window is on top. Never launches it. Only `session` may ask, when an app `launch`es one that's running |
| `window_actions` | none | `{window?, title, actions: [{action, label, keys?, enabled}]}`: what the app of the window behind the assistant does there. Only the assistant may ask |
| `run_action` | `{window, action}` | `{action, by}`: hides the assistant and has that window's app do one of its actions (`by` is `app`, or `none` if it can't now). Only the assistant may ask |
| `describe_keymap` | `{name, value?}` | `{mod_key, sys_key, shipped, actions: [{action, label, kind, app?, keys, defaults}]}`: every action with its keys (`{chord, label, context, from}`) in a keymap profile (see [keymap.md](keymap.md#profiles)). Only Settings and tools may ask |
| `capture_chord` | `{window}` | `{chord?}`, once keys with Mod, Sys or Alt are pressed in the asking app's window `window`; they do nothing else. None after Escape or a click. Only Settings may ask |
| `watch_devices` (streamed) | `{window}` | `{kind: "devices", devices: [{id, name}]}`, the keyboards and macro pads plugged in, now and as they change; and while the asking app's window `window` is on top, `{kind: "pressed", device, button}` for a pad's button, which does nothing else. Only Settings may ask |
| `screen` | none | `{width, height, workspace, workspaces}` |
| `gpu_memory` | none | `{total, windows, images, text, effects, surfaces, display, aliases, aliases_claim}`: the GPU memory the compositor holds, below |
| `check_style` | `{css}` | `{error?, errors?}`: each mistake as `{line, col, message}`, `error` the first |
| `set_style` | `{window, style?}` | as `check_style`: one of the sender's windows restyles at once with `style` in place of the sheet it opened with (none: the system's alone) |
| `system_style` | none | `{css, fonts}`: the built-in system sheet, and the font families installed |
| `prompt` | for permd only | the user's answer |
| `ask_computer` | for computersd only: `{name, permission}` | `{allow}`: whether the user lets another of their computers do what it asks. Cancelling the request takes the prompt down |
| `ask_print` | for printd only: `{name, title, pages?, can_save?}` | `{chosen?}`: the printer, pages, copies, sides, colour and paper the user picked in the print dialog; or `{save?}`: the `{paper}` to save a PDF for, offered if `can_save`. Cancelling the request takes the dialog down |

**Full screen.** `full_screen` has an app's window fill the whole screen, with no title
bar and no top bar. It's granted only to the window on top, within three seconds of a
key or press of the user's meant for it, so an app can't cover the screen by itself; the
answer says whether it was. The window hears `{kind: "fullscreen", on}` and `resized`, and
a note says how to leave for a few seconds. It ends, the window going back where it was,
when the app asks, when the user presses Escape (the app doesn't hear that one, and
can't ask again until the user does something else), when anything else comes to the
front (another window, the assistant, a prompt of the system's), or when the window
closes, is minimized or is on another workspace. Maximizing or tiling it by the keys
puts it back first. After a restart of the desktop it opens where it was before. While
it lasts, the pointer hides after lying still for three seconds, and the window
hears `{kind: "pointer", shown}` then and when it's back: controls can come and go with
it. In the SDK, `setFullScreen`, `onFullScreen` and `onPointer`. A video with nothing
but black (`#000000`) round it then goes to the display alone, without the desktop's
planes (see [spikes.md](spikes.md)); anything drawn over it brings them back.

`gpu_memory` is the compositor's own count, in bytes, made about once a second:
`windows` (the buffers windows are drawn into), `images` (pictures uploaded),
`text` (glyph atlases, large glyphs' curves and curves kept as pixels), `effects`
(groups and windows with effects, shader nodes, the desktop's gradient kept as a
picture), `surfaces` (frames shared by services, and video converted to RGB) and
`display` (the buffers the display shows, on every plane). No buffer is in two of
them, and `total` is their sum. The `surfaces` are the service's memory too. It's less
than the kernel's figure for the process (`sysmon`'s `gpu_memory`), which has the
driver's padding, copies and small buffers. `aliases` are parts of the display's
buffers imported again to draw only what changed: they take no memory and aren't in
`total`, but V3D's driver counts each as its whole buffer, `aliases_claim` in all, and
refuses to allocate past half the RAM. Asking draws nothing.

The clipboard holds one item in the forms it was copied in. `text` is always
there (empty for a picture with no words), so a target that takes only text
still gets something; `html` is the same as styled text, and `image` is a
picture by reference, `{blob, mime, width, height}`: the blob's SHA-256 (db
must already hold it), and `image/png`, `image/jpeg`, `image/gif` or
`image/webp`. Text and HTML are at most 8 MB each. A paste event carries every
form, and a target takes the best it understands. Pasting a picture gives the
app its blob's hash, which lets it refer to the blob from its own documents (and
so read it): the person chose to paste it there.

A window lasts as long as its `open_window` request. Its events are `event`
(a node the app listens to was clicked, changed, submitted ...), `resized` and
`close`. Mistakes in a `style` don't fail `open_window`: each leaves out only
what it's in (see [Mistakes](#mistakes)) and comes back in `style_errors` with its
line and column. The SDK logs each as a warning in the app's log.

`close` means the user closed the window, or with `quit: true` quit the app, all of
whose windows are asked. The app closes the window by cancelling its `open_window`,
or sends `answer_close`: `holding` while it asks the user something, for as long as
that takes, or `refuse`. If it does none of these in time (the setting
`window.close_grace_ms`, 1000 without it), the compositor closes the window, and has
`session` stop the app if that was its last.

A `floating` window (the assistant's) has no title bar, sits centred near the
top of the screen and opens hidden, sending `hidden`. The launch key
(Command-Space, or Ctrl-Alt-Space) shows it above everything with its first text
field focused, sending `shown`; Escape, the launch key again or a press outside
it hides it again. It's never in the top bar's minimized windows or the switcher.

An `on_top` window stays above every other window, under the top bar, menus and
prompts. It's never the active window and the switcher doesn't visit it: keys, and
what acts on the active window, go to the topmost of the others.

A `widget` window is a desktop widget: no title bar or edges, on the desktop
under every app's window (a click doesn't raise it over them, and it never has
the keyboard), on every workspace, never minimized, maximized or in the
switcher. It opens at `x`, `y` (its top left corner, kept on the screen and
below the top bar), or near the top right without them, and is dragged by any
part that isn't a control. Its app hears `{kind: "moved", x, y}` once it has
opened, saying where it is, and after each drag. Each widget the user places is
a `Widget` document, `{app, kind, x, y, settings?}`: the Apps menu's Widgets
submenu lists the `widgets` of every app's manifest, and choosing one makes the
document (at the pointer, if the menu was opened on the desktop) and starts the
app if it has no window. The app opens a widget window for each of its own and
keeps `x` and `y` as it's moved; the SDK's `widgetHost` does all of that (see
[desktop widgets](sdk/desktop-widgets.md)).

**Ops** in a commit: `{op: "create", id, type, props}`, `{op: "set", id,
props}`, `{op: "insert", parent, child, index}`, `{op: "remove", parent,
child}`, `{op: "destroy", id}`, `{op: "listen", id, events}`. The app picks node
ids; node 1 is the window's content area. A commit is checked whole before any
of it applies.

**Node types**: primitives `group`, `rect`, `text`, `image`, `path`; containers
`vstack`, `hstack`, `toolbar`, `grid`, `split`, `scroll`, `dialog`; widgets
`label`, `button`, `checkbox`, `toggle`, `slider`, `select`, `menu`,
`text_field`, `text_area`, `vlist` (a virtual list), `terminal`, `graph` and
`html`. A `vlist`
with `reorder: true` lets its rows be dragged to new places: the compositor runs
the drag (a line where the row would drop, scrolling near the list's edges,
Escape to cancel) and sends one `reorder` event, `[from, to]`, on the drop.
A `magnifier` shows what's under its window on the screen, enlarged `zoom` times (a
whole number, 1 to 32, default 8), each pixel a hard-edged square; its middle shows
what's right under its middle. The app can't read what it shows. The pointer and
falling snow don't show in it. Open its window `on_top` (the SDK's `onTop`).

A `text_area` with a `rich` prop holds a document in place of plain text: styled
paragraphs, list markers and pictures, on pages with a `pages` prop. `rich` is a change,
`{rev, at, remove, insert, select?}`: paragraphs `at` to `at + remove` go and `insert`
come, in the document as it was after edit `rev`. Later edits are made again over it,
moved along by what it did to the text. The compositor makes the user's edits itself and
sends `edit`, `{at, remove, insert, rev, seen, look}` in characters, where `seen` counts
the changes it had made by then. Both sides must make an edit the same way:
`crates/ui/src/splices.json` and `crossings.json` hold cases that the
compositor's tests and Writer's both run. The other events are `select`, `paragraph`
(`{key, at}`: a list's or an indent's key, for the app to act on), `pages`
(`{page, pages}`) and `lost` (the change's `rev` is too old: send the whole document).
A run's `link` is the address it goes to: a PDF's reader can click it, and a click with
Command held sends `link` with it, for the app to open. How it looks is up to the app.
Other props are `typing` (the look of what's typed next), `zoom`, `highlight`, `marks`
(mistakes, underlined; the user's edits move them along until the app sets them again) and
`readOnly`. With a `mark_menu` prop (`true` at first), a secondary click on a mark selects it,
opens the text's menu and sends `mark`, `[from, to]`. The app answers by setting `mark_menu`
to `{at: [from, to], items}`, up to 20 labels that go at the top of that menu, and hears
`mark_menu`, `{at, item}`, if one is chosen. The SDK's `richText` wraps it.

Paragraphs with a `cell`, `{table, row, column}` (ids), are in a table. A cell's paragraphs
come one after the other, as do a row's, its cells in the order of the columns. The
`tables` prop says how each table looks, by its id: `{columns: [{id, w}], head, lines}`,
where `w` is a column's share of the width, and `head` makes the first row a heading that's
drawn again on each page the table goes on to. A row goes to the next page whole unless it's
taller than a page. An edit never joins two cells: one over several is an `edit` in each,
the last cell's first, with `more` on all but the last of them, and leaves the cells there,
empty. A table goes only if all of it is selected and more on both sides of it. A selection
over more than one cell takes in whole rows. `Tab` in a cell is a `paragraph` event.
Dragging the line between two columns sends `table`, `{table, columns}`, with their new
widths in px as `w`. They stay so until the app sets the table's columns.

A `graph` draws a history: one bar per number in `values` (0 to 1, oldest first,
at most 600), right-aligned in `count` slots, in `color` (the accent by default)
over its style's background; with `count` fixed it scrolls left as values are
added. It is 120 by 40 unless given a size.
An `html` node draws an HTML email or help page from `doc`, a simple HTML tree
that a sandboxed worker made with the `simplehtml` crate (no scripts, forms or
remote content). It's laid out at the node's width and is as tall as the page,
so put it in a `scroll`. Tab moves through its links, with a ring round the one
it's on; clicking a link, or Enter on it, sends a `link` event, `{href, index}`,
except a link to a `#name` in the page, which scrolls there. Its `images` prop
names the pictures the page shows by `cid:` (an email's inline parts): blob
hashes by Content-ID, matched ignoring case, fetched as the app like an
`image`'s. Each lays out at its own size once decoded; until then, and for
any it doesn't name, a faint box shows.
A `label` (or `text`) with `runs` instead of `text` is rich text: a list of
`{text, font, size, weight, italic, color}`, every key but `text` optional and
the label's own where left out (`font` a family name, `weight` `"bold"`,
`"normal"` or 100 to 900, `color` as for `color`). The runs read as one text,
wrapping together, and each row is as tall as its largest run. A label with
`truncate` draws its runs' text in its own style.
A `label` (or `text`) with `selectable: true` (and no `truncate`) can have its
text selected with the pointer and copied with Command-C, as an `html` page's
can; the compositor keeps the selection and draws it from `_sel` (boxes from
the node's top left), measured for `_sel_for` (its width and its text's
length; a page's width and number of runs), so resizing drops it.
A `label` (or `text`) with `stroke` (a colour) is outlined text: a line
`stroke_width` px wide (default 1, with `stroke_join` as for paths) round each
glyph, over it; with `color: "transparent"` only the outline is drawn. Outlined
text is always drawn from its glyphs' curves, each glyph's outline expanded once
for its size and kept, so zooming doesn't redo it.
`outlines` and `shadow` go behind a label's glyphs (and behind a path, below),
as on an old movie poster. `outlines` is a list of `{width, color}` bands,
innermost first, each `width` px out past the one inside it: `[{width: 4,
color: "#dc2626"}, {width: 6, color: "#fff"}, {width: 4, color: "#111"}]` rings
the text red, then white, then black. Each band is the glyph grown that far
with round corners, drawn back to front under the fill, so neighbouring
letters' outlines merge; a hole narrower than twice the reach (the middle of an
`o`) fills in. `shadow: {dx, dy, blur, spread, color}` draws a copy of the
glyphs and their outlines moved by `dx`, `dy` (px), grown by `spread`, in
`color` (default half-transparent black), its edges faded over `blur` px each
way (a box blur; 0 is a hard shadow): a drop shadow, or with no offset, a glow.
Each glyph's grown outline is made once for its size and kept, and the blur is
done as the curves are drawn, with nothing drawn offscreen. At most 16
outlines; widths, offsets and blurs at most 1000. Text with either is drawn
from its curves. A sheet can set them too, as `text-shadow` and `text-outline`
(see Style sheets); these props beat the sheet's.
An `image` shows the PNG or JPEG blob its `blob` prop names, fetched as the app
(so only one the app may read) and decoded once however many images show it;
setting `blob` to another hash shows that one (a card turned face up).
A `path` is a vector shape, filled: SVG path data in `d` (at most 256 KB), or
in a blob named by `blob` for big artwork (at most 4 MB, fetched as the app).
The GPU draws it straight from its curves (as it draws large text), so it's
sharp at any size, zoom or turn. A path unit is a pixel from the node's top
left, unless `view_box: [x, y, w, h]` names the part of path space to show:
that's scaled to fit the node, keeping its shape, and centred, as SVG's
`viewBox` does. `fill` is its colour (the text colour by default), or a CSS
gradient as a style sheet writes one (`linear-gradient(45deg, red,
var(--accent))`, or a `radial-`, `conic-` or `repeating-` one). A gradient is
laid out across the path's bounds (not the node's box), with its `px` as path
units, so it scales with the shape; one that isn't valid refuses the commit,
saying why. `fill_rule` is `nonzero` (the default) or `evenodd`. With `stroke` (a colour,
or a gradient across the same bounds)
it's outlined too, over the fill: `stroke_width` (path units, default 1),
`stroke_cap` (`butt`, `round` or `square`), `stroke_join` (`miter`, `round` or
`bevel`), `stroke_miter` (the miter limit, default 4), `stroke_dash` (on and off
lengths; an odd list goes round twice) and `stroke_dash_offset`. A stroke is
turned into an outline once for its path and style and kept, so panning and
zooming draw it again without redoing that. `stroke_width: 0` is a hairline,
a device pixel wide at any zoom (redone only when the zoom moves past a quarter
of an octave). With a stroke and no `fill`, or `fill: "none"`, it's only
outlined. `outlines` and `shadow` work as for a label, in path units: outlines
go round its fill (and its stroke's outer edge), or round its stroke when it's
only stroked. Unsized, it's as big as its
view box, or as the path from (0, 0). Path data that isn't valid, or makes more
than 50,000 curves, draws nothing: a commit sending it in `d` is refused, saying
why, and a bad blob is reported in an `error` event, `{message}`.

**Common props**: `x`, `y`, `w`, `h` (pixels, `"50%"` or `"fill"`), `grow`,
`min_w`/`min_h`/`max_w`/`max_h`, `padding` (one length, `[vertical, horizontal]`
or `[top, right, bottom, left]`), `gap` (a length: pixels, `"8px"` or
`"0.5rem"`, a rem being 16px), `align`, `justify`,
`wrap` (on a `vstack`, `hstack` or `toolbar`: children that don't fit go on
further lines, as CSS `flex-wrap: wrap` does, the lines placed as `align`
places children, so a stack that fits on one line looks the same either way),
`hidden`, `class` (style classes, separated by spaces), `force_state` (styled as
if in this state, `hover`, `active`, `focus`, `disabled`, `checked`, `selected`
or `odd`, and nothing more: no input or focus ring follows), `style` (a style
sheet for the node and everything in it, over the window's; null takes it away.
At most 64 nodes of a window may have one. The commit's result is
`{style_errors: [{node, errors}]}` if any has mistakes, each left out) and
`transition` (see [Transitions](#transitions)). Colour props
(`color`, `text_color`, `border_color`) take any colour a style sheet does (see
[Style sheets](#style-sheets)), or a style variable as `$accent`; text takes `size` and `weight:
"bold"`. Props starting with `_` belong to the compositor (focus, caret,
selection, scroll, hover) and apps can't set them. A text widget can bind to a
document field, `{"bind": {"doc": id, "path": "body"}}`, so typing goes straight
to the database. The field follows its document with a live query, read as the
app: another window, a restore or any other writer changes the shown text too,
with the caret kept on its character. Changes that arrive while the field's own
edits are on their way wait until db has taken them, so typing never jumps back.
The app hears each change as `change`, as if typed. Command-Z undoes a bound
field's last run of typing (Command-Shift-Z redoes it) through db: each edit is a
change set, and undoing one is a new change set.

An app that listens for `select` on a text widget (`{"op": "listen", "id": 3,
"events": ["select"]}`) hears `[anchor, caret]` each time the caret or
selection moves, in characters (code points). Setting `selection: [anchor,
caret]` selects text and scrolls it into view, `focus: true` takes the keyboard
focus (within the frontmost window only), and `undo_group: [change sets]` adds
change sets the app made to a bound field's document (a replace, say) to its
undo history as one step. Those three are requests, not props kept on the node,
so setting the same value again does it again.

An app that listens for `key` on a node hears the keys the focused widget
doesn't use, as `{key, mods: {shift, ctrl, alt, logo}}` with `key` named as the
web names it (`"ArrowLeft"`, `"Enter"`, `" "`, `"z"`). The key goes to the
nearest listener that is the focused node or holds it; with nothing focused, to
the window's first listener in drawing order. Text fields, lists and pressed
buttons keep the keys they use, Tab moves the focus, Escape closes an open
dialog, and an open dialog keeps keys from the listeners behind it. A `key`
listener with `focusable: true` is a Tab stop, so the keyboard can get back to it.

A node that listens for `track` hears where it's pressed, and where the pointer
goes until it's let go: `{"phase": "start", "x": 12, "y": 4, "w": 280, "h": 20}`,
the place from the node's top left and the node's size, then `move`s (past its
edges too) and an `end`, or a `cancel` if Escape is pressed, for the app to put
back what it changed. It takes the focus when it's pressed. A `click` listener
over it keeps its own presses.

A `track` or a `click` event also says what the modifiers held ask of it, only
those held: `"constrain": true`, `"add_to_selection": true`, `"duplicate": true`
(see [keymap.md](keymap.md#pointer-modifiers)), and for a click `"mod": true`,
Mod or Sys. A `track` hears a `move` when they change, in the same place too.

A node that listens for `secondary` hears a secondary click on it (the right
button, a two-finger click, Control-click on a Mac): `{"x": 12, "y": 4, "w": 280,
"h": 20}`, the place and the node's size as for `track`. A node with a
`context_menu` opens that instead; where such nodes are inside each other, the
innermost decides.

A node that listens for `click` and has a `drag` prop, `{"group": "3", "rank":
5}`, can be dragged. Moved more than 4 pixels while pressed, it lets go unclicked
and takes the nodes of its group of that rank or higher with it (a card and the
cards on it), in the same window. The compositor moves them under the pointer,
drawn over their siblings and with their transitions held, so a drag never waits
on the app. Escape puts them back. Let go, the pressed node hears one
`drag_drop` event, `{"target": name}`: the `drop_target` prop of the topmost node
under the pointer that has one (or is inside one), the dragged nodes left out,
or null. The nodes wait where they were let go for the app's answer, its next
commit, and then go to the places it gives them, sliding there through their `x`
and `y` transitions; nodes it doesn't move slide back. With no answer within
120 ms they slide back anyway, and the app's later places move them on from there.

### Style sheets

Colours and fonts come from CSS-like style sheets: the system's, and an app's
own, sent with `open_window`. Layout stays in props.

```css
:root  { --accent: #d9480f; }
@dark  { :root { --accent: #ff8a4c; } }
.primary { background: var(--accent); color: var(--accent-text); }
.primary:pressed { background: #b33c0b; }
.hero  { background: linear-gradient(to bottom right, var(--accent), #7c2d12); }
.code  { font-family: "Space Mono", monospace; font-size: 13px; }
```

- **Lengths**: sizes are px, `rem` (16px) or `calc()` of them. A `:root`
  variable can hold one (`--pad: 0.25rem`), and `var(--pad)` is that length
  wherever it's used. As with colours, the sheet that sets a variable last
  wins everywhere: the system sheet's `--control-pad-y` and `--control-pad-x`
  size every control, and an app that sets them changes its windows' controls.
  A button, select, menu or text field is as tall as a line of its text and the
  `padding` above and below it, unless a rule gives it a `height`. One set in an `@dark` or `@light`
  section holds only in that theme. `set_style` swaps a window's sheet
  while it's open.
- **Primary buttons**: `class: "primary"` on a button gives it the accent,
  shaded by `--accent-hover` and `--accent-pressed` when hovered and pressed.
  The system sheet defines all three; an app can override any of them.
- **Selectors**: a widget kind (`button`), a class (`.primary`) or both
  (`button.primary`), each with at most one state: `:hover`, `:pressed` (or
  `:active`), `:focus`, `:disabled`, `:checked`. `:root` holds variables and the starting
  colour and font. Commas share a rule. No combinators.
- **Properties**: `color`, `background`, `background-color`, `background-image`,
  `border-image`, `border-image-source`, `border-image-slice`,
  `border-image-repeat` (`stretch` only), `border-color`, `accent-color`,
  `caret-color`, `selection-color`, `placeholder-color`, `font-family`,
  `font-size` (px), `font-weight` (`normal`, `bold`, 100–900), `font-style`
  (`normal`, `italic`), `border-width` (px, `thin`, `medium`, `thick`),
  `border-style` (`solid`, `none`, `hidden`), `border-radius` (px, one to four
  sizes; see Corners), `border-top-left-radius` and the other three, and the
  `border` shorthand (as in CSS, `border: 2px red` draws nothing: what it leaves
  out is `medium`, `none` and `currentcolor`), `box-shadow`, `background-grain`,
  `text-shadow`, `text-outline` and `background-clip` (`text` or `border-box`;
  see Gradient text). A rule with a
  state sets colours, gradients, borders, shadows, outlines, grain and transitions only (a border is
  drawn inside the widget, so it never changes a size). A node's own `radius`
  prop beats `border-radius`.
- **Corners**: `border-radius: 12px 12px 4px 4px` rounds each corner by its own
  size, in CSS's order: top left, top right, bottom right, bottom left.
  `border-top-left-radius` and the like set one. The background, the border,
  outer shadows and the outline all follow. Two things draw with one radius, so
  there every corner that isn't 0 gets the largest: `inset` shadows, and a box
  with a gradient border.
- **Shadows**: `box-shadow` takes up to four shadows, comma-separated, the
  first on top, as in CSS: each two to four sizes in px (x and y offsets, blur,
  spread), a colour (`currentcolor` without one) and `inset` anywhere in it, or
  `none`. Outer shadows are drawn under the background, each the box moved,
  spread and blurred. Inset shadows are drawn over the background inside the
  border (CSS's padding box), clipped to its rounded shape: everything but the
  box shrunk by the spread and moved by the offset, its edge blurred. A rule
  with a state may set it, and it fades as a transition says (see
  Transitions); an inset shadow and an outer one at the same place in their
  lists don't fade into each other but snap.

  Sizes go up to 64px. Windows' and menus' shadows are set this way too, by
  the system sheet alone (see Editing style sheets live).

  ```css
  button:pressed { box-shadow: inset 0 2px 4px #0004; }
  .field:focus   { box-shadow: 0 0 0 2px var(--accent), 0 0 12px 4px #3b82f666; }
  ```
- **Grain**: `background-grain: <0 to 1>` (or `none`) puts still, film-like
  noise over a widget's background, a colour or a gradient, as the desktop's
  grain setting does: 1 moves a colour up to 24 8-bit steps either way, most
  pixels far less, as strong to the eye in light colours as dark. It's fixed to
  the widget's own pixels, so it moves with a window rather than sliding over
  it, and never shimmers while still. Over two background layers it goes on the
  top one; the border has none. Not inherited; a `:hover` or other state rule
  may change it, but it snaps rather than fades. A Rect's `gradient_grain` prop
  beats it.

  ```css
  .card { background: linear-gradient(135deg, #f97316, #db2777); background-grain: 0.5; }
  .paper { background: var(--surface-alt); background-grain: 0.3; }
  ```
- **Text shadows and outlines**: on a `label` (or `text`), `text-shadow`
  takes up to four shadows, the first on top, as CSS writes them (x and y
  offsets, a blur, a colour), with an optional spread as our own fourth size
  (the glyphs grown before they're blurred: a glow round thin text).
  `text-outline: <width> <colour>, ...` (our own, not CSS) rings the glyphs
  with up to four bands, innermost first, each `width` px out past the one
  inside it. They are the label's `shadow` and `outlines` props written in the
  sheet (see a label's props above): a label's own `shadow` or `outlines` prop beats the
  sheet's, each on its own. Both inherit, as `text-shadow` does in CSS, but
  only labels draw them. A rule with a state may set them, and they fade as a
  transition says. Text with either is drawn from its glyphs' curves rather
  than from the glyph atlas, which costs more per glyph.

  ```css
  .neon  { color: #fff; text-shadow: 0 0 12px 1px #ff00ff, 0 0 2px #ff00ff; }
  .badge { color: #fff; text-outline: 2px #b91c1c, 3px #fff; }
  ```
- **Transitions**: how a widget's colours and `box-shadow` fade when its state
  changes (hovered, pressed, focused, ...). Without one they fade over 120 ms,
  ease-out.

  ```css
  button       { transition: background-color 200ms ease-in-out, color 80ms; }
  button:hover { transition-duration: 300ms; }
  .instant     { transition: none; }
  ```

  As in CSS, a change takes the transition of the style it changes to: a
  `:hover` rule's says how the hover comes in, the plain rule's how it goes,
  and a colour the list doesn't name snaps. `transition` and its longhands
  `transition-property`, `-duration` and `-timing-function` work as in CSS
  (lists pair up, a shorter one repeating). Properties: `color`, `background`
  (its colour and gradient), `background-color`, `background-image`,
  `border-color`, `border-image`, `accent-color`, `box-shadow`, `text-shadow`,
  `text-outline`, `all`, `none`. `text-shadow` fades as `box-shadow` does, and
  `text-outline` band by band, its widths and colours.
  A `box-shadow` fades shadow by shadow, paired in order: its offsets, blur
  and spread move and its colour fades. From no shadow it fades in from a clear copy of the new one,
  at its full size, and into none it fades out the same way, so a hover glow
  eases in and out:

  ```css
  button       { transition: background-color 120ms, box-shadow 250ms ease-out; }
  button:hover { box-shadow: 0 0 14px 3px var(--accent); }
  ``` Durations in
  `ms` or `s`, up to 5 s. Timing functions: `linear`, `ease`, `ease-in`,
  `ease-out`, `ease-in-out`. A press shows at once unless a `:pressed` rule
  sets a transition. Not supported, each with a message: other properties,
  `cubic-bezier()`, `steps()`, and delays other than 0. Reduce motion turns
  every transition off, and a theme switch keeps its own fade.
- **Gradients**: `background` (or `background-image`) takes
  `linear-gradient()`, `radial-gradient()` and `conic-gradient()` as in CSS:
  angles in `deg`, `rad`, `grad` or `turn`, `to` a side or corner; `circle` or
  `ellipse`, the four extent keywords or radii in px (an ellipse's may be %),
  and `at` a position of one, two or four values; a conic one goes clockwise
  round its `at` position (the middle by default) `from` an angle (0, straight
  up, by default), and its stops are at angles or % of the turn, never px.
  Stops are a colour (any of the forms below, `var()` and `currentcolor` too)
  and up to two positions in % or px, past either end if need be; two to
  sixteen of them. A position alone between two stops is a colour hint, where
  their colours are half and half, as in `linear-gradient(red, 20%, blue)`.
  `in srgb` (the default), `in oklab` or `in oklch` (the shorter hue) in the
  first argument picks the colour space the stops blend in, as in
  `linear-gradient(to right in oklch, red, blue)`. Hints and colour spaces are
  drawn as stops added between the given ones, as many as there's room for
  under sixteen; with none left, those stops blend straight in sRGB. `background` takes a gradient, a
  colour or both: the colour is drawn under the gradient, and as in CSS the
  shorthand resets what it leaves out (no image, `transparent` under it). With
  a border, a gradient is laid out across the inside of the border (CSS's
  padding box) and repeats out under it, with the border's colour over it, as
  CSS's defaults draw it; a Rect's `gradient` prop is drawn so too. A
  gradient's colours fade with the theme. `repeating-linear-gradient()`,
  `repeating-radial-gradient()` and `repeating-conic-gradient()` take the same
  arguments, and the run from the first stop to the last tiles the line (or
  the turn), so `repeating-linear-gradient(45deg, red 0 10px, white 10px 20px)`
  draws stripes and `repeating-conic-gradient(#ccc 0 25%, white 0 50%)` a
  checkerboard. Not supported, each with a message saying so: other colour
  spaces and hue methods, other units, `url()`, background size, position and
  repeat, and more layers than the border idiom below. On a Rect, its own
  `gradient` prop beats the sheet's image and its `color` prop replaces the
  colour under it.
- **Gradient text**: `background-clip: text` (or `-webkit-background-clip`) on
  a label fills its glyphs with its background gradient, laid out across its
  box inside the border, instead of filling the box; with `color: transparent`
  only the gradient shows, as in CSS:

  ```css
  .title { background: linear-gradient(90deg, #f97316, #db2777); background-clip: text;
           color: transparent; font-size: 40px; font-weight: bold; }
  ```

  A colour that isn't transparent is drawn over the gradient, and a background
  colour under it. Text at any size works, in a transformed group too. Its
  outline, stroke and shadows stay their own colours, a selection still shows
  under it, and its gradient fades with the theme and through transitions as a
  box's does. The `background` shorthand sets `background-clip` back to
  `border-box`, as in CSS, so write `background-clip` after it. Not supported:
  rich text (a label's `runs`, which keeps its box background), HTML text, and
  grain on gradient text.
- **Gradient borders**: both ways CSS writes them, each needing a border width
  and `border-style: solid` (the `border` shorthand gives both):

  ```css
  .ring { border: 4px solid transparent; border-image: linear-gradient(90deg, red, blue) 1; }
  .pill { border: 3px solid transparent; border-radius: 12px;
          background: linear-gradient(white, white) padding-box,
                      linear-gradient(90deg, red, blue) border-box; }
  ```

  `border-image: <gradient> [<slice>] [stretch]` slices the gradient and
  stretches it into the border, its corners square even with a `border-radius`
  (the background keeps the radius), as browsers draw it. A slice is one number
  (px) or percentage, 100% if it doesn't say. The two-layer `background` is the
  rounded idiom: the `border-box` gradient lies under the whole box and shows in
  the border, the `padding-box` one fills inside it (laid out across the inside),
  and the border's colour is drawn over the border's gradient, as in CSS. With
  both, the `border-image` is drawn. Not supported, each with a message:
  `fill`, `round`, `space`, `repeat`, more than one slice, `border-image-width`
  and `-outset`, a colour in the two-layer form, and `background-clip` or
  `-origin` other than in it. A Rect's border gradient can come from props
  too: `border_gradient` and the rest as the fill's with a `border_` prefix,
  layered as above, or with `border_gradient_slice` (px) sliced as
  `border-image` is; a Rect's own beats the sheet's.
- **Values**: colours are written as in CSS: `#rgb`, `#rgba`, `#rrggbb`,
  `#rrggbbaa`, `rgb()`/`rgba()` and `hsl()`/`hsla()` (with commas, or spaces and
  `/ alpha`), `hwb()`, `lab()`, `lch()`, `oklab()`, `oklch()` and `color()` (`srgb`,
  `srgb-linear`, `display-p3`, `a98-rgb`, `prophoto-rgb`, `rec2020`, `xyz`,
  `xyz-d50`, `xyz-d65`), the 148 named colours and `transparent`, any case. The screen
  is sRGB, so a colour outside it has each channel clamped, as in Chrome. `currentcolor`
  is the node's own final `color`. `var(--name)` or `var(--name, fallback)`
  (any colour, used when the variable isn't set) looks up a variable; variables
  (set in `:root`) hold colours, but not `currentcolor`. `font-family` is a list
  of installed families ending in `sans-serif`, `serif` or `monospace`.
- **Cascade**: as on the web, the app's sheet beats the system's whatever the
  specificity, so an app that restyles a widget's resting look restyles its
  states too. Within a sheet, the more specific rule wins (1 for a kind, 10
  for a class or a state), then the later one. A node's own colour props beat
  both. `color`, `accent-color` and fonts inherit.
- <a id="mistakes"></a>**Mistakes**: as in a browser, a mistake leaves out only
  what it's in, and the rest of the sheet applies. A bad declaration (an unknown
  property, a value this dialect doesn't take) is dropped up to its `;`. A bad
  selector drops its rule, block and all. An at-rule other than `@dark`, `@light` and
  their `@media` is skipped, up to its `;` or past its block. A rule left open at the
  end keeps what it has. Only a sheet over 64 KB is dropped whole, and rules past
  the 2000th are left out. Each mistake (up to 100, then how many more) is
  reported with its line and column:
  by `check_style`, in `open_window`'s `style_errors`, and by `osctl style`.
- **Themes**: a sheet's `@dark` section applies only in the dark theme, and its
  `@light` section only in the light theme; `@media (prefers-color-scheme: dark)`
  (or `light`) is the same, spelled as on the web. A theme section's variables
  win over the sheet's plain `:root` ones wherever they sit, so light and dark
  may be written as two sections side by side.
  The compositor follows the `Setting` documents with keys `appearance.theme`
  (value `"dark"` or `"light"`), `appearance.reduce_motion` and
  `display.buffered_windows` (`true` draws each window into a buffer of its own
  and puts the screen together from them; `compositor --buffered on|off` sets it
  until the setting is read), and while buffered `display.buffered_opaque` (copy
  windows' opaque parts without blending) and `display.buffered_direct_resize`
  (draw a window being resized straight onto the screen), both off unless chosen,
  and `display.gpu_overlap` (start the next frame while the GPU still draws this one;
  on without the document, only where the GPU's driver can give the display a fence
  to wait for, as on the Pi 4, and not while someone watches
  the shared screen), and `display.late_input` (start each frame just before it's due,
  so it's drawn from newer input; off without the document, KMS only),
  and `display.window_shadows` (a soft shadow under each app window that isn't
  maximized, and a tighter one under menus, as the system sheet's `.window`
  and `.menu-surface` say; on without the document, `false` turns it off),
  and `appearance.candy_cane_title_bars` (`true` draws title bars as red and white
  stripes; off without the document), and `desktop.pie_menu` (`true` opens the
  Apps menu, from the Apps button or a secondary click on the desktop, as a pie
  menu rather than a list, where the screen has room for one; off without the
  document), and `display.sleep_after_minutes` (how many
  minutes without keyboard or pointer input before the display sleeps by itself,
  as the compositor's `sleep` does; `0` for never, 10 without the document; never
  while the screen is shared), and `power.sleep_after_minutes` (how many minutes
  without input before a laptop running on its battery sleeps, the whole machine; `0`
  for never, 15 without the document; put off while music or a video plays, during a
  backup or an import, while the screen is shared or the machine controlled from
  another, and while someone is logged in over SSH; it wakes for schedd's next wakeup),
  and `display.night_shift` (warmer colours in the
  evening: `{"schedule": "off" | "sunset" | "times" | "always", "kelvin": 4000,
  "from": 1320, "to": 420}`, `kelvin` from 2700, the warmest, to 6000, and `from`
  and `to` in minutes after midnight, for `times`; `sunset` goes by
  `location.place`, or without it the time zone's city; off without the
  document), and `appearance.text_weight` (how much to fill out dark text on a
  light background, 0, as it is, to 2, the heaviest; 1.2 without the document),
  and `appearance.font_weight` (the weight text of weight 400 is drawn at, 300 to
  700 in steps of 25; 400 without the document; a change shows once it has rested for
  150 ms, as it lays out every window. Other weights move as far, up to the
  font's heaviest: 700 in Space Grotesk, so bold and regular come out alike at 700,
  and 900 in Inter. Monospace text stays as it is, and so do pages' and emails' own
  fonts and weights),
  and `display.brightness` (the backlight's level, a percentage from 5
  to 100; as it is without the document) and `display.gamma` (the power the display
  raises the picture's values to, 0.6 to 1.6, over 1 for darker; 1 without the
  document), each only where `screen` has a `brightness` or a true `gamma`,
  and `display.color_correction` (`true` corrects sRGB's colours for the
  monitor's own primaries, from its EDID; `screen`'s `monitor` says whether that
  changes anything; off without the document), all of
  which Settings > Display writes. An app's sheet
  applies inside its windows only, never to the frame, title bar or prompts.
- **Adverts and trackers**: the `Setting` with key `web.block_ads` and value `false`
  lets Web and Web Lite fetch them. Without it they don't: `crates/webfilter` has the
  list of domains.
- **Desktop background**: the `Setting` with key `desktop.background` picks what
  the desktop shows, which Settings > Desktop and Photos' "Set as background"
  write. Its value is an object with a `kind`:
  `{"kind": "color", "color": "#336699"}`;
  `{"kind": "gradient", "colors": [...2 to 16 colours], "stops": [0, ..., 1], "angle": 160}`
  (CSS degrees; stops optional, one per colour);
  `{"kind": "drift", "palette": "sunset" | "ocean" | "aurora" | "meadow", "speed": "slow" | "medium" | "fast"}`
  (a gradient moving through a palette, a few changes a second);
  `{"kind": "snow", "density": "light" | "medium" | "heavy", "speed": ...}`
  (snow over a night sky, 30 times a second);
  `{"kind": "photo", "blob": {"$blob": "<sha-256>"}, "fit": "cover" | "contain", "fill": "#000000"}`
  (a photo the compositor fetches itself, decoded at the screen's size); or
  `{"kind": "globe", "day": {"$blob": ...}, "night": {"$blob": ...}, "lat"?, "lon"?}`
  (the Earth as the sun lights it, from two whole-world maps, which Settings has
  among its assets). The references keep the files from the database's clean-up. Older
  settings hold bare hashes: they still work, and dbd makes them references before
  it cleans up. If the database has lost a picture, the desktop is the theme's. Without
  the document, or with a value it can't use, the desktop is the theme's
  `--desktop` to `--desktop-end` gradient. The animated kinds pause while the
  screen sleeps, while windows cover the desktop, while a window is moved or
  resized, and with reduce motion on, and carry on from where they stopped; what
  they change redraws only where the desktop shows.

### Editing style sheets live

Edits to a sheet are a `StyleSheet` document, `{"target": "system" | "app:<id>",
"css": "..."}`, which the compositor follows with a live query: the screen
restyles as the document changes. Edits come after the built-in system sheet
(target `system`) or the app's own sheet (`app:<id>`), so they win where they
match equally; empty edits put things back. A mistake leaves out only what it's
in, and the rest applies at once. The permission prompt always keeps the built-in
look. Three ways to edit:

- The **Style Editor** app: a panel with a section for each kind of element,
  whose values are edits to the document's text; a preview; and a code pane with
  the text, bound to the document. Changes made the other two ways show in it
  as they happen. An app's own sheet is its App document's `style`: the
  `style.css` beside its entry module, saved when it's installed. The preview
  shows it with the edits over it, and the panel marks the values it sets. A
  sheet the app changes while it runs (`set_style`) isn't in either.
- `osctl style get [system | app:ID | builtin]`, `set TARGET FILE` (`-` for
  standard input; it lists what each mistake leaves out), `check FILE` (fails
  with every mistake) and `reset TARGET`.
- From the Mac: `make style-watch HOST=localhost:2222 FILE=my.css
  [TARGET=app:org.moxon-os.notes]` sends the file each time it's saved.

### Transitions

The compositor moves positions and colours to where they're set instead of
jumping; apps only set the end value. A node's `transition` prop names which
props move and for how long, in milliseconds, with an optional easing
(`linear`, `ease-in`, `ease-out`, the default, or `ease-in-out`):

```ts
rect({ x: () => (moved() ? 220 : 0), color: () => (moved() ? "#10b981" : "$accent"),
       transition: { x: [400, "ease-in-out"], color: 400 } })
```

- **What moves**: `x` and `y` (for nodes placed by them, not by a stack) and
  the colour props `color`, `text_color` and `border_color`, at most 5 seconds.
  The prop holds the end value at once; only what's drawn moves.
- **Without asking**: style colours fade when a widget's state changes (120 ms;
  a press shows at once, and letting go fades)
  and when the theme switches (250 ms). Windows slide in on a workspace switch;
  new windows rise into place; menus and dialog backdrops fade in.
- Colours move in Oklab. A value set again mid-way moves on from where it is.
- **Reduce motion**: the `Setting` with key `appearance.reduce_motion` and value
  `true` (Settings > Display) makes every change instant.
- **Minimize effect**: the `Setting` with key `appearance.minimize_effect` and
  value `"genie"` (Settings > Display, "Minimize with") pours a minimized window
  into its entry in the top bar, and back out on restore, instead of shrinking
  it (`"scale"`, the default). Reduce motion makes either a fade.
- **Transforms**: a `group` takes `rotate` (degrees, clockwise), `scale`,
  `scale_x`, `scale_y`, `skew_x`, `skew_y` (degrees), and `origin_x`,
  `origin_y` (the point it turns about, as a fraction of its size; the middle
  unless set). Its children are laid out as if it had none and drawn through it,
  and clicks land where they're drawn. Each can move with a `transition`, from
  where it does nothing if it wasn't set. Text in a transformed group is drawn
  from its glyphs' outlines, so it's sharp at any angle. Widgets work through
  it too: a slider in a turned group follows the pointer along its turned track,
  and a click in a text field on a zoomed canvas lands on the letter under it.
- **Group effects**: a `group` can be drawn as one thing and then faded, cut or
  mixed. `opacity` (0 to 1) fades it without what overlaps in it showing through
  itself, and can move with a `transition`. `clip_path` (SVG path data from the
  group's top left, at most 256 KB, with `clip_rule` `nonzero` or `evenodd`)
  shows it only inside a shape. `mask: "alpha"` or `"luminance"` takes the
  group's first child as its mask: that child isn't drawn, and the rest show as
  much as it's opaque, or light. `blend` (`multiply`, `screen`, `overlay`,
  `darken`, `lighten`) mixes it with what's under it in the nearest group with an
  effect, canvas or window, as CSS's `mix-blend-mode`. Groups with effects nest.
  Clicks are cut by a clip path, not by a mask. A bad value refuses the commit.
  Each such group is drawn into a texture the size of what shows of it, kept
  until something in it changes, so a fade or a move draws nothing again. What a
  `blend` mixes within is drawn into one too, and drawn again when anything in it
  changes: put blends in a canvas rather than straight in a window. A canvas with
  such groups in it doesn't get a display plane of its own.
- **Canvases**: a `canvas` is a pannable, zoomable area with document
  coordinates of its own (`ui.canvas`). Its children aren't laid out; each
  sits at its own `x`, `y` in the document. Scrolling pans it, and pinching or
  Ctrl+scroll zooms it about the pointer, in the compositor with no round trip;
  the app hears a `view` event, `{x, y, zoom}`, and can set `view` to move it.
  `zoom_min` and `zoom_max` bound the zoom (0.1 and 32). With `page: [w, h]` it
  shows that page scaled to fit and centred, and doesn't pan or zoom: a slide.
  Children wholly out of view aren't drawn, and moving the view changes only
  the transform the rest are drawn through. With `pan: true` it has the hand tool: a
  drag anywhere on it moves the view, and what's on it isn't pressed, selected or
  focused. The drag ends with the button, when `pan` goes off, or when another window
  comes to the top.
- **Editing a canvas**: with `edit: true`, or `{grid, guides: {x, y}, snap,
  live}`, the user can select and change the nodes on it named by an `object`
  prop. The compositor does it all, handles included, with no round trip:
  - A click selects the object whose shape is under the pointer (a path by its
    fill or within 4 px of its line; what's in a group, as the outermost named
    group), and on nothing, none. With `add-to-selection` held (Shift: see
    [keymap.md](keymap.md#pointer-modifiers)) it adds one, or takes it away. The canvas's
    `selected` lists their names, and an `objects` event, `{selected}`, says when
    the user changes it.
  - Dragging moves what's selected; its box's handles scale it, and the one above
    turns it. `constrain` (Shift) keeps to one direction, a shape or 15° steps, and
    `duplicate` (Alt) moves a copy: the compositor shows both meanwhile. A `group` (which
    needs a `w` and `h`) changes `scale_x`, `scale_y` and `rotate`; any other node
    changes `w` and `h` and doesn't turn. Several scale together from the corners.
  - A second click on an object with a path in it, or Enter, shows the path's
    points (`points` names the object; a `points` event, `{object}`, says so), to
    drag with their control points. A path in a `blob` can't be edited.
  - Edges, centres and points snap, within 6 px, to other objects in view, the
    `guides` and the `grid`, unless Mod is held.
  - Tab goes from object to object (or point to point) and then on; arrows move
    by 1 or the grid, Shift ten times that; Alt with arrows resizes; `[` and `]`
    turn by 1°, `{` and `}` by 15°; Escape cancels a drag, then closes the points,
    then selects nothing.
  - When a drag ends, or for each key, the app hears one `edit` event, `{phase:
    "end", by, changes}`: `by` is `move`, `scale`, `rotate` or `points`, and each
    change is an object's name and the props that changed. It sets them on its
    nodes; if it hasn't in 0.6 s, they go back. So each `end` is one step to undo.
    With `duplicate: true` the changes are for copies of the objects named: the app
    makes them, and leaves those as they are.
    With `live: true` it also hears `phase: "move"` at most every 50 ms during a
    drag, and `cancel` if it's put back.
  A canvas with something selected doesn't get a display plane of its own.
- **Exporting a canvas**: `export_canvas` with `{window, canvases, format, title?}`
  writes canvases as they're drawn: `format` is `svg` (one canvas, letters as
  outlines), `jpeg` (one canvas, a pixel to each of its own, at most 4096 each way, on
  white), `png` (the same, but see-through where nothing's drawn, and with every pixel
  as it was, for screenshots) or `pdf` (a page for each, a px 1/96 inch, with real text to select and
  search, in subsets of its fonts). A canvas with a `page` is exported as that, any
  other as all that's on it. The answer, `{blob, bytes, left_out}`, comes when the
  file is stored in db; `left_out` lists what isn't in it, or only roughly, as
  `{what, count}`: videos and web pages, shader effects, film grain, pictures that
  can't be read. See-through parts look a little different in a file: programs that
  show SVG and PDF blend colours on their sRGB values, and the compositor blends
  linear light. Dark over light (a soft shadow, a faded group on a white page) comes
  out a little stronger than on screen, and light over dark a little fainter. That's
  accepted ([#103](https://github.com/moxonhq/moxon-os/issues/103)); solid colours match.
- A `path` that hears clicks is clicked only where its shape is, not its box.
- Size and whole-window opacity don't move yet: they need windows drawn as
  textures.

The system's variables: `--desktop`, `--surface`, `--surface-alt`, `--border`,
`--text`, `--muted`, `--accent`, `--accent-text`, `--control`,
`--control-hover`, `--control-pressed` (a control held down), `--control-border`,
`--track` (a toggle that's off, a slider beyond its value), `--track-hover`,
`--titlebar`, `--titlebar-active`, `--titlebar-hover`, `--titlebar-pressed`,
`--candy`, `--candy-active`, `--candy-hover`, `--candy-pressed` (a candy-cane
title bar's light stripes) and `--candy-stripe`, `--candy-stripe-active`,
`--candy-stripe-hover`, `--candy-stripe-pressed` (its red ones), `--candy-label`
(behind its title),
`--scrollbar-hover`, `--scrollbar-active`, `--divider-hover`, `--focus`,
`--selection`, `--danger`, `--backdrop`, `--bar`, `--scrim`, `--scrollbar`,
`--terminal`, `--terminal-text`, `--terminal-cursor`, `--terminal-selection`.

Window title bars are styled by the classes `.titlebar` (the bar: `:focus` while
its window is active, `:hover`, and `:pressed` while it's dragged), `.titlebar-line`
(the line under it) and `.window-title` (`:focus` too), so edits to the system
sheet can restyle them; an app's own sheet can't reach them. With the
`appearance.candy_cane_title_bars` setting on (Settings > Display), the bar is
also `.candy-titlebar`, which the system sheet draws as red and white stripes,
and the title gets a backing (`.candy-title-back`, `--candy-label`) so it reads
over them.

A window's frame is `.window` (`:focus` while it's the active window) and a
menu's surface `.menu-surface`. Their outer `box-shadow`s are cast under the
whole window or menu: the system sheet's are `0 8px 48px var(--window-shadow)`
(`--window-shadow-focus` for the active window) and `0 3px 20px
var(--menu-shadow)`, darker in the dark theme. Lists, corners from
`border-radius` and `none` all work as on a widget. A window's shadow fades as
it becomes the active window or stops being it, and a menu's fades in with it.
None is cast under a maximized window, or while `display.window_shadows` is
off. Only the system sheet and edits to it set them; an app's sheet can't. For
example, an edit that lifts the active window higher:

```css
.window:focus { box-shadow: 0 12px 56px #0000004d, 0 1px 3px #00000033; }
```

An app's content sits inside its window's border (1px, `.window`'s
`border-width` in the system sheet), so the border shows whatever the app
paints. `open_window`'s `width` and `height`, and `resized`, are the content's
size; the frame is that and its border and title bar. A maximized or tiled
window's frame, border included, fills its part of the screen.

An app retitles its window by setting `title`, a string, on the content area:
`{"op": "set", "id": 1, "props": {"title": "Cards - FreeCell"}}`. In the SDK, give
`openWindow` a function as its `title`, and it follows signals.

The close, maximize and minimize buttons are at the title bar's left end, and
the app menu's button at its right end. The title bar's height is `.titlebar`'s
`height`, which the system sheet sets to `--titlebar-height` (28px), so
`:root { --titlebar-height: 44px }` in an edit to the system sheet
(`make style-watch`) makes every title bar 44px tall. `.candy-titlebar` may have
a height of its own. The buttons are two thirds of it, the title and buttons are
centred in it, and it's kept between its title's line and 120px. With no height
set, it's 2.75 times `.window-title`'s `font-size`. `.titlebar`'s `border-radius`
rounds its top corners only; the system sheet has it follow `--radius`, as
`.window`'s does, 1px less as it's inside the border. A window's corners are no
rounder than its title bar is tall, however large its `border-radius`, and an
app's backgrounds, pictures and web pages are cut to them. A video isn't, nor
what has a border or an effect, or is in a turned or scaled group.

The app menu lists About, which shows the app's name, id and version (its
package.json's `version`, as installed), then Edit, then the app's own items.
Edit is a submenu of the editing [actions](keymap.md): Undo, Redo, Cut,
Copy, Paste, Select All and Speak Selection, each with its keys beside it. Each does what its keys do where the focus is
(the compositor's editing in a text widget, a terminal's copy and paste, a
read-only selection's copy, or else the app's `cut`, `copy` and `paste` events
or the action it declares, and `onKey` for the rest), and is dimmed when it couldn't act: nothing
selected, a secret field, nothing on the clipboard, or no app listening. A
secondary click on a text field or area, a terminal, or selected read-only text
opens the same commands (Undo and Redo left out) before any context menu items
of its own. The app's own items are in
the content area's `app_menu` prop
(`{"op": "set", "id": 1, "props": {"app_menu": [{"action": "new-document"}, "Export"]}}`, at
most 64): labels, and actions the app declares. Choosing a label sends a `menu` event on
node 1 with it. A `context_menu` takes the same items. In the
SDK, give `openWindow` `menu` (a list, or a function returning one) and
`onMenu(item)`.

An app says what [actions](keymap.md) it does in `actions`, a prop of node 1 or of a
`dialog` (whose own replace the window's while it's open): a list of at most 128
`{"id", "label"?, "enabled"?, "held"?}`, of the standard editing and app actions and its own
(`notes.archive`). When a key, a menu or anything else asks for one that's enabled, the
node gets an `action` event with `{"id"}`. One of its own with `held: true` lasts as long as
its keys are down: the event has a `phase`, `begin` or `end`, and every `begin` is followed by
one `end` ([keymap.md](keymap.md#held-actions)). `title`, `app_menu` and `actions`
are the only props an app may `set` on node 1. In the SDK, `openWindow`'s and `dialog`'s `actions`.

## The app SDK

For a guide to writing apps, with a tutorial, see the [app SDK guide](sdk/README.md).
This section is the reference.

Apps are TypeScript, run as written in QuickJS by `app-host`, sandboxed: each
file is a module, whose types are stripped as it loads. `node
tools/build-app.ts apps/NAME` gathers an app's files, with `moxonkit`'s, to install; `osctl app install apps/NAME` installs and starts it. The manifest is the
`moxon` section of the app's `package.json`: `id`, `name`, `autostart`, the
`permissions` rules it's granted, and the document types it `opens` (see
[session](#session)).

```ts
import style from "./style.css";
import { openWindow, vstack, label, button, signal, db } from "moxonkit";

await openWindow({ title: "Counter", width: 300, height: 200, style }, () => {
  const [count, setCount] = signal(0);
  return vstack({ padding: 16, gap: 12 },
    label({ text: () => `Count: ${count()}`, size: 20 }),
    button({ label: "Add one", class: "primary", onClick: () => setCount((n) => n + 1) }));
});
```

- **Bus**: `request(to, method, params?, {timeoutMs?})`, `stream(to, method,
  params, onPart, onEnd)` (returns a cancel function; `onEnd(error?, answer?)`),
  `exit(code?)`.
- **Progress**: `requestWithProgress(to, method, params, onProgress)` gives `{
  result, cancel }`; `loadWithProgress(to, method, params?)` keeps it in signals
  (`progress()`, `state()`: `loading`, `done` or `failed`, `error()`).
  `progressBar({ value, noun?, text?, thickness? })` fills as it goes (a soft
  stripe without a total, a thin second bar for `item`), and
  `progressText(p, noun?)` says it in words ("1.2 MB of 4.5 MB", "12 of 40
  files"); `progressFraction(p)`, `byteText(n)`.
- **Database** (`db.`): `query(q)`, `get(id)`, `put(type, data)`, `update(id,
  patch)`, `remove(id)` (giving the change set), `undo(changeSet)`, `splice(id,
  path, at, del, insert)`, `history(id)`, `at(id, changeSet)`, `pin(id,
  changeSet, pinned?)`, `links(id)`,
  `search(text, {type?, limit?, fields?})`, `find(text, {types?, limit?,
  fields?})` (type-ahead hits), and
  `live(q)`: a
  signal of the query's result that stays current (`ready()`, `error()`,
  `close()`).
- **Signals**: `signal(initial)` gives `[get, set]`; `effect(fn)`, `memo(fn)`,
  `batch(fn)`, `untrack(fn)`, `root(fn)`, `onCleanup(fn)`. A prop given as a
  function is reactive: when a signal it reads changes, the SDK sends a `set` op.
  Ops are sent as one commit per microtask.
- **Windows and widgets**: `openWindow(options, build)` with `title` (a function of signals retitles the window as it changes), `width`,
  `height`, `style` (a function of signals restyles the window as it changes;
  the window also has `setStyle(css)`), `onClose`, `actions` (what the app does, by name), and `menu` and `onMenu` (the app menu's items);
  builders `vstack`, `hstack`, `toolbar`,
  `grid`, `scroll`, `split`, `dialog`, `label`, `button`, `checkbox`, `toggle`,
  `slider`, `select`, `menu`, `textField`, `textArea`, `richText`, `image`, `path` (with
  `onError`), `rect`, `group`,
  `virtualList`, `terminal`, `graph`, `html` (with `onLink`), `each(list, key,
  render)` for lists, and
  `layers(list, key, render)`: a group with a child per item, placed by its own
  `x` and `y` and drawn in the list's order, so moving an item later raises its
  node (keeping its id and any transition under way), and
  `canvasEach(list, key, render, props)`: the same on a `canvas`, for a drawing
  (a canvas draws, and finds under the pointer, only those of its own children
  that are in view, so a group of `layers` in it has to be as big as what it
  holds). A canvas with a `control` (a `textControl`) can be focused. Widgets
  report through `onClick`, `onChange`, `onSubmit`, `onCancel`, `onChoose`,
  `onRange`, `onScrub` (a `textField` with `scrub`: a number dragged or stepped),
  `onTrack` (any node: where it's pressed and dragged, as a `TrackEvent`),
  `onSecondaryClick` (any node with no `contextMenu`: a right-click, and where),
  `onHover` (any node: the pointer came onto it, or left it),
  `onReorder` (a `virtualList`'s row dropped somewhere new, as
  `from, to`) and (text widgets) `onSelect`; any node can take `onKey` (a
  `KeyEvent`: the keys nothing focused used), `focusable`, and `onCopy`,
  `onCut` and `onPaste` (Command or Ctrl with C, X or V where the focus isn't
  text: the compositor's `copy`, `cut` and `paste` events, heard by the nearest
  listening node as keys are; a copy or cut from a selectable list carries
  `{rows}`, its selected ranges, and a paste `{text, doc, html?, image?, files?}`, the clipboard,
  which needs no `clipboard` capability), and a node that
  takes `onClick` can take `drag` (`{group, rank}`), with `onDragDrop(target)`
  hearing the `dropTarget` it was let go on. A text widget given a `control` from
  `textControl()` can be told to `select(anchor, caret)`, `focus()` and
  `addUndo(changeSets)` from code. A `virtualList` hears which rows show in
  `onVisibleRows(first, last)`, may take a signal as its `rowHeight`, scrolls
  with the keyboard with `scrollKeys` (a list without a selection), and given a
  `control` from `listControl()` can be told to `scrollTo(row)` and `focus()`. A `scroll` hears `onNearTop()`
  when it's nearly at its top, to add what comes before, with its `scrollControl()`'s
  `holdPlace()` called first so what shows stays where it is.
- **Assets**: files in an app's `assets/` folder (images it ships with).
  `tools/build-app.ts` copies them to `dist/assets/` and puts each one's
  SHA-256 in `dist/sources.json`; installing stores them as blobs, listed by name in
  the App document's `assets`, which the app may read as it may its own App
  document. `asset("back.png")` gives the hash, for an `image`'s `blob`; the
  same hash in many nodes is one picture, decoded and uploaded once.
  `assetNames()` lists them.
- **Help**: HTML files in an app's `help/` folder, `index.html` first, and the
  pictures they show, ship as assets named `help-` and their name.
  `openHelp({title?, page?})` shows them in a window of their own: app-host
  reads each page as the app and turns it into a simple HTML tree (no scripts,
  forms or remote content), links between pages go from page to page with
  Back to return, and pictures named by a relative path are drawn from their
  assets. `helpPages()` lists the pages and `helpPage(name)` gives one's tree,
  for an `html` node of the app's own.
- **Permissions** (`permissions.`): `request(rules, reason?)` asks the user;
  `granted()` lists the app's grants.
- **Terminals** (`pty.`): `open(cols?, rows?, onTitle?)` gives a session to show
  in a `terminal` node.
- **Web pages** (`web.`): `open(url?, {onUrl, onTitle, onLoad, onHistory, onNoRoom})`
  gives a page to show in a `surface` node, with `navigate(url)`, `back()`,
  `forward()`, `reload()`, `logins({unlock?})`, `fill(login)` and `close()`.
- **PDFs** (`pdf.`): `open(doc, {onFailed, onSlow})` gives a document's `id`,
  `pages` and every page's size; show page `n` in a `surface` node with
  `service: "pdf"`, `id: pageId(doc.id, n)` and `input: false`. `onSlow(page,
  slow)` says when a page on screen has been blank for a moment, to show that
  it's coming, and when it isn't waited for any more.
- **Opened documents** (`opens.`): `onOpen((doc, type) => ...)` hears each
  document session opens in the app (it needs `service:session`).
