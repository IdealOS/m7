# Under memory pressure, apps go first and the core last

2026-12-26. Issue [#1431](https://github.com/IdealOS/m7/issues/1431); pull request 1448.

**Decision.** The session gives each program it starts a rank for the kernel's
out-of-memory killer (`oom_score_adj`): apps 800, the web engine 600, ordinary services
200, and the core (bus, compositor, database, permissions, secrets) −800, with the
session itself at −900. The kernel also keeps the last second's working memory
(`min_ttl_ms`), so it stops a program sooner than it lets the desktop thrash.

**Why.** On 2 GB with no order set, the kernel picks by size, and the biggest program
is often the database or the compositor. Losing an app costs one window; losing the
database or the compositor costs the session.

**What follows.**

- A new core service has to be added to the core list in `crates/session/src/killorder.rs`.
- Apps must expect to be stopped and restarted: state worth keeping lives in the
  database, not in the app's memory.
