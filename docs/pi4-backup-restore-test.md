# Pi 4 test plan: back up to a USB stick, restore onto a new card

> Written when a backup was a copy of the whole database. Backups are now only the
> documents, without mail ([api.md](api.md#backup-backups-to-a-usb-drive-and-offsite)),
> so the sizes and times below no longer apply, and a restored device keeps its own name.

**Status:** not run. Written 2026-12-02 from the code on main (b7eac41) and a
read-only look at the Pi 4 the same day.

## Question

Does M8 meet its "done when" on real hardware: after the data partition is gone,
does a restore from a USB stick bring back every document and blob?

backupd, restore and Settings > Backup were built on 2026-11-26 (d71a08c) and
tested only against a directory standing in for a drive and in QEMU against an
exFAT disk. Since then, dbd's snapshots became page snapshots (32c7f52), which
backupd now exports to the drive, and the Pi's database has grown far past
anything the tests used.

## The Pi as it stands (read 2026-12-02)

| | |
|---|---|
| Board | Raspberry Pi 4 Model B Rev 1.5, 2 GB, at 192.168.86.51 |
| Kernel | 6.12.47, built 2026-11-28: `exfat` and `vfat` are in `/proc/filesystems`, so it can use a stick without reflashing |
| `/data` | 12.1 GB, 7.3 GB used, 4.2 GB free |
| Database | `idealos.db` 4.43 GB (+ 57 MB WAL); 82,034 documents of 12 types, 86,011 change sets |
| Blobs | 116, 388 MB |
| Snapshots | `pages.db` 1.83 GB |
| Device | `52323ae8650e73f1` |
| Drives | none plugged in |

So a backup will copy a ~4.4 GB database file and 388 MB of blobs, and a restore
copies them back.

## What to find out

1. Whether backupd finds a real stick, mounts it and sets it up.
2. How long the first backup takes, and how big it is on the stick.
3. How long a second backup takes, and what it copies (it should copy no blobs,
   but the whole database again).
4. Whether a restore onto a freshly flashed card brings back every document and
   blob, and makes that card device `52323ae8650e73f1`.
5. How much space the restore needs on the new card, and what dbd's snapshots do
   right after it.
6. What doesn't come back (expected: Wi-Fi, secrets, permission grants).

## What to have

- **A USB stick of 64 GB or more**, USB 3 if possible. Each backup is a whole
  copy of the database (~4.4 GB here), and backupd keeps 30 per device, so
  backups would need ~135 GB eventually. A 64 GB stick is enough for this
  test. Use a stick you can erase.
- **A second SD card, 32 GB or more.** Restore onto it rather than reflashing
  the Pi's own card, so the original stays untouched as a fallback. A 16 GB card
  should fit (see step 5), but only just.
- A keyboard and mouse on the Pi for the Settings steps.

## Prep on the Mac

### 1. Bring the Pi and a new image to the same build

A restore refuses a database from a newer build than the dbd reading it
(`SCHEMA_VERSION`). The Pi runs whatever `make deploy` last put in its
`/data/dev-overlay`, which the new card won't have. So deploy current main to the
Pi, then build the image from the same commit:

```bash
make deploy HOST=192.168.86.51
```

```bash
make image-rpi4
```

The 11-28 image in `image/output/rpi4` is too old: it predates page snapshots
(`SQLITE_ENABLE_DBPAGE_VTAB` is in the Buildroot package only since 32c7f52).

### 2. Format the stick as exFAT

Find it with `diskutil list external`, then (this erases it):

```bash
diskutil eraseDisk ExFAT IDEALBAK MBR /dev/diskN
```

MBR keeps it to one partition. With GPT, macOS adds a FAT32 EFI partition
that backupd ignores (it takes only exFAT volumes), but importd and the
Files app would list it.

### 3. Flash the second card

```bash
tools/flash-sd /dev/diskM rpi4 "YourSSID"
```

The SSID presets Wi-Fi, since backups don't carry Wi-Fi passwords. Put the card
aside until step 8.

## On the Pi

Run these over SSH (`ssh -i image/output/dev-key root@192.168.86.51`) unless
the step says Settings. Keep `/data/log/session.log` open in a second shell
(`tail -f /data/log/session.log | grep -E 'backupd|dbd'`) the whole time.

### 4. Before: record the source

```bash
osctl bus call db stats > /tmp/before-stats.json; cat /tmp/before-stats.json
```

```bash
find /data/db/blobs -type f | sed 's|.*/blobs/||; s|/||' | sort > /tmp/source-blobs.txt; wc -l /tmp/source-blobs.txt
```

Pick three things to check by eye after the restore, and note them: a note or
document you edited recently (Editor), an album with its cover (Music) and a
photo (Gallery). Note a document's id and run `osctl db history ID` to keep its
history too.

### 5. Plug in the stick and set it up (Settings)

Plug the stick into a blue USB 3 port. Within 5 s, `osctl backup status` should
list it (as `sda1`), with its size and free space and `set_up: false`.

Then in **Settings > Backup**, choose **Use for backups**. That only creates the
`idealos-backup` folder; backupd's next look (within 5 s) finds a backup drive
with no backup of this device and starts the first one on its own. Record from
the page and the log:

- whether the drive appeared without a refresh;
- the progress text while it runs;
- the log's `backed up to sda1: …` line (blobs and bytes copied);
- how long it took (log timestamps).

On the stick there should now be `idealos-backup/52323ae8650e73f1/backup-<ms>-<change set>.db`
and `idealos-backup/blobs/`. Run `osctl backup status` again for its free space.

If it fails, the log line from backupd says why; note the error code
(`not_found`, `busy`, `not_set_up`, `failed`) and whether a `.incoming-…` file
was left on the stick.

### 6. A second backup, timed

```bash
start=$(date +%s); osctl backup now sda1; echo "$(( $(date +%s) - start )) s"
```

Expect `blobs_copied: 0` and `bytes_copied` about the database's size: the
database is copied whole each time; only blobs are incremental.

Then record the source again, since Mail may have synced meanwhile:

```bash
osctl bus call db stats
```

If `docs` and `change_sets` match step 4, those numbers are what the restore
should bring back. If not, use the numbers from just after this backup, and the
change set in the newest backup's name (`osctl backup list sda1`).

### 7. Plug-in backup (optional, needs an hour)

Unplug the stick, wait more than an hour, plug it back in. A backup should start
on its own within 5 s (its newest is over an hour old). Check the log. Skip if
short on time; the code path is covered in QEMU.

### 8. Restore onto the new card

Shut down the Pi (`poweroff`), take out its card and keep it safe, and boot from
the card flashed in step 3. It grows `/data` on first boot, joins Wi-Fi and
comes up as a different device. Find it on the network (it may get a new
address), then:

```bash
osctl bus call db stats
```

```bash
df -h /data
```

Record its device id (not `52323ae8650e73f1`) and free space. Plug in the stick.

In **Settings > Backup**, choose **Show backups**, then **Restore…** on the newest
backup, and confirm. Record:

- how long it took (log timestamps for blobs, then dbd's restore);
- `df -h /data` during and after;
- `ls -la /data/db/snapshots` after: the backup is copied in as a whole-file
  snapshot (~4.4 GB) before dbd restores it, so the card holds the database
  twice.

Space needed: about 0.4 GB of blobs + 4.4 GB for the copied-in backup + 4.4 GB
for the restored database, so ~9.3 GB. A 16 GB card's `/data` comes to about 12 GB.

**Watch dbd's 10-minute limit.** backupd gives dbd 10 minutes to restore
(`DB_TIMEOUT`). Copying 4.4 GB onto an SD card at 15–20 MB/s takes 4–5 minutes,
so it should fit, but a slow card might not. If the restore times out, note it:
the fix is a longer timeout or progress from dbd, not a faster card.

### 9. After: check everything came back

```bash
osctl bus call db stats
```

- `device` is `52323ae8650e73f1`.
- `docs`, `types`, `change_sets` and `blobs` match step 4 (or step 6).

```bash
find /data/db/blobs -type f | sed 's|.*/blobs/||; s|/||' | sort > /tmp/target-blobs.txt
```

Copy both lists to the Mac (`scp`), then check every source blob is on the new
card (the new card may have a few of its own as well):

```bash
comm -23 source-blobs.txt target-blobs.txt
```

It should print nothing. Check the three things from step 4 by eye, and that
`osctl db history ID` lists the same history.

Then check what dbd does with its snapshots. It checks 10 minutes after starting,
so restart the session, or wait, and look at `ls -la /data/db/snapshots` and
`df -h /data`. Does it take a page snapshot, skip one for lack of room, or prune
the copied-in backup?

### 10. What didn't come back

Expected to be missing on the new card, and worth confirming:

- Mail's Google sign-in and SMB share passwords (`/data/secrets`): Mail
  should show its mail but need signing in again.
- Wi-Fi networks other than the preset one.
- Permission grants (`/data/perm/grants.db`): apps that asked for access may ask
  again.
- `/data/session.conf` changes and anything `make deploy` put in the overlay.

Note anything else that's missing or surprising.

### 11. Put the Pi back

Power off, put the original card back in, boot. It should be as it was in step
4, plus the snapshots the two backups took (and whatever Mail synced): nothing
in this plan writes anything else to it after step 1's deploy.
Don't leave both cards running on the network: they both claim device
`52323ae8650e73f1`.

## Results

Fill in:

| | |
|---|---|
| Stick (make, size, USB 2/3) | |
| First backup: time, bytes on the stick | |
| Second backup: time, blobs copied, bytes copied | |
| Stick free space after two backups | |
| New card size, `/data` free before the restore | |
| Restore: time, peak space used | |
| Stats match (device, docs, change sets, blobs) | |
| `comm` output | |
| Snapshots after the restore | |
| Missing after the restore | |

## Deciding

- **M8 is done** if the restore brings back every document and blob and the
  device id, without manual steps beyond the Settings page. Tick its boxes in
  `docs/implementation-plan.md` and write the numbers into the README's Backups row.
- **If the restore fails or times out:** fix it before calling M8 done, with a
  regression test that reproduces it in the backupd service tests.

### Likely follow-ups, whatever happens

The code shows these already; the test gives them numbers:

- **Backups are whole database copies, 30 kept.** At ~4.4 GB each that's
  ~135 GB per device, and a 64 GB stick fills after ~14 daily backups. backupd
  reads the drive's free space for Settings but doesn't check it before writing,
  so a full stick fails mid-backup. Options: keep backups by size, not count;
  or store page snapshots on the drive, the way dbd now stores its own, so a
  day's backup costs what changed.
- **A restore needs room for the database twice** (the copied-in backup and the
  restored copy). Restoring straight into place would halve that.
- **What backups leave out** (secrets, Wi-Fi, permission grants) is by design for
  now: secrets need encrypted backups first (see "Later: encryption, recovery
  and system updates" in the implementation plan).

## Not covered

- Encrypted backups and a recovery boot: not built (Later).
- Two devices sharing one stick: tested in backupd's unit tests, not here.
- Drives formatted as FAT32, NTFS or APFS: backupd uses exFAT only.
- USB SSDs: the Pi's kernel has both `usb-storage` and `uas`, so one should
  work, but this plan uses a stick.
