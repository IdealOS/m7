# Offsite backup encryption and the recovery code

Step #145 of the offsite backup epic (moxonhq/moxon-os#142): everything a device sends to
its backup server (`docs/backup-server.md`) is encrypted on the device first, under
keys that come from a twelve-word **recovery code**. The code is in
`crates/backup-crypto`; backupd uses it from #144 on, and restore from #146.

**Status:** built and tested, including a restore through a real server with only
the code and the server's address, and measured on a Pi 4 (see the end). backupd
uses it (#144, `docs/offsite-backup.md`); there's no Settings screen yet.

## For people: the recovery code

At setup the device shows twelve words, once, and asks for them back to make sure
they were written down. The code is the only way to read the backups: the server
can't, and nobody else has a copy. Settings shows this advice with it
(`backup_crypto::STORAGE_ADVICE`):

> This recovery code is the only way to get your backups back if this computer is
> lost or its card fails. Nobody else has a copy, not even the backup server: without
> these twelve words your backups can't be read by anyone, including you.
>
> Keep it somewhere safe that isn't this computer:
>
> - Write it on paper and put it with your important documents, or
> - Save it in a password manager (1Password, Bitwarden, Apple Passwords), as a secure note.
>
> Don't keep it only in a file or a photo on this computer, in an email, or in a chat:
> if this computer is lost, those go with it, and anyone who finds the code can read
> your backups.
>
> You'll need it to set up a new card from your backups, or to change the code.

Typing it back is forgiving: any case, any separators or numbering, and just the
first four letters of each word (every word in the list is unique in its first
four). A checksum catches almost every wrong or swapped word, and the error says
which word isn't in the list.

Losing the code while the device still works isn't a loss: change it (below) and
write down the new one. Losing both the device and the code loses the backups.

## How it works

```text
recovery code (12 words, 128 bits)
  ├─ HKDF ──────────────► signing key (Ed25519): the device's credential on the server
  ├─ HKDF ──────────────► key file name ("keyfile-…"), a manifest on the server
  ├─ HKDF ──────────────► reset key (X25519): opens the password vault's key
  └─ Argon2id (salt and settings in the key file) ─► wrapping key
                                                       └─ unwraps ─► vault key (random, 32 bytes)
                                                                       ├─ HKDF ─► pack key
                                                                       ├─ HKDF ─► blob key
                                                                       ├─ HKDF ─► manifest key
                                                                       └─ HKDF ─► name key (HMAC object names)
```

- **The words** are the BIP-39 English list (2048 words, from the `bip39` crate, CC0):
  twelve hold 128 random bits plus a 4-bit checksum.
- **The vault key** is random and encrypts everything, through a key per object
  kind. It never changes, so a new recovery code only re-wraps it. The device keeps it
  in secretsd for daily backups and forgets the code once setup is done.
- **The key file** holds the vault key wrapped (XChaCha20-Poly1305) under a key from
  Argon2id of the code, with its random salt and settings. It's stored on the server
  as a manifest named from the code, so a fresh card can find it.
- **The signing key** comes from the code through HKDF, not Argon2: a fresh card has to
  sign in before it can fetch the key file holding Argon2's salt and settings. That's
  sound because the code has 128 random bits, too many to guess however fast each guess
  is. Argon2 protects the wrapped vault key on top, and its settings can change per key
  file. A key file asking for more than 1 GiB or 16 passes is refused, so a tampered
  one can't exhaust a 2 GB Pi.
- **The reset key** lets the code reset a forgotten passphrase of the password vault
  (#790). passwordsd's vault key is sealed to its public half, which the device keeps:
  X25519 with a fresh key pair, HKDF over the shared secret and both public keys, then
  XChaCha20-Poly1305. The private half comes only from the code, so the device, its
  backups and the server can't open the vault, whatever else they hold. Anyone with the
  code *and* the vault (from the device, a drive, or the decrypted backup) can.
- **Objects** (packs, blobs, manifests) are encrypted in 1 MiB chunks with
  XChaCha20-Poly1305, the STREAM construction: each chunk's nonce holds a random
  prefix, its number and a last-chunk flag, and the header and the object's name are
  associated data. A changed, dropped, reordered or cut-off chunk, or an object passed
  off under another name, fails to decrypt. Memory stays at one chunk whatever the
  object's size, and `encrypted_len` gives the exact size first, for Content-Length.
- **Object names** are the HMAC-SHA256 of the kind and the plaintext's SHA-256 under the
  name key: a blob gets the same name from any of the vault's devices, so it goes up
  once, while the server can't tell whether a device holds a file it knows.
- **ChaCha20, not AES:** the Pi 4's Cortex-A72 (BCM2711) has no ARMv8 crypto
  extensions, so AES runs in slow software there.

```text
object:   "IDBK" | 1 | kind | log2(chunk) | nonce prefix (19) || chunk ciphertext | tag (16) || ...
key file: {"format": "idealos-backup-keyfile", "version": 1,
           "kdf": {"algorithm": "argon2id", "memory_kib", "iterations", "parallelism", "salt"},
           "vault_key": hex(nonce 24 | encrypted key 32 | tag 16), "created"}
```

## Setting up, restoring, changing the code

**Setup** (backupd, #144): make the code, show it with the advice and have it typed
back; make the vault key and seal the key file; enrol the code's signing key with
the server's invite code; upload the key file; keep the vault key and signing key in
secretsd.

**Restore onto a fresh card** (#146): the person types the server's address and the
code; the device signs in with the code's key, fetches the key file, opens it
(about a second of Argon2) and downloads and decrypts the backup.

**Check the code** (`offsite_check_code`): it has to open the key file on the server.
That also gives passwordsd the reset key, which devices set up before it existed lack.

**Change the code:** open the key file with the old code (or take the vault key from
secretsd), seal it under the new code and upload it, then `POST /v1/rotate` from the
old key to the new one. The server moves the credential and revokes the old key in one
step: the new key must sign the pair to show it's held, and a key can't add another.
Nothing is re-uploaded. The old key file stays on the server, but only enrolled keys
can read anything there and the old code's key is revoked, so the old code is dead.
An admin can delete the old key file.

## What it doesn't cover yet

- All of a vault's devices that share a code share one signing key. Separate keys per
  device come with pairing devices for sync (#150).
- Leaving mail out of offsite backups (it's on Gmail, and most of the database) is a
  backupd setting, on by default (#144).

## Measurements

`backup-crypto-bench [MiB]` (built with `cargo build --release -p backup-crypto`): one
core, in memory, 64 MiB. The Pi 4 (2 GB, Rev 1.5, at 192.168.86.51) was measured on
2026-12-06 running the desktop, idle (load 0.2), at 51–55 °C, twice; its range is shown.

| | Pi 4 | Mac (Apple silicon) | aarch64 Linux VM on it |
| --- | --- | --- | --- |
| Argon2id, 64 MiB, 3 passes (**default**) | **0.72–1.06 s** | 0.13 s | 0.18 s |
| Argon2id, 32 MiB, 3 passes | 0.35–0.43 s | 0.06 s | 0.11 s |
| Argon2id, 64 MiB, 2 passes | 0.58 s | 0.10 s | 0.14 s |
| Argon2id, 128 MiB, 2 passes | 1.03–1.20 s | 0.27 s | 0.33 s |
| Encrypt (XChaCha20-Poly1305) | 91–125 MB/s | 475 MB/s | 219 MB/s |
| Decrypt | 120 MB/s | 340 MB/s | 329 MB/s |
| SHA-256 | 125 MB/s | 194 MB/s | 186 MB/s |
| An object name | 7.5 µs | 4.7 µs | 5.3 µs |

What they settle:

- **The default Argon2 settings stay:** about a second on the Pi 4, as #145 asked, in
  64 MiB of its 2 GB. Opening the key file happens at restore and when the code changes,
  never during daily backups.
- **Encryption doesn't limit uploads:** about 100 MB/s on one core, against a home
  connection's few MB/s up (and the SD card's ~40 MB/s reads). A daily backup that
  uploads 100 MB of changed pages spends about a second encrypting.
- **ChaCha20 was the right choice:** the Pi's CPU flags are
  `fp asimd evtstrm crc32 cpuid`, with no `aes`, `pmull` or `sha2`, so AES-GCM would run
  in table-based software there, slower and open to timing attacks.
