# temporal-bench: what `Temporal` costs app-host

The Temporal spike's measurements: app-host's size, startup and memory before
and after `Temporal` (crates/app-host/src/temporal), the one-time cost of the
first touch, and the per-call cost of common operations. It reuses
spikes/intl-bench's `intl-bench` tool (`time` and `mem`, medians).

- `bundles/`: `exit.js` (exit at once), `idle.js` (never touches Temporal,
  stays up), `touch.js` (`Temporal.Now.plainDateISO()`, then exit), `work.js`
  (first touch timed in-process, then each operation in a loop, us/call).
- `run-on-pi.sh`: all of it, for `app-host.main` and `app-host.temporal`.

Build `app-host` from `main` and from the branch, and `intl-bench`, with
`--release` in the build VM, strip them, and copy them with `bundles/` and
`run-on-pi.sh` to `/data/<branch>/` under an exclusive lease, as for
intl-bench. Nothing in `/opt/idealos` changes.
