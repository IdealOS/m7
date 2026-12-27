# IdealOS simplification and reliability plan

Snapshot of 2026-12-26. The live, commentable version is at
<https://claude.ai/artifact/SWCvb5Mta3K3fHGYkGKDzr>. Nothing here has been started.

## Summary

This plan takes the items from the [architecture analysis](architecture-analysis.md) and orders them by two things only: how much each one makes the system easier to reason about, and how much it makes the system more reliable. Speed-ups and new apps are left out unless they also do one of those.

The plan has 14 items in five stages. Nothing here has been started. Each item says what done looks like, so it can become one GitHub issue.

| Rank | Item | Simpler | More reliable | Size | Stage |
| --- | --- | --- | --- | --- | --- |
| 1 | A time budget for calls in the compositor’s frame loop | low | very high | 1 to 2 PRs | 1 |
| 2 | Rules for running out of memory and disk | low | high | 2 PRs | 1 |
| 3 | Stress tests in the nightly run | low | high | 1 to 2 PRs | 1 |
| 4 | Guard rails in CI that stop code from growing back | high | medium | 2 PRs | 1 |
| 5 | One shared base for all services | very high | medium | 6 to 8 PRs | 2 |
| 6 | A health request, a protocol version, and generated `osctl` usage | high | medium | 3 PRs | 2 |
| 7 | Services stop running as root | medium | high | 5 to 8 PRs | 2 |
| 8 | Break the frame loop’s `run()` into named stages | very high | medium | 4 to 6 PRs | 3 |
| 9 | One plane planner with tests | high | high | 3 to 4 PRs | 3 |
| 10 | Desktop state kept off the frame thread | medium | medium | 3 PRs | 3 |
| 11 | Split the compositor crate | very high | low | 6 to 10 PRs | 3 |
| 12 | Declared columns in the database, replacing the email special case | high | medium | 4 to 6 PRs | 4 |
| 13 | Uninstalling apps | low | medium | 2 PRs | 4 |
| 14 | Fewer services running all the time | medium | medium | decide later | 5 |

The rank is the order I would do them in. Stage 1 is small and fixes failures I measured, so it goes first even though it removes little complexity. Stages 2 and 3 are where most of the complexity goes away.

**Baseline hardware (decided by Josh on 2026-12-26): the 2 GB Pi 4 with a 16 GB SD card.** Every item is judged on that machine. Three things follow. Item 2 (memory and disk rules) matters more, because the data partition on a 16 GB card is 11.6 GB and is 94% full today. Item 14 (fewer services running all the time) is worth more at 2 GB than I first weighed it. And nothing in the plan may depend on an 8 GB board or a USB SSD. The README and feature list still name 8 GB and should be corrected as part of item 4’s documentation step.

## How I ranked, and rules for the work

**Simpler** means fewer places to look to understand one behaviour, fewer special cases, and less code repeated between services. **More reliable** means a failure I measured or found in the logs stops happening, or a class of failure gets a test.

Where the complexity is today, counted in the code on 2026-12-25:

- The compositor crate is 117,513 lines, more than a third of all Rust in the repository. Its window manager folder alone is 34,730 lines.
- `run()` in `backend/kms/run.rs` is one function of about 930 lines that handles input, bus calls, five kinds of display plane, drawing and timing.
- 38 of the 39 service programs parse their own arguments by hand. 26 places in 14 files spell out a path under `/data`. Each service sets up its own logging and bus connection.
- The database has one mechanism for most documents and a second, hand-written one (`email_rows` and its triggers) for email.

Rules that keep this work from adding risk of its own:

1. **A PR either moves code or changes behaviour, never both.** A move-only PR is easy to review even when it is large.
2. **Tests first.** Before a part is reshaped, add a test that records what it does today.
3. **One reshaping PR in the compositor at a time**, so they do not conflict with each other or with feature work.
4. **The Pi nightly is the judge.** A reshaping PR must leave its numbers unchanged.
5. **Each item ends with something deleted.** If an item only adds code, it has not reduced complexity yet.

## Stage 1: stop the known failures, and stop the growth

Four small items. They can all be done before any large reshaping starts.

### 1. A time budget for calls in the frame loop

**Why.** A 20-line test app that updates too fast froze the whole desktop on the Pi: the pointer was handled 18 to 66 seconds late. The frame loop handles every waiting call before it draws (`run.rs` line 997), and the queue behind it has no limit (`bus.rs` line 67).

**Steps.**

1. Handle calls for at most about 4 ms per frame, then draw and read input. The rest waits for the next frame.
2. Take calls from each connection in turn, so one app’s backlog does not delay the others.
3. Give the queue a limit. When a connection is over it, stop reading from that connection so the app waits.

**Done when** the two flood test apps run on the Pi and the pointer is never more than 100 ms late, and other apps’ updates still arrive.

### 2. Rules for running out of memory and disk

**Why.** When memory ran out in my test, the kernel picked its victim by size alone, because every service has the same score. In a real shortage that is the web engine or the compositor. `/data` is 94% full, and it was built with 1 KB blocks because the image makes it at 256 MB.

**Steps.**

1. Session sets a kill order when it starts each program: apps first, then background services, with the compositor, the bus and the database last.
2. Turn on the kernel’s thrashing guard (`min_ttl_ms`), so a shortage ends in one program being stopped and not in a frozen system.
3. Build the data partition with 4 KB blocks (`-b 4096`). This applies to newly flashed cards.
4. A low-space notice at 90% and a refusal of large imports at 95%, so the database never meets a full disk.

**Done when** a memory test on the Pi stops an app and never a core service, and filling the disk in a test produces the notice and no database error.

### 3. Stress tests in the nightly run

**Why.** I found the freeze by hand. Nothing in the nightly would have caught it, or would catch it coming back.

**Steps.** Add four cases to the Pi nightly, each a drag with `input-bench` under one load: busy loops, a flooding app, memory pressure, and a stopped app. Each has a pass mark for missed refreshes and for pointer delay.

**Done when** the nightly report has these four rows and fails when item 1 is reverted.

### 3a. Find the database write stalls

**Why.** Two separate signs point at the same fault. On the Pi’s log I found four contact updates from mail that took 2.1 to 2.9 seconds each in the database service. The nightly latency runs show one save stalling for 4 to 10 seconds every night under non-stop writing. That is a test load, but a save that can stall for seconds is a reliability fault, and neither sign has a GitHub issue yet. The slow-write log line gives only a total, so the cause is not known. My guesses, not checked: a WAL checkpoint running inside a write, a full-text index merge, or the SD card pausing to erase.

**Steps.**

1. Make the slow-write log say where the time went: waiting for the writer, the SQL itself, the commit, the checkpoint.
2. Reproduce it with `store-bench` on the Pi and read the new log.
3. Fix what it shows. If it is the checkpoint, run checkpoints when idle and never inside a user’s save.
4. Add a pass mark to the nightly: no single save over 500 ms.

**Done when** the nightly’s worst save stays under the pass mark for a week.

I would rank this third, after items 1 and 2. It has no number in the table above only because it was added after the table was written.

### 4. Guard rails in CI

**Why.** Reshaping does not last without something that stops the code from growing back. This item is cheap and makes every later item stick.

**Steps.**

1. A limit on function length and file length in CI that starts at today’s largest values and can only go down. New code must fit a normal limit; old code is listed as an exception until it is reshaped.
2. `cargo deny` in CI, for known-vulnerable and duplicate dependencies.
3. A short dated note in `docs/decisions/` for each structural choice, starting with the ones this plan makes.
4. One page, `docs/system-map.md`, that says which crate owns what and which crate may depend on which. CI checks the dependency rule.

**Done when** a PR that adds a 300-line function fails CI.

## Stage 2: one shared base for services

There are 30 services in the session and 39 service programs in the repository. Each was written on its own, so each does the same start-up work its own way. This stage makes them alike, which is what lets a reader who knows one service read any other.

### 5. One shared base for all services

**Why.** 38 of 39 programs parse arguments by hand. Paths under `/data` are spelled out in 26 places. Logging and the bus connection are set up separately in each. A change such as moving `/data`, or adding a common option, means touching every service.

**Steps.**

1. A small `service-base` crate with: argument parsing from a declared list, one `paths` module that is the only place a data path is written, one settings loader, logging set-up, the bus connection, and clean shutdown on a signal.
2. Move three services of different kinds onto it first (one small, one with a worker process, one with a database connection), and adjust the crate from what they need.
3. Move the rest in batches of five or six, each batch a move-only PR.
4. Delete each service’s own copies as it moves.

**Done when** no service’s `main.rs` parses arguments or writes a `/data` path itself, and the line count of the `main.rs` files has gone down.

### 6. A health request, a protocol version, and generated `osctl` usage

**Why.** There is no one way to ask a service whether it is well, so session and the updater each guess. Nothing tells an app built against an older SDK that a service has changed. `osctl`’s usage text is one long hand-kept block that drifts from the real commands.

**Steps.**

1. Every service answers `health` through the shared base, with its version and whether its dependencies are reachable.
2. Each service’s protocol carries a version number, and the bus refuses a call from a client that is too old with a clear message.
3. Generate `osctl`’s usage and its argument checks from the protocol schema that already exists.

**Done when** `osctl health` lists every service, and the hand-written usage block is deleted.

### 7. Services stop running as root

**Why.** All 30 services run as root with every privilege, including the web engine. One bug in any of them is a bug in the whole system. The sandbox crate already exists and 11 services use it for their workers, so the mechanism is there. Doing this after item 5 means it is done once, in the base, and not 30 times.

**Steps.**

1. A column in `session.conf` for each service’s user and what it may reach (network, which folders).
2. The shared base applies it at start-up.
3. Move services over from the least privileged to the most: fetchers and the web engine first, the database and the compositor last.

**Done when** only session, the bus and the few services that need hardware still run as root, and the list of those is written down with reasons.

## Stage 3: make the compositor smaller and clearer

The compositor is where most of the system’s complexity lives, and where most past bugs were (flicker, stale areas, plane hand-overs). The order here matters: first make the frame loop readable, then give planes one home, then split the crate.

### 8. Break `run()` into named stages

**Why.** One function of about 930 lines holds the whole frame: reading input, handling calls, choosing planes, drawing, and timing. Its local variables are shared across all of it, so no part can be tested alone, and every change risks the others.

**Steps.**

1. Gather the loop’s local variables into one `FrameState` struct. Move-only.
2. Pull out one stage at a time as a function that takes the state: `read_input`, `handle_calls`, `plan_planes`, `draw`, `present`, `report`. One PR per stage.
3. The loop that remains is a short list of those calls.

**Done when** `run()` is under 100 lines and each stage has at least one test that runs without a display.

### 9. One plane planner with tests

**Why.** Five kinds of plane (video, window, canvas, scroll, background) are each decided in their own place inside the loop, and they compete for the same few hardware planes. The flicker and blank-canvas bugs of December came from these decisions meeting. Today the only way to test a combination is on the Pi.

**Steps.**

1. Write the decision as one function: given the windows, what is moving, and the planes the hardware has, return which plane shows what. It touches no hardware.
2. Record today’s decisions for a set of scenes as tests, then move the logic over behind them.
3. Add the combinations that broke before as tests: a video under a dragged window, a canvas during a resize, a scroll beside an animation.

**Done when** every plane decision is made in that one module and its tests run on the Mac in CI.

### 10. Desktop state kept off the frame thread

**Why.** The compositor also follows permissions, the theme, style sheets, keymaps, audio and backups over the bus. That is desktop state that has nothing to do with drawing a frame, and it is part of why the bus can stall the frame loop.

**Steps.**

1. One thread owns that state and follows the bus.
2. It hands the frame loop a finished snapshot when something changes. The frame loop never waits on it.

**Done when** the frame loop takes no bus traffic except scene updates and input for windows.

### 11. Split the compositor crate

**Why.** At 117,513 lines, one crate holds the user-interface toolkit (scene, style, layout, text, HTML, drawing), the window manager, the display back end and nine tools. Everything can reach everything, and any change rebuilds all of it. Split along the lines that are already there in the folders.

**Steps.**

1. `ui`: scene, style, layout, text, HTML and the draw list. No knowledge of windows or hardware.
2. `render`: turning a draw list into GPU work.
3. `desktop`: the window manager and the desktop’s own parts.
4. `backend-kms` and the hosted back end.
5. The tools (`drag-bench` and the others) depend on only what they measure.

Each step is a move-only PR. Items 8 to 10 come first because they remove the tangles that would otherwise cross the new lines.

**Done when** the `ui` crate builds and tests without the window manager, and a change to the window manager no longer rebuilds the toolkit.

## Stage 4: one mechanism in the database, and a complete app life cycle

### 12. Declared columns, replacing the email special case

**Why.** Most document types are stored one way. Email has its own table, `email_rows`, kept in step by hand-written triggers that were added in a migration to make the mailbox fast. It works, but it is a second mechanism that only one type can use, and the next large type (messages, photos, feed items) will want the same thing and get a third.

**Steps.**

1. Let a schema declare the fields it wants as real columns (an `x-columns` list beside the existing `x-indexes`), and have the database build and maintain the table from that.
2. Rebuild `email_rows` through the general mechanism, with a test that the mailbox queries give the same rows and take no longer.
3. Delete the email-only triggers and code.
4. Keep large bodies out of the document row for every type, as is done for email today.

**Done when** nothing in the `db` crate mentions email by name, and the Pi’s mailbox query times are unchanged in the nightly.

This item is a data migration on a 1.5 GB database, so it needs a tested path back and a restore point taken first.

### 13. Uninstalling apps

**Why.** An app can be installed but not removed: there is no uninstall in `osctl`, session, app-host or Settings. A system whose state can only grow is harder to keep reliable, and it blocked me from testing with a throwaway app.

**Steps.** An uninstall request that removes the app’s record, its granted permissions, its stored sources and assets, and optionally its documents, with a confirmation that lists what goes. A button in Settings.

**Done when** installing and then uninstalling an app leaves the database as it was.

## Stage 5: decide later

### 14. Fewer services running all the time

**Why.** 30 services start at boot and stay up, whether or not anything uses them. Each one is a process that can fail, a line in the logs, and memory on a 2 GB board. Starting the rarely used ones on first use (printing, speech, remote computers, the wiki reader) would cut what is running, and what can go wrong, at any moment.

I put this last because it changes how the system starts, and that is easy to get wrong. It becomes much smaller once every service shares one base (item 5) and answers a health request (item 6). Decide after stage 2 whether it is still wanted.

## Left out, and decisions for you

### Left out of this plan on purpose

These are in the analysis and are worth doing, but they add speed or features and do not make the system simpler or more reliable:

- Speed settings: `arm_boost`, the CPU governor, compressed-swap tuning, a USB SSD, a different file system.
- Real-time priority for the compositor. I measured it as a small gain.
- New apps.
- SQLite cache and memory-map settings.
- Encrypting `/data`, a firewall and the other security items, except running services as non-root, which is item 7. They deserve a plan of their own.

### What can run side by side

- Stage 1’s four items do not depend on each other.
- Stage 2 (services) and stage 3 (compositor) touch different code and can go on at the same time.
- Within stage 3 the order is fixed: 8, then 9 and 10, then 11.
- Item 12 is independent of everything else.

### Decisions for you

**Answered by Josh on 2026-12-26.** The order is right. The items are filed under the epic [#1445](https://github.com/moxonhq/moxon-os/issues/1445) (issues 1430 to 1444). Stage 1 may start. The CI limit on function and file size only warns at first. Services stop running as root on the dev image too.

- [ ] Is this the right order, or should the compositor work (stage 3) come before the service base (stage 2)?
- [ ] Should I file these 14 items as GitHub issues under one epic?
- [ ] May I start stage 1 once the issues exist? It is four small items and fixes the desktop freeze.
- [ ] For item 4, is a hard CI limit on function and file size acceptable, or should it only warn at first?
- [ ] For item 7, are you willing to have the dev image’s services run as non-root too, or only release images?
