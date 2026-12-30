# Moxon

A research desktop OS for the Raspberry Pi, built around one question: what would a
desktop look like if a persistent, versioned, syncable database replaced the
filesystem? Every piece of data is a document in one database, and every process
talks through one message bus.

Moxon was called IdealOS until December 2026. Commands, packages, folders and app ids
still use `idealos` for now; [#1602](https://github.com/moxonhq/moxon-os/issues/1602) tracks changing them.

Phase 1 (milestones M0 to M7) is built: the bus, the database, the app runtime,
widgets and the window manager, permissions and sandboxes, and the first apps.
Phase 2 is under way: M8 (history compaction, and backups to a USB drive) is built,
and the text editor, the music player, imports from other computers and a web
browser (Servo, drawing pages into compositor windows) are working and being
finished. The compositor has style sheets with a dark theme, and transitions. It
runs hosted on macOS, in QEMU, and on a Raspberry Pi 4 and 3B+.

## Documentation

- **[Architecture](architecture.html)**: an interactive map of every component, what
  each talks to and what's inside it, with placeholders for what's still to come.
- **Architecture diagrams**: [the overview](architecture-overview.png) (top-level components only)
  and [the detailed map](architecture-diagram.png) (every service and app, by layer).
- **[App SDK guide](sdk/README.md)**: writing apps, from getting started to
  shipping, with a tutorial.
- **[Apps](apps.md)**: every app, with a picture of each.
- **[Settings](settings.md)**: every panel of the Settings app, with a picture of each.
- **[Actions and the keymap](keymap.md)**: the named actions, and the keys that ask for them.
- **[API reference](api.md)**: every service on the bus, windows and widgets,
  style sheets, transitions, and the app SDK.
- **[Feature list](feature-list.md)**: the vision, and what the system should do.
- **[Implementation plan](implementation-plan.md)**: milestones M0 to M14, from first
  boot to a daily driver.
- **[Architecture analysis](architecture-analysis.md)**: a review of the whole system from December 2026, with
  measurements on the Pi 4: what to reshape, speed up and add (findings and suggestions).
- **[Simplification and reliability plan](simplification-plan.md)**: the items from that analysis that most
  reduce complexity and improve reliability, in order (a plan).
- **[System map](system-map.md)**: which crate owns what and which may depend on which, checked in CI.
- **[Decisions](decisions/README.md)**: a short dated note for each choice about how the system is put together.
- **[HTML renderer roadmap](https://github.com/moxonhq/simplehtml/blob/main/docs/roadmap.md)**: what
  simplehtml, the system's document engine, does and what's open (in its own repository).
- **[Spikes](spikes.md)**: the experiments and their measurements, Servo on aarch64
  (Spike E) the latest.
- **[Releases](releases.md)**: how releases will reach beta testers (a plan).
- **[Synth Lab](synth-lab.md)**: synth voices, tones and melodies for app sound effects and alarms (research and plan).
- **[Backup server](backup-server.md)**: running the offsite backup server, and its API.
- **[Backup encryption](backup-encryption.md)**: the recovery code, and how offsite backups are encrypted.
- **[Offsite backup](offsite-backup.md)**: backupd's side: setting it up, what goes up, and how it stays incremental.

The code, the build instructions and the status of each part are in the
[repository](https://github.com/moxonhq/moxon-os).
