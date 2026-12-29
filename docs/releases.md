# Releases for beta testers

Written 2026-11-23 as a plan. The release image and the workflow that builds it exist
(below); updates that keep `/data` don't yet.

## Making a release

1. On GitHub's Actions tab, run **Release image** on main with a version such as
   `0.1.0-beta.1` and **draft** ticked (`.github/workflows/release-image.yml`). It takes
   about two hours, and makes a draft pre-release with `moxon-rpi4-VERSION.img.xz`,
   `SHA256SUMS` and `manifest.json`. (Without the tick the files are only kept with the
   run, for a month.) Only people who can write to the repository see a draft.
2. Flash the draft's image and try it on a Pi 4.
3. Press Publish on the draft. That makes the tag, and a published release can't be
   changed.

On a Mac, or a Linux ARM machine, `RELEASE=0.1.0-beta.1 tools/build-image rpi4` builds the
same image, and on Linux `tools/pack-release 0.1.0-beta.1` checks and packs it.

A release image is the dev image without what makes that one easy to get into: no
development SSH key, no SSH until its owner turns on Allow SSH in Settings (which gives
them a password), no writable `/opt/idealos` overlay and no
`/data/session.conf`. Its version is in `/etc/os-release` and Settings' About.
`tools/pack-release` looks for each of those inside the finished image, and refuses one
that has any.

## Where releases live

GitHub Releases on moxonhq/moxon-os, not Actions artifacts. Artifacts expire (90 days by
default) and need a GitHub login to download; a release asset on a public repo has
a stable public URL that a person, a script or a device can fetch. Each asset may
be up to 2 GiB.

Each release, tagged like `v0.3.0-beta.1`, carries:

| Asset | For |
| --- | --- |
| `moxon-rpi4-<version>.img.xz` | First install: flash an SD card. |
| `moxon-rpi4-<version>.raucb` | Updates: a signed RAUC bundle holding one root filesystem. |
| `manifest.json` | What devices read to find updates: version, bundle URL, SHA-256, minimum version it can update from. |
| `SHA256SUMS` | Checking downloads by hand. |

Betas are GitHub prereleases. The version goes into `/etc/os-release`, so bug
reports say which build they came from.

## First install

The raw `sdcard.img` is about 2.3 GB: two 1 GiB root slots (about 310 MB used in
each), a 64 MiB boot partition and a 256 MiB data partition, which grows to fill
the card on first boot. Most of it is empty, so it compresses to about 450 MB. Testers flash it with Raspberry Pi Imager or balenaEtcher. Pi Imager can also
read a custom OS list from a JSON URL, which could later list idealos in its menu.

## Updates

Reflashing wipes `/data`, so updates go through RAUC (planned for M8):

- The Pi image already has `root-a` and `root-b` partitions
  (`image/board/rpi4/genimage.cfg`). An update writes the bundle to the inactive
  slot, switches the boot slot and reboots. If the new slot doesn't boot and
  confirm itself healthy, the bootloader falls back to the old one.
- Devices find updates from a plain file, without the GitHub API's rate limit:
  `https://github.com/moxonhq/moxon-os/releases/latest/download/manifest.json` always
  points at the newest stable release. "Latest" skips prereleases, so the beta
  channel needs its own pointer: a moving `beta` tag, or a JSON file on GitHub
  Pages.
- Bundles are signed; devices trust a certificate built into the image. The
  private key lives off GitHub (or in Actions secrets, once CI builds releases).

## Must be settled first

- **Rollback and the database.** `db::Store` refuses a database whose schema is
  newer than its build (`SCHEMA_VERSION`). If an update migrates the database and
  then rolls back, the old slot's dbd can't open it. So an update should
  migrate the database only once the new version has proved healthy (#685).
  Restore points ([api.md](api.md)) bring back documents, not the old schema.
- **Private testers.** The repo is public, so its releases are too. A closed beta
  would need another place to host images and manifests.

## Open question

For the first beta, either testers reflash for each release (losing `/data`, and
needing only the release image and the release script), or RAUC comes forward
from M8 so their data survives updates.
