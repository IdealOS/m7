# Moxon agent instructions

These add to, and where they conflict override, `~/projects/AGENTS.md`.

## Branches and worktrees

Several agents now work on this repo at once, so each feature or bug fix gets
its own git worktree on its own branch, and lands on `main` through a pull
request.

- Start every feature or bug fix in a new worktree on a new branch cut from an
  up-to-date `main`. Don't edit, commit or test the work in the main checkout.
- One feature or bug per branch. Unrelated work goes in another worktree.
- Land it with a pull request (`gh pr create`). Never merge a branch into
  `main` locally or push to `main`; `main` changes only by merging a PR on
  GitHub.
- Before opening the PR, bring the branch up to date with `origin/main` and run
  the checks again, so what's tested is what merges.
- When the PR has merged, remove its worktree and delete the branch.

Everything else about git still applies: ask before committing, pushing,
opening a PR or merging one unless told otherwise, and never discard
uncommitted changes.

## Using the Pi

There is one physical Raspberry Pi 4 (192.168.86.51), and every session shares
it. Take turns on it with a lease, which is kept on the Pi itself:

    tools/pi-who 192.168.86.51                     # who holds it, for what, how long
    tools/pi-claim 192.168.86.51 "deploy dbd, time the index build"
    tools/pi-claim 192.168.86.51 "read the log" --shared --minutes 10
    tools/pi-release 192.168.86.51

1. Claim the Pi before you use it, and release it when you're done. Claim it
   **exclusively** (the default) for anything that restarts `session`,
   reboots, flashes or changes the display, and for any timing or benchmark
   run. Claim it `--shared` for read-only looks such as `tools/pi-state` and
   `tools/pi-shot`. An exclusive claim refuses while anyone else holds a
   lease (`--wait N` waits up to N minutes instead). Shared claims overlap. A
   lease lasts 30 minutes unless you pass `--minutes N`. Claiming again renews
   it, and an expired lease counts as free. `tools/deploy-to-pi`,
   `tools/deploy-one`, `tools/pi-report`, `tools/spike-pdf` and
   `PI_HOST=… tools/flash-sd` refuse to run without your exclusive lease. The
   owner is your branch, or `PI_LEASE_OWNER` if you set it.
2. Keep your files under `/data/<branch>/`, with each `/` in the branch made a
   `-` (branch `claude/foo` uses `/data/claude-foo/`; `tools/pi-claim` prints
   it), not loose in `/data`.
3. Don't overwrite another session's binaries in `/opt/idealos/bin` without an
   exclusive lease.
4. Say in your notes what you left on the Pi: binaries pushed to
   `/opt/idealos`, files under `/data`, a changed `/data/session.conf`, and
   anything still running.
5. Don't copy `/data/dev-overlay` aside before a deploy: each copy fills 0.9 GB of
   a 12 GB partition. `tools/deploy-to-pi` keeps the last five versions on the Mac as
   differences. `node tools/pi-versions.ts list HOST` shows them, and
   `node tools/pi-versions.ts go-back HOST VERSION` puts one back.
