# Size limits on files and functions warn, and don't fail

2026-12-26, Josh. Issue [#1434](https://github.com/moxonhq/moxon-os/issues/1434).

**Decision.** CI warns about a file over 2,000 lines or a function over 200 that is
new, and about one already over that has grown (`tools/size-limits.ts`, with today's
long code listed in `tools/size-limits.json`). It does not fail the build yet.

**Why.** The hardest code to change is the longest: `run()` in the KMS backend is 929
lines and `render.rs` 6,667. A limit stops that from growing unnoticed. It only warns
at first so the limit can be tried without blocking work; the list of exceptions
shows whether it is too tight.

**What follows.**

- The list only comes down (`--update` lowers and removes entries).
- Making it fail is a later decision, with its own note.
