# Offsite backup: backupd's side

Step #144 of the offsite backup epic (moxonhq/moxon-os#142): backupd backs the database
and its blobs up to a backup server (`docs/backup-server.md`), encrypted on the
device (`docs/backup-encryption.md`). The code is `crates/backupd/src/offsite/`, and
`crates/db/src/export.rs` for reading the database.

**Status:** built and tested end to end against a real backup server, including a
restore from the recovery code alone. Set up in Settings → Backup or with osctl.
Restoring onto a device is #146.

## Using it

On the server, make an invite code (`docs/backup-server.md`, step 3). Then on the
device, in Settings → Backup under "Backup server": the server's address (`https://`
only; tests alone may use `http://`) and the invite code, then Set up. The recovery
code is shown in a dialog that stays until it's typed back (any case, first four
letters of each word enough), so it can't be closed without having been written down.
Once set up the section shows the last backup, progress, Back up now, the upload
rate and Include mail. Or with osctl:

```bash
osctl backup offsite setup https://backup.josh.earth INVITE-CODE pi   # prints the recovery code, once
osctl backup offsite now                                              # or wait: it runs daily
osctl backup status                                                   # "offsite": the last backup, progress
osctl backup offsite test                                             # restore it beside the live data and compare
osctl backup offsite mail include                                     # mail in too (left out by default)
osctl backup offsite limit 2000000                                    # upload at up to 2 MB/s (0: no limit)
```

Setup prints twelve words and advice on keeping them (`backup_crypto::STORAGE_ADVICE`).
They're the only way back to the backups: backupd forgets them once setup is done.

## Per document, not per page

Spike K planned to upload changed SQLite pages, as the snapshots store them. That
can't leave mail out: Email, Thread and Label documents (1.3 GB of the Pi's database)
share every table, and so every page, with everything else. So an offsite backup is
per document (decided 2026-12-06):

- **A document is its Loro state** as dbd stores it: its snapshot, which holds its
  history, and the updates logged since. Each is a **piece**, named by its SHA-256. An
  edit adds one small update, so it uploads one small piece, not the document again.
  When dbd folds a document's updates into a new snapshot, that snapshot goes up once.
- **Blobs** the kept documents refer to go up too; one also referred to by an email
  (an attachment saved to Photos) goes up.
- **Always left out:** chat (`ChatAccount`, `Conversation` and `Message` documents), which
  its network has.
- **Left out:** documents of the types Email, Thread, Label and MailAccount, unless
  `leave_out_mail` is off. Gmail still holds the mail, and maild fetches it again after
  a restore. Each backup reports how many documents it left out and their bytes.
- **Not kept** (as a restore from a USB drive would keep): undo across documents,
  the change-set list, and deleted documents. Each document keeps its own history. A
  restore (#146) will rebuild the indexes, links and search from the documents.

Reading the database doesn't load Loro or touch mail: backupd opens dbd's file
read-only and reads, in one read transaction, each kept document's stored bytes, and
counts the left-out ones with `length()`, which SQLite answers without reading them.

## What goes up

```text
pack      (ObjectKind::Pack)      pieces one after another | index (JSON) | index length (8 bytes)
part      (ObjectKind::Blob)      16 MiB of a blob over 1 MiB
manifest  (ObjectKind::Manifest)  snapshot-<device>-<taken ms>: every document and blob, and where each piece is
```

- Pieces (document snapshots and updates, blobs up to 1 MiB) are packed about 8 MB at a
  time, so a day's edits are a request or two. A pack lists its own pieces, so it can
  be read without the manifest.
- Blobs over 1 MiB go up in 16 MiB parts, each its own object.
- Objects are named by a keyed hash of their plaintext
  ([`backup_crypto::object_name`](../crates/backup-crypto/src/object.rs)), so the same
  bytes go up once, from any of the vault's devices.
- The password vault goes up as passwordsd keeps it, sealed under its own passphrase, so
  the recovery code alone doesn't open it.
- The manifest goes up last: a backup cut short leaves pieces the next backup reuses,
  never a manifest naming pieces that aren't there. The format is
  [`format.rs`](../crates/backupd/src/offsite/format.rs).

## Incremental and resumable

backupd keeps a record of every piece it has uploaded and where it is
(`/data/backup/offsite.db`): it never asks the server about each piece. A piece is
recorded only once the object holding it is stored, so after the network drops, the
vault fills up or the device restarts, the next backup sends only what didn't get
there. New pieces are copied to a spool file while the database is read, so the read
transaction ends before any upload starts.

Once a week the record is checked against the server's listing of objects, and pieces
whose object has gone (pruned, or a server restored from an older copy) are forgotten,
to go up again.

## Files the user erased

`erase` with `everywhere` leaves the hashes of the files that went in dbd's `erased_blobs`
table, on each device. After a round of sync, backupd
([`removing.rs`](../crates/backupd/src/offsite/removing.rs)) asks the server to remove
them (`docs/backup-server.md`): a big file's parts are deleted, and a small file is blanked out of its
pack, which stays the same size so older manifests still find everything else in
it. Then it tells the vault, in a sync record of type `$erased`, and every device forgets
where those files were. One that still needs one of them finds it isn't uploaded and sends it
again, which calls the removal off.

Backups from before still name the files. Restoring one brings the documents back without them,
and a test doesn't count them as missing: the server says they were removed.

## When it runs

- **Daily**, while backupd runs automatically (not `--manual`): once the last offsite
  backup is a day old. After a failure it tries again an hour later.
- **On demand:** `offsite_back_up` (`osctl backup offsite now`).
- **Throttled:** uploads go no faster than `limit` bytes a second, 1 MB/s at first, to
  leave a home connection room. It doesn't yet wait for the network to be idle.
- One offsite backup at a time; it runs beside a USB backup.
- Before uploading it asks the vault's room, so a full vault is reported as `full`.
  Uploads also send `Expect: 100-continue`, so the server's refusal of an upload that
  won't fit comes before the body.

## Testing a backup

A backup is only proven by a restore, so `offsite_test` (`osctl backup offsite test`)
does one, without touching the live data
([`restore.rs`](../crates/backupd/src/offsite/restore.rs)):

1. It downloads this device's newest backup, checks every piece against its SHA-256,
   and rebuilds a database in `/data/backup/restore-test`. Blobs (photos, music) are
   checked against their names as they come and not written, so the test needs room for
   the documents only. It refuses to start if that would leave less than 512 MB free.
2. It compares each document with the live one: its data, its Loro history, its type,
   times and creator. One edited, made or deleted since the backup is counted as that;
   any other difference, or a document that didn't come back, is a problem, and is
   named in the answer and the log.
3. It deletes the copy, unless asked to keep it (`osctl backup offsite test keep`),
   which writes the blobs too and needs room for them.

Part of the backup missing from the server, or damaged there, is a problem too, and is
sent again with the next backup. The server never replaces an object, so a damaged one's
contents go up under another name (the record keeps the damaged names).

backupd tests the newest backup by itself once a week, and after a test that found
problems, as soon as there's a newer backup. It starts 15 minutes after backupd does at
the earliest; a test that couldn't be finished (no network, no room, a restart) is tried
again an hour later, or once backupd is up again. It carries on from there: each blob
that came back whole is noted in `offsite.db`, and isn't downloaded again for a week or
until a test gets to the end. Only the packs, with the documents, come again. A backup
doesn't wait for a test: the test stops after the file it's on. After every backup, the manifest and up to four objects are also read back and
decrypted; the backup counts only if they're whole. When a place's backups need the
person, see `places` in [api.md](api.md) and [`health.rs`](../crates/backupd/src/health.rs).

The rebuilt database has a Loro peer id of its own, not the backed-up device's: the
device may have synced edits made after the backup, and new ones under the same id would
reuse their numbers (`crates/db/src/import.rs`).

## Keys and settings

- **In secretsd** (`offsite`): the server's address, the signing key (from the
  recovery code) and the vault key. Not the recovery code.
- **In the record:** `leave_out_mail`, `limit`, when it last checked with the server,
  and the last 60 backups' reports.
- backupd is a system service, so it already has the network: the `network` grant
  #144 mentions is for apps.

## Measured on the Pi

2026-12-07, the Pi 4 (2.2 GB database of 204,000 documents, 296 blobs of 615 MB)
backing up to backup.josh.earth over home Wi-Fi:

| | |
|---|---|
| Setup (enrol, key file) | 2 s |
| First backup, mail left out | 742 documents and 162 blobs, 595.6 MB; 36 objects, 570 MiB on the server |
| Left out as mail | 203,249 documents, 474.8 MB of snapshots and changes (never read) |
| Upload rate | 0.9 MB/s at the default 1 MB/s limit; 2.8 MB/s with no limit |
| Network cut off halfway (a blackhole route to the server) | noticed after ~60 s, reported as the status's error |
| Resumed by hand | 295.3 MB more, after 300.5 MB before the cut: nothing sent twice; 105 s unlimited |
| Unchanged, run again | 0 pieces, 267 KB (the manifest), 7 s |
| One new note | 1 piece, 268 KB, 3 s |

So the first backup takes about 11 minutes at the default limit, and a day's
increment is the manifest (~360 bytes a document kept, 267 KB here) plus what
changed. With mail included the manifest would list all 204,000 documents, about
70 MB every day: the reason for manifests in parts below.

## Not yet

- Restoring onto a device (#146): replacing the live database with the rebuilt one, and
  doing so on a fresh card from the recovery code. Testing a backup (above) does all
  but that last step.
- Pruning old backups and repacking (#147); changing the recovery code from the device.
- Waiting for the network to be idle before uploading.
- Manifests in parts: each backup sends the whole list of documents again (see the
  measurements), which is fine with mail left out and heavy with it included.
