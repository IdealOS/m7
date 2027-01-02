# backup-server: running the offsite backup server

`backup-server` (`crates/backup-server`) is where devices send offsite backups: step
#143 of the offsite backup and sync epic (moxonhq/moxon-os#142, design in Spike K). It
stores encrypted objects and snapshot manifests it never reads. Devices can add and
read but never delete or overwrite, so a compromised device can't destroy old
backups; pruning takes an admin credential. They can only ask for an object to be
removed 30 days later (see "Removing what the user erased").

**Status:** the server and the encryption (#145, `docs/backup-encryption.md`) are
built and tested, and `backup.josh.earth` runs it. backupd backs up to it (#144,
`docs/offsite-backup.md`); restoring onto a device is #146. Each device is given its
server's address, so anyone can run their own.

## How it fits together

```text
device (backupd)  --HTTPS-->  web server (TLS, backup.josh.earth)  --HTTP-->  backup-server on 127.0.0.1:8470 (pm2)
                                                                               DATA/registry.json, audit.log, vaults/
```

- One static Linux binary (x86_64 or aarch64), cross-compiled on a Mac. The server
  needs pm2 (and so Node), not Rust.
- Plain HTTP on localhost; your web server ends TLS and forwards to it.
- A **vault** is one person's space, with a quota; their devices share it, so a blob
  two devices back up is stored once. A **credential** is a device's Ed25519 public
  key, enrolled in a vault as `device` or `admin`. Devices enrol with one-time
  **invite codes** made on the server.

## First-time setup

### 1. Root's part, once: DNS, the directory, nginx

`deployman` has no sudo, and `/projects` belongs to `josh`, so these need root:

1. A DNS `A` record: `backup.josh.earth` → josh.earth's address (139.177.206.227).
2. The app's directory, owned by `deployman`, as the other apps' are:

   ```bash
   sudo install -d -o deployman -g deployman /projects/backup-server
   ```

3. Once DNS answers, a certificate and the nginx site. The deploy (step 2) copies
   `crates/backup-server/deploy/nginx-backup.josh.earth.conf` into the directory; it's
   laid out like the server's other sites (certbot's certificate and options), and
   streams uploads instead of buffering them:

   ```bash
   sudo certbot certonly --nginx -d backup.josh.earth
   sudo cp /projects/backup-server/nginx-backup.josh.earth.conf /etc/nginx/sites-available/backup.josh.earth
   sudo ln -s /etc/nginx/sites-available/backup.josh.earth /etc/nginx/sites-enabled/
   sudo nginx -t && sudo systemctl reload nginx
   ```

The signature on each request covers its path and query, so nginx must pass them
through unchanged (the site does). For another web server, a Caddy equivalent:

```caddy
backup.josh.earth {
    request_body {
        max_size 260MB
    }
    reverse_proxy 127.0.0.1:8470 {
        flush_interval -1
    }
}
```

### 2. Deploy

From a checkout on the Mac:

```bash
tools/deploy-backup-server deployman@josh.earth
```

It signs in with `deployman_private.key` beside the checkout, as the other apps'
pm2 deploys do (or `BACKUP_SERVER_DEPLOY_KEY`), asks the server for its architecture (`uname -m`), builds the matching static
binary (`tools/build-backup-server`; the first time, it adds the Rust target), copies
the binary and `crates/backup-server/deploy/ecosystem.config.cjs` to
`/projects/backup-server` (or the directory given second), and runs `pm2
startOrReload`. Data goes in `/projects/backup-server/data` unless
`BACKUP_SERVER_DATA` is set where pm2 runs. Then:

```bash
curl https://backup.josh.earth/v1/status
```

should print `{"api":1,"service":"backup-server","version":"0.1.0"}`. Run `pm2 startup`
once on the server, if you haven't for your other apps, so pm2 comes back after a reboot.

### 3. A vault, and an invite for each device

On the server (`ssh deployman@josh.earth`), with `BACKUP_SERVER_DATA` set or `--data`
given:

```bash
cd /projects/backup-server
bin/backup-server --data data new-vault josh                   # 10 GB (--quota 20G for more); prints its id
bin/backup-server --data data invite VAULT_ID --name pi        # prints a one-time code
```

A code is good for 24 hours (`--expires 7d` for longer) and one enrolment. On the
device you'll enter the server's address and the code (from #144 on); the device
derives its key pair from its recovery code, proves it holds it, and is enrolled. `--role admin` makes a code
for an admin credential, which can delete (used by pruning, #147).

## Running it

```bash
bin/backup-server --data data list                    # vaults with usage, credentials, pending invites
bin/backup-server --data data revoke 3f9a1c           # a credential (by key prefix) can't be used again
bin/backup-server --data data set-quota VAULT_ID 20G
bin/backup-server --data data removals VAULT_ID       # what devices asked to have removed, and when it goes
bin/backup-server --data data keep VAULT_ID all       # call that off (or for one object, by name)
pm2 logs backup-server                                # or logs/backup-server.log
```

These change `registry.json` under its lock, and the running server picks the change
up on its next request: a revoked key is refused at once, without a restart.

`data/audit.log` holds one JSON line for every upload, delete and enrolment, and
every refused one, with the key that asked. It's never rewritten by the server.

**Back up the server's `registry.json`** with the rest of the machine. Losing it
loses the credentials (every device enrols again), not the backups. The backups
themselves are encrypted on the devices, so a copy of `data/` is useless without a
recovery code.

## The API

All of it under `/v1`, JSON errors as `{"error": "..."}`. Every request but
`GET /v1/status` is signed (`crates/backup-server/src/auth.rs`): an Ed25519
signature over the method, path and query, time (within 5 minutes of the server's)
and the body's SHA-256, in `x-backup-key`, `x-backup-time`, `x-backup-content-sha256`
and `x-backup-signature`.

| Request | What it does |
| --- | --- |
| `GET /v1/status` | The service and its version; no signature |
| `POST /v1/enrol` | `{"code", "name"}`: trade an invite code for a credential (the signing key) |
| `POST /v1/rotate` | `{"new_key", "proof"}`: move the caller's credential to a new key, revoking the old (a new recovery code). `proof` is the new key's signature of the pair |
| `POST /v1/leave` | Revoke the caller's own credential, as a device leaving the vault does. What it stored stays |
| `GET /v1/vault` | The caller's vault: quota, bytes used, counts, limits, the caller's role |
| `HEAD`, `GET /v1/objects/NAME` | Whether an object is stored, and its bytes. Names are 64 hex digits |
| `PUT /v1/objects/NAME` | Store: 201 stored, 200 already there; never overwritten |
| `DELETE /v1/objects/NAME` | Admin only |
| `PUT /v1/removals/NAME?over=SHA256` | Ask for object NAME to go 30 days from now: `{"stored", "due"}`. With a body, sealed and of the same size, that takes the object's place instead. `over` is the SHA-256 of the waiting replacement it was made from, left out if there is none; 409 if another came first |
| `GET /v1/removals/NAME` | `{"pending": [...], "removed"}`: what's waiting, and whether the object was deleted or replaced |
| `GET /v1/removals/NAME/replacement` | The newest replacement waiting |
| `GET /v1/objects?after=NAME&limit=N` | Names, sizes and times in order, 1000 at a time; `next` continues |
| `/v1/manifests/NAME`, `/v1/manifests` | The same for snapshot manifests (names: letters, digits, `.` `_` `-`) |
| `POST /v1/sync/logs/LOG` | Append a sealed sync record (up to 4 MB) to log LOG (64 hex digits); `{"seq"}`. Counts toward the quota |
| `GET /v1/sync/changes?after=N&limit=M` | The vault's sync records after sequence number N, binary (`backup_crypto::sync::encode`), the last number in `x-sync-last`. See `docs/sync-protocol.md` |

An upload needs `Content-Length`; it's refused from its headers alone if it's too
big (413) or over quota (507), so a client sending `Expect: 100-continue` hears that
before sending the body. It's checked against its declared SHA-256 as it streams to
a temporary file, which is synced and then hard-linked into place: a link fails if
the name is taken, so two uploads racing can't overwrite each other, and an
interrupted upload leaves nothing. Each credential may make 50 requests a second on
average (bursts of 500); enrolments are limited to one a second server-wide.

## Removing what the user erased

Deleting something permanently from every device removes the server's copy of its files
too, 30 days later (`crates/backup-server/src/removals.rs`). The wait is the server's, by its own clock (`serve
--removal-wait` changes it), so a stolen device can't destroy backups before anyone
notices. Nothing changes until it's over, and it's called off when:

- a device uploads the object again, which one that still needs the file does;
- someone runs `backup-server keep`;
- the device that asked is revoked, for everything it asked for. So if a device is
  stolen, **revoke it within 30 days**.

A small file shares its object with documents and other files. For those the device
sends a copy of the object with the file's bytes blanked out, which takes its place
after the wait. The server looks for what's due when it starts and every hour, and
`audit.log` records each request and removal. Manifests and sync records can't be removed this way,
so the server keeps what a document said (sealed, as everything is), but not its files.

## What the server can and can't see

- It can't read anything stored, or tell which files a device holds: objects are
  encrypted on the device and named by a keyed hash (#145).
- It does see how many objects a vault holds, their sizes, when they arrive, and
  which key sent them.
- It holds only public keys, so a copy of `registry.json` can't be used to act as a
  device.
- A device credential can't delete or overwrite anything, only ask for it 30 days ahead. Someone who takes over a
  device can fill its vault up to the quota, and read its (encrypted) backups.
- There are no limits per IP address: put those in the web server if the server is
  attacked. Signature checks come before anything else, so unenrolled callers get
  nothing but `401`s and the status page.
