# Dependencies are checked for advisories, licences and sources

2026-12-26. Issue [#1434](https://github.com/moxonhq/moxon-os/issues/1434).

**Decision.** CI runs `cargo deny check` against `deny.toml` and fails for a
dependency with a known security advisory, a licence that is not on the allowed
list (permissive licences and MPL-2.0), or a source other than crates.io and the
project's own `simplehtml` repository.

**Why.** The workspace pulls in about 900 crates, and services parse mail, feeds and
web pages from strangers. Nothing looked at those crates after they were added. The
first run found five advisories, one in the JavaScript engine every app runs in
([#1459](https://github.com/moxonhq/moxon-os/issues/1459)).

**What follows.**

- The check can start failing with no change in the repository, when a new advisory
  is published. That is the point: upgrade the crate, or list the advisory under
  `ignore` in `deny.toml` with the reason and an issue.
- An ignored advisory that no longer matches anything fails the check, so the list
  does not go stale.
- `crates/browser-host` (Servo) builds outside the workspace and is not covered.
