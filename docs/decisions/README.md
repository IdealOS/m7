# Decisions

One short, dated note for each choice about how the system is put together: what was
decided, why, and what it rules out. A note is written when the choice is made and
is not edited afterwards; a later choice that changes it gets its own note, which
links back.

Name a note `YYYY-MM-DD-what-it-is.md`. Keep it under a page: the decision, the
reason, what follows from it, and where the work is (issue or pull request).

| date | decision |
|---|---|
| 2026-12-26 | [The baseline hardware is the 2 GB Pi 4 with a 16 GB card](2026-12-26-baseline-hardware.md) |
| 2026-12-26 | [The compositor serves requests within a time budget, by turns](2026-12-26-frame-loop-budget.md) |
| 2026-12-26 | [Under memory pressure, apps go first and the core last](2026-12-26-memory-kill-order.md) |
| 2026-12-26 | [Crates have kinds, and programs don't link each other](2026-12-26-dependency-rules.md) |
| 2026-12-26 | [Size limits on files and functions warn, and don't fail](2026-12-26-size-limits-warn.md) |
| 2026-12-26 | [Services stop running as root, on the development image too](2026-12-26-services-not-root.md) |
| 2026-12-26 | [Dependencies are checked for advisories, licences and sources](2026-12-26-dependency-checks.md) |
