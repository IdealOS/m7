# Crates have kinds, and programs don't link each other

2026-12-26. Issue [#1434](https://github.com/moxonhq/moxon-os/issues/1434).

**Decision.** Every workspace crate is a contract, a library, a program or a tool
(`tools/system-map.json`). Libraries depend only on the contract and other
libraries. Programs depend only on the contract and libraries, never on another
program's crate. Only `dbd`, `permd`, `backupd` and `importd` link the document
store. CI fails on a dependency that breaks this; [the system map](../system-map.md)
is the readable form.

**Why.** The design is services that meet on a bus, where permissions are checked.
A program that links another's crate, or opens the database itself, goes around
that, and nothing showed when it happened. Two such links exist today
(`backupd -> passwordsd`, `printd -> pdfd`) and are listed as exceptions.

**What follows.**

- Code two programs share goes into a library crate.
- The exceptions list is meant to shrink; adding to it needs a reason in the pull request.
- Fewer, larger services ([#1444](https://github.com/moxonhq/moxon-os/issues/1444)) change the kinds file, not the rules.
