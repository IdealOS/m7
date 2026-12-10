# intl-bench: what `Intl` costs app-host

The Intl spike's measurements: app-host's startup and memory before and after
`Intl` (crates/app-host/src/intl), the one-time cost of the first touch, and the
per-call cost of each formatter.

- `src/main.rs`: `intl-bench time APP_HOST BUNDLE RUNS` (wall time from exec to
  exit) and `intl-bench mem APP_HOST BUNDLE WAIT_MS RUNS` (Rss and Pss from
  `/proc/PID/smaps_rollup` WAIT_MS after exec). Medians, mins and maxes, then
  the bundle's own `intl-bench:` log lines.
- `bundles/`: `exit.js` (exit at once), `idle.js` (never touches Intl, stays
  up), `touch.js` (one DateTimeFormat, then exit), `work.js` (every formatter
  in four locales, sorts 1000 strings, times each call), `tz.js` (a non-UTC
  `TZ`).
- `run-on-pi.sh`: all of it, for `app-host.main` and `app-host.intl`.

To run it on the Pi, build `app-host` from `main` and from the branch, and
`intl-bench`, with `--release` in the build VM (as tools/deploy-one does), strip
them, and copy them with `bundles/` and `run-on-pi.sh` to
`/data/<branch>/` under an exclusive lease. The binaries run by hand with
`--bundle`, beside the session's own apps: nothing in `/opt/idealos` changes.
