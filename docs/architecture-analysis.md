# IdealOS architecture analysis

Snapshot of 2026-12-26, written 2026-12-25 from the code at main 9d63856 and measurements on the Pi 4. The live, commentable version is at
<https://claude.ai/artifact/AfHS4tXa6Q6WtNrbiukeHC>. The plan drawn from it is [simplification-plan.md](simplification-plan.md).
Nothing here has been done; it is a list of findings and suggestions.

## Summary

IdealOS is well built where it has had attention: the renderer, the hardware planes, the database’s query path and the app sandbox. The largest gains now are outside those. The Pi runs slower than it can, on a slower disk than it could have, with a file system set up by accident, and the services behind the bus are all root. Frame stability needs two things the system does not yet have: a priority for the compositor, and a limit on how much work apps can hand its frame thread.

This is based on the code at main 9d63856 and on measurements taken on the Pi on 2026-12-25. Three facts from the Pi shaped much of it: the board has 2 GB of memory, not 8; `/data` is 94% full with 1 KB file system blocks; and the CPU spends 46% of its time at 600 MHz.

### Top recommendations

| # | Change | Why | Effort |
| --- | --- | --- | --- |
| 1 | `arm_boost=1`, and raise the CPU clock on input | 20% more CPU for one line; first frames after a pause are drawn at 600 MHz today | Hours |
| 2 | Real-time priority for the frame thread, lower priority for background services | Frames stop competing with 30 services and every app for the CPU | A day |
| 3 | Run browser-host, then every service, as its own user with its own bus identity | The web engine is root with no sandbox, and root may do anything on the bus | Weeks, in steps |
| 4 | Make `/data` with 4 KB blocks, add a weekly trim, cap dirty data, and try a USB 3 SSD | Synced writes cost 4.6 ms and reads top out at 42 MB/s on the card | Days |
| 5 | Swap policy for zram, a larger zram, and an out-of-memory order | On 2 GB, the system drops cached files it must re-read slowly, and may kill dbd before a runaway app | A day |
| 6 | A time budget and per-app accounting for scene updates on the frame thread | A busy background app delays only itself, and the cost becomes visible | Days |
| 7 | Keep email bodies out of the CRDT and the main database file | Email is 1.21 GB of a 1.49 GB database, for content that never changes | Weeks |
| 8 | Split the compositor crate and break up `run()` | 117,500 lines in one crate; prepares the scene thread | Weeks, in steps |
| 9 | History, Calculator, Podcasts, Weather and Tables apps | History and Tables show what the database is for; the rest are daily gaps | Days each |
| 10 | A stress bench that defines stable frames | Each step above gets a measured gain, and regressions fail the nightly | Days |

Rows 1, 2, 4 and 5 are small and independent, and together they should be felt at once. Rows 3, 6, 7 and 8 are the structural work.

**Update after measuring (evening of Dec 25).** I ran drags on the Pi under load. Real-time priority for the frame thread gives a small gain, not a large one, and a frozen or busy app already does not slow its window. The measured weak spot is bus calls handled on the frame thread. See “Measured on the Pi: frame rates under load” below. In this report, numbers given with a date and a method are measured; “should”, “likely” and “estimate” mark things I did not measure; and the “Further suggestions” list marks each item as checked or idea.

**Second update (late evening of Dec 25): the new first priority.** An app that sends updates too fast freezes the whole desktop: the pointer was handled 18 to 66 seconds late while a 20-line test app ran. Real-time priority does not help. A time budget for calls in the frame loop fixes it and should go first, ahead of everything in the table above. See “Measured on the Pi, third round” below.

## Architecture and refactoring

The overall shape is sound: a broker that checks grants, one process per app, sandboxed helpers for untrusted input, and a thick compositor. The refactoring worth doing is concentrated in the compositor crate and in the way 30 small services are started.

What the code looks like today (main at 9d63856, counted in a fresh clone):

| Part | Size | Note |
| --- | --- | --- |
| Rust workspace | 59 crates, about 300,000 lines | 2,701 tests |
| `compositor` crate | 117,500 lines | About 40% of all Rust |
| Next largest crates | `protocol` 15,500, `db` 14,700, `maild` 11,400, `app-host` 10,700 |  |
| Apps | 39 apps, about 71,000 lines of TypeScript | Settings is the largest at 8,400 |
| System services on the Pi | 30 processes started at boot | All run as root |

### 1. Split the compositor crate

One crate holds the GPU renderer, the scene graph, CSS styling, layout, the HTML view, text editing, syntax highlighting, the window manager, menus, printing, export, screen sharing, HDMI-CEC, backgrounds and the KMS backend. Any change rebuilds all of it, and nothing stops window-manager code from reaching into the renderer.

A split that follows seams already visible in the file names:

- **Renderer**: `render.rs`, `draw.rs`, `shader.rs`, the `.wgsl` files, `buffered.rs`, `damage.rs`, `occlusion.rs`. Input is a draw list, output is a frame.
- **Toolkit**: `scene.rs`, `style.rs`, `layout.rs`, `textedit.rs`, `table.rs`, `html.rs`, `syntax.rs`. Input is scene operations, output is a draw list. It needs no GPU, so its tests run anywhere.
- **Desktop**: `desktop/`, `wm.rs`, `apps.rs`, `shell.rs`, `prompt.rs`, menus and key maps.
- **Backends**: `backend/kms/` and `backend/hosted.rs`.

The toolkit boundary also prepares the frame-rate work below: a toolkit that takes operations and returns a draw list can later run on its own thread.

### 2. Break up the longest functions

| Function | Lines | What to pull out |
| --- | --- | --- |
| `backend/kms/run.rs` `run()` | 932 | The plane decisions (video, dragged window, canvas, scroll view, background) as one planner that takes the draw list and what the display can show and returns a plan. It could then be tested without a Pi. |
| `draw.rs` `draw()` | 850 | One function per node kind |
| `render.rs` `draw_to()` | 729 | Pass set-up, uploads and encoding as separate steps |
| `render.rs` `Renderer::new()` | 556 | One builder per pipeline |
| `desktop/requests.rs` `request_in()` | 467 | A table of method handlers |
| `dbd/src/lib.rs` `serve()` | 309 | The same |

`run()` matters most. It holds about 40 pieces of loop state, and the rules for which thing goes on which hardware plane are spread through it. Every plane feature added so far has had to thread itself through that one function.

### 3. Move shell duties out of the frame loop’s process

`compositor/src/bus.rs` follows grants, the theme, style sheets, key maps, audio state and backup state, and asks for saved windows. Some of that is drawing input (theme, styles). The rest is desktop-shell behaviour (the audio and backup status items, the clock, launching apps). Keeping shell behaviour in the compositor makes every new status item a compositor change and a compositor restart. A small shell app that owns the bar and status items, using a few privileged scene calls, would let those change like any other app.

### 4. Start services when they are first used

All 30 services start at boot and stay. On the Pi tonight the idle ones each held 3 to 6 MB of resident memory and had used almost no CPU in 8 hours: weatherd, zimd, weblited, sociald, printd, remoted, speechd, modeld, importd, pdfd, jellyfind, passwordsd, schedd, synthd, ptyd. The board has 1.9 GB, so this is small but not free, and each idle service is also one more root process to defend.

The broker already knows when a request names a service nobody has claimed. session could start the service at that moment, and stop it after some minutes without requests. Services that sync on a timer (maild, feedd) and the core ones (busd, permd, dbd, compositor, audiod) would stay up.

### 5. Share the service scaffolding

Each service repeats its own argument parsing and its own rule for where state lives. The check for the device (`"/data/etc").is_dir()`) appears in 8 crates, there are 7 separate `default_dir` style functions and 5 `parse_args`, and about 80 different `IDEALOS_*` environment variables. One small `paths` module and one argument helper in `bus-client::service` would make where data lives a single decision. That decision is about to matter for moving `/data` to faster storage and for encrypting it.

### 6. Smaller items

- `apps/settings/src/main.ts` is 2,207 lines. One file per settings page would match how the other large apps are laid out.
- The README and feature list say the target is a Pi 4 with 8 GB. The Pi in use is a 2 GB board (revision b03115). Memory decisions should be made against 2 GB, and the docs should say which board is the reference.
- `/etc/issue` still says “Phase 0”, and every image is a dev image. A release configuration does not exist yet (see Security).
- The Pi’s `/data` holds about 4.2 GB of leftover test folders from earlier work while the partition is 94% full. The largest are `m7-pi-update` (1.7 GB), `dev-overlay.before-a` (629 MB) and `claude-hevc-487` (554 MB). I did not delete anything.

## Performance improvements

The GPU’s fill rate at 3440x1440 is the main limit on animation, and the SD card is the main limit on everything that touches the database. The CPU runs at its lowest clock half the time and is not using the 1.8 GHz this board supports.

Measured on the Pi on the night of Dec 24 to 25 (2 GB board, kernel 6.18.65, 62 to 64 C):

| Measurement | Result |
| --- | --- |
| SD card sequential read | 42.5 MB/s |
| SD card sequential write, synced | 16.8 MB/s |
| SD card random 4 KB read | about 0.8 ms each (about 1,250 a second) |
| SD card 4 KB overwrite with fsync | about 4.6 ms each (about 215 a second) |
| Memory copy | 2.1 GB/s |
| Wi-Fi download from the Mac | 7.4 MB/s at -67 dBm; Ethernet is unplugged |
| CPU clock over 8 hours of uptime | 46% of the time at 600 MHz, 7% at 1500 MHz |
| Memory | 1.9 GB total, 1.0 GB available, 19 MB in compressed swap |

From the saved bench reports of 2026-12-24 at 3440x1440: a full-screen redraw costs about 36 ms of GPU time, window animations run at a median of 41 ms a frame, a drag on a hardware plane 14.5 ms, and scrolling on a plane 6 to 9 ms against 38 to 41 ms without it. Input to screen is 33 ms at the median.

### Ranked by payoff

1. **Turn on 1.8 GHz.** `config.txt` has no `arm_boost=1`. This board (revision b03115) has the power supply change that Raspberry Pi qualified for 1.8 GHz, so the firmware’s supported clock is 20% higher than the 1.5 GHz in use ([Raspberry Pi’s note](https://www.raspberrypi.com/news/bullseye-bonus-1-8ghz-raspberry-pi-4/), [config.txt reference](https://www.raspberrypi.com/documentation/computers/config_txt.html)). Everything on the CPU side gains: layout, encoding a frame, QuickJS, SQLite. One line, then a temperature check under load.
2. **Raise the CPU clock when input arrives.** With the `ondemand` governor the CPU sits at 600 MHz when idle and takes a sampling period to climb. The first frames after a pause are drawn at less than half speed. Tonight’s log has a window animation’s first frame at 65 ms with 50 ms of it in CPU-side recording. Options, simplest first: switch to `schedutil`, raise `scaling_min_freq` to 1000 MHz, or have the compositor raise the minimum clock for a second whenever input or an animation starts, as phones do. The third costs no idle power.
3. **Draw fewer pixels on the ultrawide.** At 3440x1440 every full redraw is 36 ms because the GPU fills 4.95 million pixels. The compositor already has a render-height option where the display controller scales the frame up for free. Rendering at 2580x1080 fills 56% of the pixels, which should bring full redraws near 20 ms. Text is softer, so this is a setting to try by eye, perhaps only while a window animates.
4. **Try a higher GPU clock.** The bench reports show `v3d` at 550 MHz. `v3d_freq` in `config.txt` can raise it, with `over_voltage`. Fill-bound frames should scale almost in step. This is outside the supported range, needs a heat sink or fan, and should be measured with drag-bench before it is kept.
5. **Move `/data` off the SD card.** See Linux changes. A USB 3 SSD removes the 4.6 ms cost of each synced write and the 42 MB/s ceiling, which is what import, mail sync, backup and app start wait on.
6. **Cache each app’s stripped JavaScript.** app-host strips TypeScript types with swc every time an app starts and compiles the result in QuickJS. Saving the stripped source, or QuickJS bytecode, keyed by the source’s hash would cut start time for the larger apps (Settings is 8,400 lines). This is already issue 937.
7. **Find out why some database writes take seconds.** Tonight’s log has four Contact updates from mail sync that took 2.1 to 2.9 s each inside dbd, and a `usage` read that took 3.4 s. No other writes were logged as slow in those 8 hours. Likely causes are a WAL checkpoint landing on the write, a live query that re-ran in full, or the 1 KB file system blocks described below. dbd already logs slow requests; adding where the time went (apply, FTS, live queries, commit) would settle it.
8. **Use Ethernet where the Pi sits.** Wi-Fi gives 7.4 MB/s. The Pi 4’s Ethernet is gigabit. Music import, backups and Jellyfin video would all be bounded by the SD card instead of the network.

### Things that are already good

Scrolling, dragging and video on hardware planes, the fence-based frame hand-off, partial redraws with damage tracking, occlusion culling, the shader thread work, the locked compositor memory, and incremental style and layout are all in place and measured. I found no cheap win left in the renderer itself. The remaining gains are in the clocks, the pixel count, storage, and keeping other work off the frame thread.

## Database schema

Email is 81% of the database, and the largest schema change worth making is to stop treating an email’s body as an editable document. The rest are smaller: a general form of the `email_rows` table, binary JSON, a few SQLite settings, and a way to see which table is big.

The database on the Pi tonight:

| Item | Value |
| --- | --- |
| `idealos.db` | 1.49 GB, 33,597 documents of 39 types, 179,051 change sets |
| Blobs | 3.65 GB in 3,502 files (2.2 GB of it music) |
| Email | 12,462 documents, 1.21 GB, about 97 KB each |
| DocumentText | 4,422 documents, 25.8 MB |
| Thread | 11,402 documents, 19.7 MB |
| Message | 3,084 documents, 3.7 MB |
| Everything else | under 10 MB together |

### 1. Keep unchanging content out of the CRDT

Every document is a Loro document with a snapshot in `doc_state`, plus a JSON copy in `doc_json` (or `bodies`). That is right for a note or a to-do. An email’s text and HTML tree never change after it arrives. Only its flags do: read, labels, starred. Yet each email carries its body through the CRDT snapshot, the JSON copy, history and sync.

Split such types in two:

- **Content**: the body and page tree as a compressed, content-addressed blob, written once. No Loro snapshot, no history, deduplicated for free.
- **State**: a small Loro document with the fields that change and the fields lists show (sender, subject, date, flags), linking to the content.

The same applies to DocumentText (extracted PDF text), FeedItem and Message bodies. Expected effect: `idealos.db` shrinks to a few hundred MB, so much more of it stays in the 2 GB board’s page cache, backups and restore points get smaller, and no scan can ever step over bodies again. This removes the reason `bodies` and `email_rows` were needed, so it is a larger change than it looks and worth a short design note first.

### 2. Make `email_rows` a general feature

Migration 11 added a hand-written table and three triggers so counting unread mail no longer parsed every email’s JSON. The need is general: any list view over a large type wants a few typed, indexed columns. A schema could declare them (an `x-columns` list beside `x-indexes`), and the store would generate the side table and triggers. Thread and Message are the next types that will need it, and FeedItem after a year of feeds.

### 3. Store the JSON copy as JSONB

`doc_json.json` is text, so every `json_extract` in a filter parses the document’s text again. SQLite’s JSONB format (available in the bundled SQLite) stores the parsed form, and the same expression indexes work on it. The cost is that paths which hand back raw text (`TextDoc`) need a `json()` call to turn it back. Worth a run of db-bench on the Pi’s database before deciding, since queries that pick fields gain and queries that return whole documents may lose a little.

### 4. SQLite settings

- `connect()` sets WAL, `synchronous=NORMAL` and foreign keys, and nothing else. The page cache is SQLite’s default of 2 MB per connection for a 1.49 GB file. A larger `cache_size` for the writer (16 to 32 MB) and `mmap_size` for the two readers would cut copying on reads.
- Document ids are 36-character text in `documents.id`, `links.dst` and `cache_refs.doc`, each with an index. A 16-byte blob would roughly halve those indexes. Low priority.
- The full-text index holds every string of every document in one contentless table. If phrase search is not needed for bodies, FTS5’s `detail=column` shrinks it a lot. Separate columns for title and body would also let search rank a title match above a body match.

### 5. Report sizes by table

`db stats` and `db usage` report bytes by document type, which is how I know Email is 1.21 GB. They cannot say how much is snapshots, JSON, the full-text index, history or free pages, and the Pi has no `sqlite3` tool. A `db tables` request built on SQLite’s `dbstat` table would answer that in one call, and the choice between items 1 to 4 should be made with those numbers.

### What should stay as it is

The schema’s core is in good shape: one write transaction per change, queries compiled to SQL with bound values and literal paths, per-type expression indexes that hold only their own type, live queries that patch instead of re-running, read-only connections for readers, incremental vacuum, and a guarded read-only SQL view layer for the language model.

## Missing apps

The 39 apps cover mail, calendar, contacts, music, video, photos, web, feeds, notes, to-dos, PDFs, passwords and chat. What a daily desktop still lacks falls into two groups: small everyday tools, and apps that show off the database idea. Most can be built on services that already exist.

| App | Why | Builds on | Size |
| --- | --- | --- | --- |
| **History** | “Undo anything, anywhere” is the core promise, and there is no place to browse it. A timeline of change sets across all documents, with a diff view and restore. | `db` history, diff and undo calls | Medium |
| **Tables** | A spreadsheet-like view over any document type: sort, filter, edit cells, computed columns, save as a smart list. The clearest demonstration of a database in place of files. | Queries, live queries, the `treeTable` widget | Medium to large |
| **Calculator** | There is none. With units and currencies it is used daily. | Nothing new | Small |
| **Podcasts** | Feeds and audio playback both exist; a podcast is a feed whose items have audio. | feedd, audiod, the blob cache | Small |
| **Weather** | weatherd already serves forecasts, shown only in a widget and Settings. | weatherd | Small |
| **Draw** | A vector drawing and whiteboard app. The canvas, paths and SVG and PDF export are built. | Canvas plane, `drawing` crate | Medium |
| **Books** | EPUB reading. An EPUB is zipped HTML, and the HTML view already renders mail and wiki pages. | simplehtml, a sandboxed reader like zim-worker | Medium |
| **Read later** | Save a web page as an offline, readable document. Bookmark and PageVisit types exist. | weblited, the HTML view | Small |
| **Scanner** | Photograph or scan paper into a searchable Document. | `v4l2` crate, modeld OCR, AirPrint scanners over eSCL | Medium |
| **Voice memos and dictation** | Speech recognition is already chosen (Moonshine). Needs microphone input first. | Mic epic 689, speechd | Medium |
| **Journal** | A page per day that also lists what happened: mail sent, events, to-dos done, photos taken. | Queries by date across types | Small |
| **Storage** | What is using the disk, by type and app, with clean-up actions. /data on the Pi is 94% full today. | `db usage`, cache usage | Small |
| **Shortcuts** | Small automations: at a time or on a document change, run steps across apps. | schedd, live queries, app actions | Large |
| **Screenshot and screen recording** | Capture a region or record the screen to a Video document. | The H.264 encoder used for screen sharing | Small to medium |
| **App store** | Installing apps that did not ship with the system, with a review of what they ask for. | Issue 713, needs app signing (see Security) | Large |

The order I would build them in is History, Calculator, Podcasts, Weather, Tables. History and Tables make the case for the whole system. The other three are a few days each and remove the most frequent reasons to reach for another computer.

Two existing apps are thin compared with the rest and may deserve the time before anything new: Notes is 441 lines against Todo’s 2,449, and Files is 1,375 lines for what is the system’s main browser of documents.

## Linux changes

The changes with the most effect are in storage and memory: the data file system has 1 KB blocks by accident, the swap policy favours re-reading from a slow card over cheap compressed memory, and nothing says which process should die when memory runs out. Network settings matter least.

### Storage

| Finding | Evidence | Change |
| --- | --- | --- |
| `/data` has 1 KB blocks | `tune2fs` reports block size 1024 on an 11.6 GB file system. The image makes `data.ext4` at 256 MB, where `mke2fs` picks 1 KB blocks, and first boot grows it. | Make it with 4 KB blocks in `genimage.cfg`. SQLite’s 4 KB pages then map to one block instead of four, with a quarter of the block bookkeeping. Existing devices need a back-up, reformat and restore. |
| `/data` is 94% full | 690 MB free of 11.6 GB on a 16 GB card | Flash cards slow down and wear faster when nearly full. Clear the leftover test folders, or move to larger storage. |
| 4% of `/data` is reserved for root | 520,926 reserved blocks, about 509 MB | Every service is root, so the reserve protects nothing. `tune2fs -m 1` gives back about 380 MB. |
| No regular trim | No `fstrim` in the image or tools. Running it once tonight trimmed 543 MB. | A weekly `fstrim /data` from crond, which is already running. |
| Dirty data builds up before it is written | `dirty_background_ratio=10`, `dirty_ratio=20`: about 190 MB may wait, which is 11 s of writing at 16.8 MB/s | `vm.dirty_background_bytes` of 16 MB and `vm.dirty_bytes` of 64 MB, so imports and mail sync write steadily instead of stalling everything on a flush. |
| tmpfs mounts have no size | `/tmp`, `/run` and `/dev/shm` each allow 920 MB, half of memory | Cap `/tmp` and `/run` at 64 to 128 MB. The 2026-12-10 “disk is full” incident was SQLite temporary files in such a mount. |
| Root file system is plain ext4 | 630 MB used, read at 42 MB/s | A compressed read-only image (EROFS or SquashFS) halves what is read from the card at boot and app start. Medium effort, since A/B updates write whole partitions already. |

**A different file system.** F2FS is designed for flash and is usually faster than ext4 for small synced writes on SD cards, but I found no measurement of SQLite in WAL mode on a Pi that settles it, and the published results disagree ([F2FS paper](https://web.stanford.edu/class/cs240/readings/f2fs.pdf), [Phoronix on SQLite](https://www.phoronix.com/review/clear-linux-f2fs/2)). Fix the block size first, then run db-bench on both. On an SSD, ext4 is fine and the question goes away.

**A USB 3 SSD for `/data`** is the larger step. The Pi 4’s SD slot tops out near what was measured (42 MB/s). Boot can stay on the card: `S05data` finds the partition by its `data` label, so an SSD partition with that label needs almost no code. Published comparisons put USB SSDs several times ahead of cards on random writes ([Jeff Geerling’s tests](https://www.jeffgeerling.com/blog/2020/raspberry-pi-usb-boot-uasp-trim-and-performance/)).

### Memory, swap and zram

- **Swap policy is the wrong way round for an SD card.** `S06swap` sets `swappiness=10`, “rather drop cached files than swap”. Dropping a cached file page means reading it back at about 0.8 ms; unpacking a zram page takes microseconds. With zram and slow storage, a swappiness of 100 or more keeps more of the database and program code cached. Fedora and Pop!\_OS ship values of 100 to 180 for zram ([Pop!\_OS change](https://github.com/pop-os/default-settings/pull/163)).
- **zram is small.** 512 MB of swap with a 256 MB memory cap, on a 1.9 GB board. Tonight lz4 packed 18.2 MB into 6.4 MB (2.8 to 1). A 1 to 1.5 GB device with a 500 MB cap gives real headroom before anything is killed. zstd packs tighter but unpacks slower; lz4 is the right choice for a desktop and is what is set.
- **Nothing decides who dies.** There is no `oom_score_adj` anywhere in the code, no cgroups are mounted, and the firmware passes `cgroup_disable=memory`. When memory runs out the kernel picks a victim by size, which may be dbd or the compositor (101 MB) before a runaway app. Set `oom_score_adj` in session when it starts each child: strongly negative for busd, dbd and the compositor, positive for apps and browser-host.
- **Turn on cgroup v2** (`cgroup_enable=memory` on the command line, mount the unified hierarchy, one group per app made by session). That gives a memory ceiling per app, CPU weights (see frame-rate stability), and a clean way to stop everything an app started. Building the kernel with `CONFIG_PSI` adds pressure numbers, so session can close a background app before the system thrashes.
- **Protect the working set.** Multi-gen LRU is on. Setting `/sys/kernel/mm/lru_gen/min_ttl_ms` to 1000 makes the kernel kill something instead of thrashing when it cannot keep one second of working set in memory.

### CPU and scheduling

- The governor and 1.8 GHz are in Performance improvements.
- Every hardware interrupt lands on CPU 0: the SD card (7.8 million so far), the GPU (6.7 million), the display controller and USB. Keeping the compositor’s frame thread off CPU 0, or moving the SD card’s interrupt to another core, stops heavy disk work from delaying frames. Worth a drag-bench run while an import is running.
- Build the kernel with `CONFIG_IKCONFIG_PROC`. `/proc/config.gz` is missing, so no tool on the Pi can check what the kernel was built with.

### Network

Small gains, in this order:

1. Plug in Ethernet. Nothing below comes close.
2. `fq_codel` as the default queue in place of `pfifo_fast`, so a backup upload does not delay everything else.
3. `tcp_slow_start_after_idle=0`, so the long-lived HTTPS connections that mail and feeds reuse do not restart slowly after each pause.
4. BBR is not built into the kernel (only reno and cubic are offered). It helps uploads over lossy Wi-Fi. Low priority.

### Hardening settings to flip at the same time

`fs.protected_symlinks` and `fs.protected_hardlinks` are 0, and `kernel.kptr_restrict` and `kernel.dmesg_restrict` are 0. Buildroot does not set the defaults a desktop distribution does. A small `/etc/sysctl.conf` should hold these together with the settings above.

### What outside sources say (second pass)

None of this was tested on the Pi. I read search summaries of these pages, not every page in full, and I say where the evidence is thin.

| Topic | What I found | How strong | What it means here |
| --- | --- | --- | --- |
| ext4 block size | `mke2fs.conf` gives file systems under 512 MB the “small” type with 1,024-byte blocks ([man page](https://man.archlinux.org/man/mke2fs.conf.5.en)). A PostgreSQL benchmark found 4K blocks better than 1K to 2K for writes on ext4 ([thread](https://www.postgresql.org/message-id/31c3f2cd-5ce9-6130-4c06-2700fad0a970%40enterprisedb.com)). | Strong for the cause, fair for the gain | Confirms why `/data` has 1 KB blocks: it is made at 256 MB. Pass `-b 4096` when the image is built. |
| SD card speed | Raspberry Pi’s documentation says the Pi 4 uses the DDR50 interface, and expects 3,200 random reads and 1,200 random writes a second of 4 KB with its own A2 cards ([docs](https://www.raspberrypi.com/documentation/accessories/sd-cards.html)). The SD overclock setting is listed for older boards, not the Pi 4. | Strong | The 42.5 MB/s I measured is the slot’s ceiling. Only a better card (for random access) or USB storage changes it. |
| USB SSD | Jeff Geerling measured 3 to 4 times faster sequential access and about 6 times faster random writes than a microSD card on a Pi 4 ([post](https://www.jeffgeerling.com/blog/2020/im-booting-my-raspberry-pi-4-usb-ssd)). | Fair (2020, one tester) | Still the largest single storage gain. |
| F2FS | Two small tests show about twice the random-write rate of ext4 on SD cards; a paper shows up to twice on SQLite on phones ([paper](https://web.stanford.edu/class/cs240/readings/f2fs.pdf)). One Pi user reported repeated corruption with F2FS. No test covers synced SQLite writes on a Pi. | Weak | Weaker than my first pass implied. Do not switch without a test on this card with the real database. |
| zram settings | Fedora users and a Pop!\_OS proposal use `swappiness=180`, `page-cluster=0`, `watermark_boost_factor=0`, `watermark_scale_factor=125` ([Fedora thread](https://discussion.fedoraproject.org/t/optimize-zram-setup-for-high-ram-systems/190868), [Pop!\_OS proposal](https://github.com/pop-os/default-settings/pull/163)). No controlled benchmark. | Fair (common practice, anecdotal) | The Pi has `page-cluster=0` already. Try swappiness 100 to 180 and the two watermark values together, and measure. |
| Thrashing guard | The kernel’s own document describes `min_ttl_ms`: keep the last N ms of working set or kill something, with 1,000 suggested ([kernel docs](https://docs.kernel.org/6.18/admin-guide/mm/multigen_lru.html)). | Strong | One line in an init script. The Pi’s kernel has this feature on. |
| Compositor priority | KWin has used real-time scheduling on Wayland since 2017 ([post](https://blog.martin-graesslin.com/blog/2017/09)); Mutter has an optional `rt-scheduler` that needs `CAP_SYS_NICE`. The current scheduler also lets a thread ask for shorter time slices with `sched_setattr()` ([kernel docs](https://docs.kernel.org/6.12/scheduler/sched-eevdf.html)). | Strong that others do it | A shorter slice is a second option with no risk of starving the system. My measurement says either gives a small gain. |
| Wi-Fi power saving | Pi users ask how to turn it off for latency; one Ubuntu report says turning it off made the Wi-Fi firmware crash ([report](https://bugs.launchpad.net/ubuntu/+source/linux-raspi/+bug/1897942)). A 2020 kernel thread reports latency spikes on 5 GHz on the Pi 4 ([thread](https://lists.infradead.org/pipermail/linux-rpi-kernel/2020-June/007713.html)). | Mixed | Worth a trial, watching the kernel log for firmware errors. |
| BBR | BBR needs the `fq` queue, and `fq` on Wi-Fi was called a poor match by BBR’s developers in 2017 ([thread](https://groups.google.com/g/bbr-dev/c/e6orP0mrAco)). BBR helps the sending side most. | Fair | The Pi mostly downloads. Low value; skip. |

## Raspberry Pi 4 hardware

The graphics and video hardware is used unusually well. The parts left on the table are the CPU’s top clock, USB 3 storage, Ethernet, the watchdog, and memory: the board in use has 2 GB, not the 8 GB the docs name.

| Hardware | Used today | Gap |
| --- | --- | --- |
| GPU (V3D, Vulkan) | Yes, through wgpu, with shaders tuned to keep four GPU threads | Runs at 550 MHz. A higher `v3d_freq` is untested. |
| Display controller planes | Yes: video, a dragged window, scroll views, big canvases, the background and the cursor each get a plane | Close to the controller’s limit already; `plane_load.rs` estimates it because nobody has measured where it gives up |
| H.264 decoder | Yes, videod |  |
| HEVC decoder | Yes, the stateless driver |  |
| H.264 encoder and ISP | Yes, for screen sharing | Could also record the screen to a file |
| Hardware JPEG codec | No. Pictures are decoded on the CPU by the pure-Rust `jpeg-decoder` crate | For photos, a faster software decoder with NEON (zune-jpeg, or libjpeg-turbo) is the simpler gain. The hardware codec has size limits. |
| Four Cortex-A72 cores | Partly. The frame loop is one thread; picture decoding and HTML word measuring use others | 1.5 GHz in use, 1.8 GHz supported on this board. Scene work could move to a second core (see the next section). |
| CPU crypto | The Pi 4 has no AES or SHA instructions. Backups, secrets and passwords already use ChaCha20 for that reason | SHA-256 names every blob at about 60 MB/s (measured with `sha256sum`). A faster hash such as BLAKE3 would speed imports, at the cost of a format change. |
| Memory | 1.9 GB board (revision b03115) | Servo alone was 140 MB tonight, and the spike measured 270 to 480 MB a page. An 8 GB board removes most memory pressure for the price of the board. |
| SD card slot | A 16 GB card running at DDR50, 42.5 MB/s | This is the slot’s ceiling on a Pi 4. A faster card would not help much. |
| USB 3 | Mouse and keyboard only | An SSD for `/data` |
| Gigabit Ethernet | Unplugged | 7.4 MB/s on Wi-Fi tonight |
| Wi-Fi and Bluetooth | Yes, with the band setting and roaming fix | The built-in Bluetooth is unreliable for audio (already known, issue 693) |
| Second HDMI output | No. The display code opens one connected output | Two monitors would need a second frame loop target. Large. |
| HDMI-CEC | Yes |  |
| Hardware watchdog | No | If session or the kernel hangs, the Pi stays hung until someone pulls the power. session could feed `/dev/watchdog` so the board restarts itself. |
| Real-time clock | None on a Pi 4. The clock is restored from a file and corrected by NTP | A small I2C clock module fixes HTTPS failing before the network is up |
| Temperature | 62 to 64 C while lightly loaded | Throttling starts at 80 to 85 C. Any clock increase needs a heat sink or fan first. The firmware’s throttled and under-voltage flags are worth showing in the Monitor app. |
| Secure boot | No | The Pi 4’s boot ROM can require a signed boot image. Relevant only for a release (see Security). |

The three with the best return for the effort are `arm_boost=1`, an SSD on USB 3 for `/data`, and the watchdog.

## Compositor frame-rate stability

A slow app cannot stall the compositor directly, because the compositor owns widgets, scrolling and text editing and never waits for an app’s answer. It can still cost frames in four indirect ways: by taking the CPU, by making the frame thread do its work, by taking the GPU, and by squeezing memory. Each has a specific fix, and the first two are the important ones.

### What already protects frames

- The frame loop waits on nothing but input, the display and a wake-up byte. The bus runs on its own thread.
- The compositor locks its memory, so it is never swapped.
- The cursor is moved by the input reader thread, not the frame loop.
- Scrolling, window drags and video move hardware planes, so they need no redraw.
- Pictures decode on worker threads and upload a strip a frame.
- Virtual lists show rows late instead of waiting for the app.

### Where a slow or busy app still costs frames

| Path | What happens | Evidence |
| --- | --- | --- |
| CPU | The compositor runs at the same priority as everything else: ordinary scheduling, nice 0, like all 30 services and every app. Four busy threads elsewhere delay the frame thread. | Read from `/proc` on the Pi tonight. audiod already raised its own output thread to real-time for exactly this reason, citing Servo keeping every core busy for seconds. |
| Frame-thread work | Every scene update an app commits is checked, styled, laid out and its text shaped on the frame thread. The loop drains all waiting calls before it draws, with no time limit. A large commit, or a stream of them from a background window, is paid for by every window. | `run.rs` loops over `b.calls()` and applies each. Only calls of 50 ms or more are logged. |
| GPU | Servo draws web pages on the same GPU, and app shader effects run inside the compositor’s own frame. The V3D driver runs jobs in order with no priority. | By design; not measured tonight. |
| Memory | The compositor’s own pages are locked, but when apps fill memory, every allocation and file read in the system slows, including the compositor’s. | No per-app ceilings and no out-of-memory policy exist (see Linux changes). |

### Changes, in the order I would make them

1. **Give the frame thread and the input reader real-time priority.** `SCHED_FIFO` at a priority below audiod’s 70, as KWin and Mutter do for the same reason ([KWin’s change](https://blog.martin-graesslin.com/blog/2017/09)). The loop sleeps in `poll()` between frames, so it cannot starve the system in normal use. Add the guard those compositors use: a CPU-time limit (`RLIMIT_RTTIME`) that drops the thread back to normal scheduling if it ever spins. This is a few dozen lines and removes the CPU path almost entirely.
2. **Rank everything else.** With cgroup v2, session puts each app in a group with a CPU weight: the focused app normal, background apps low, and sync and indexing services (maild, feedd, importd, modeld, backupd) lowest. Until cgroups are on, a nice value per line in `session.conf` gets most of it.
3. **Give scene updates a time budget.** Each pass, apply calls for at most a few milliseconds, the focused window’s first, then draw. What is left waits for the next pass, in order per app. Merge several waiting commits from one window into one layout. A busy background app then delays only itself.
4. **Measure what apps cost the frame thread.** Count time spent per app on the frame thread and frames that missed their refresh, and show both in the Inspector and the nightly report. Today a call that takes 30 ms drops a frame and leaves no trace.
5. **Warm up before the first animation.** The first frame of a window animation after a pause took 65 ms tonight, 50 ms of it recording draw commands at a low CPU clock. Raise the CPU clock on input (see Performance), and create the pipelines and textures an animation needs at start-up instead of on its first frame.
6. **Limit what others take from the GPU.** Cap browser-host’s frame rate when its window is not focused or is covered, and give app shader effects a cost ceiling per frame, falling back to a plain fill when one exceeds it.
7. **Move the toolkit to its own thread.** This is the structural fix. A scene thread applies commits, styles, lays out and shapes text, and publishes a finished draw list per window. The frame thread only composites the newest finished lists and handles input, planes and window moves, so it has a small and predictable amount of work every frame whatever apps do. Browsers and Android split their rendering this way. It depends on the crate split in Architecture, and on per-window buffers, which exist but are off on the Pi because of their fill cost.

### A test that defines “stable”

Add a stress mode to drag-bench: while it drags, resizes and scrolls, one synthetic app commits a large tree 60 times a second and four threads spin at normal priority. The target is that 99% of frames still land within one refresh. Run it before and after each step above, so the gain of each is known and a regression fails the nightly.

### Measured on the Pi: frame rates under load (evening of 2026-12-25)

I ran the stress test described above by hand. The repo’s `input-bench` (the nightly’s copy, already on the Pi) dragged the Widget Gallery window at 3440x1440: three 2-second moves and three 2-second resizes per case, about 118 refreshes each. The compositor’s own `drag` log lines give the numbers. A “missed refresh” is a frame that reached the screen two or more refreshes after the one before.

| Load during the drags | Moves: missed refreshes | Resizes: missed refreshes | Resize draw time, p99 |
| --- | --- | --- | --- |
| None (three rounds) | 11 of 1,064 (1.0%) | 6 of 1,059 (0.6%) | 7 to 14 ms |
| 4 busy loops (one per core) | 3 of 354 | 2 of 353 | 11 to 12 ms |
| 12 busy loops | 6 of 354 | 6 of 347 (1.7%) | 11 to 14 ms |
| 12 busy loops, compositor threads at real-time priority | 4 of 354 | 2 of 352 (0.6%) | 6.5 ms |
| 12 busy loops, compositor at nice -10 | 4 of 353 | 3 of 352 | 10 to 12 ms |
| Synced 24 MB disk writes in a loop | 6 of 353 | 1 of 352 | 9 ms |
| The window’s own app stopped (`SIGSTOP`) | 5 of 353 | 3 of 351 | 8 ms |
| About 400 small bus calls a second to the compositor (two rounds) | 6 of 713 | 41 of 672 (6.1%) | 12 to 14 ms |
| The same bus calls, compositor at real-time priority | 5 of 353 | 24 of 329 (7.3%) | 12 to 16 ms |
| The same bus calls plus 12 busy loops | 3 of 355 | 23 of 330 (7.0%) | 13 to 19 ms |

Input to screen stayed at a median of 33 ms (two refreshes) in every case. No frame took three or more refreshes more than once per case. The compositor logged no slow steps.

What this shows, all measured:

- **A frozen app does not slow its window.** With the Gallery’s process stopped, moves and resizes ran exactly as when idle. The compositor does layout and drawing itself, so the app is not in the loop. This is the design working as intended.
- **Busy apps barely matter.** Twelve busy loops on four cores cost about 1% of resize frames. Linux’s scheduler already favours a thread that mostly sleeps.
- **Real-time priority helps, but only a little.** It halved the worst resize draw time under CPU load (14 to 6.5 ms) and brought missed refreshes back to the idle level. I ranked this near the top from reading the code; the measurement says it is a small, cheap gain, not a large one. `nice -10` did not show a clear gain.
- **Disk load did not reach the frame loop.** Locking the compositor’s memory is doing its job.
- **Bus calls are the real weak spot.** About 400 small calls a second, each from a new connection, cost 6 to 7% of resize frames and raised the median draw time from 6.5 to 10 ms. Priority did not help, because the cost is work the frame thread itself does for each call and each new connection. This matches the code finding above that calls are drained with no time budget. It moves “a time budget for calls, and call handling off the frame thread” ahead of priority in the list above. The rate of 400 a second is an estimate from the process ids used.

Not measured, so still estimates: an app that floods scene commits (heavier than the small calls used here), memory pressure, window open and close animations under load, and a GPU-heavy canvas app running beside a drag. One more case (bus calls, busy loops and real-time priority together) showed only 1.4% missed, but the busy loops starved the callers there, so it proves nothing.

On the Pi for this: an exclusive lease for about 25 minutes; the Gallery opened and closed; my own busy loops started and stopped; the compositor’s three threads set to real-time priority for about 40 seconds in total and set back (checked: `SCHED_OTHER` after); about 24 MB of scratch written and removed. Nothing left behind.

### Measured on the Pi, third round: flooding apps, animations, memory pressure (late evening of 2026-12-25)

**An app that sends updates too fast freezes the whole desktop.** This is the most important finding of the night, and it is measured.

I ran two small test apps from source (not installed): one sets 1 label on every timer tick as fast as it can, which came to about 1,650 commits a second; the other sets 300 labels per tick, about 89 commits a second.

|  | App setting 1 label per tick | App setting 300 labels per tick |
| --- | --- | --- |
| Commits a second | about 1,650 | about 89 |
| Pointer handled late by | 18.5 s | 66 s |
| Injected drags during the flood | not shown until the app was stopped | not shown until the app was stopped |
| Other apps | not checked | the desktop widgets logged 58 “commit failed: the service didn’t answer in time”; `osctl inspect` timed out |
| After the app was killed | recovered at once | 28 s more to work through the backlog |
| With the compositor at real-time priority | not run | no difference |

The cause is the one the code reading pointed at. The frame loop handles every waiting call before it draws or reads input (`run.rs` line 997, `for call in b.calls()`), and `calls()` is `try_iter()` on an unbounded channel (`bus.rs` line 67). When calls arrive as fast as they are handled, the loop never ends. The SDK does batch one turn’s changes into one commit (`sdk/src/ui.ts` line 219), but a timer loop makes a new turn each time.

So the answer to “how do we keep the frame rate stable when apps run slow” is: slow apps are already fine; an app that is too **fast** is what breaks it, and it breaks it completely. It is also a security issue, since any app can do this. One caveat: the test apps ran as a system connection through `app-host --source`. I expect an installed, sandboxed app to do the same because the path is the same, but I did not test that.

Suggested fixes, in order:

1. **A time budget for calls in each frame.** Handle calls for at most a few milliseconds, then draw and read input, and take the rest next frame. Small, and it ends the freeze.
2. **Fairness between connections.** Take at most a set number of calls per connection per frame, so one app’s backlog does not delay the others’ commits.
3. **A bounded queue with back-pressure.** Stop reading from a connection that has too many calls waiting, so the flooding app blocks instead of filling the compositor’s memory. The 28 s backlog shows the queue is unbounded today.
4. **One commit per frame from the SDK.** Have the compositor send a “frame shown” signal and let the SDK hold changes until it arrives (suggestion 80 below).
5. **Tell the user.** When an app stays over its budget for seconds, show which app, and offer to stop it.
6. **A test for it.** The two test apps are 20 lines each. Add one to the nightly with a check that the pointer is never more than 100 ms late.

**Window animations hold up under load.** Opening and closing the Gallery, 8 animations per case: when idle, opens ran 10 to 11 frames with none missed, and every close missed exactly one refresh (its first frame takes 20 to 24 ms to encode). With 12 busy loops the result was the same, with one close missing two. With the bus-call loops the median draw time rose from 7 to 9 ms to 12 to 16 ms, with no more misses. The one missed refresh on every close is a small fixed hitch worth a look.

**Memory pressure did not reach the drags.** The Pi had 623 MB available. A test program held memory that cannot be compressed and kept touching it.

| Held | What happened | Drags (missed refreshes) |
| --- | --- | --- |
| 423 MB | no swapping | 7 of 705 |
| 739 MB | about 230 MB pushed into compressed swap | 7 of 705 |
| 1,043 MB (tried) | compressed swap hit its 256 MB cap; the kernel’s out-of-memory killer ran and killed the test program | 6 of 705 |
| Right after | 142 MB of other programs still in compressed swap | 3 of 714 |

Locking the compositor’s memory works: drags were as smooth as when idle in every step. The last step went further than I meant to go. I had marked the test program as the first to be killed, and it was the only thing killed; all services and the four open apps kept running. What it showed is still useful: the killer was woken by audiod asking for memory, and every service has the same default score, so in a real shortage the victim is simply the largest process, which is the web engine or the compositor. Giving services and apps explicit scores (already suggested under Linux changes) matters more than I had ranked it.

Not measured: how long a swapped-out app takes to respond again, and a GPU-heavy canvas app beside a drag.

On the Pi for this round: an exclusive lease for about 15 minutes; the Gallery opened and closed about 17 times; two test apps and one test program run from `/data/arch-analysis` and removed, nothing installed; the compositor’s priority raised twice and set back; the desktop widgets logged errors for about 50 seconds during the flood and recovered. Left behind: log lines, and 142 MB of memory in compressed swap that returns as programs use it.

## Security

Apps are confined well. The exposure is on the other side of the bus: every system service runs as root with all capabilities, including the web engine, and any root process may do anything on the bus. Data on the card is not encrypted, and nothing that runs is signed.

### What is already strong

- Each app runs as its own Unix user, in its own mount and network namespace, under Landlock and seccomp, with no capabilities. Seen on the Pi: app-host processes show seccomp filter mode, no-new-privileges and an empty capability set.
- Apps cannot reach the bus socket at all. session hands each one a connection that already carries its identity.
- Untrusted input is parsed in sandboxed helpers under another user with no network and nowhere to write: mail HTML, feeds, PDFs, wiki archives, imported files, SSH, OCR and speech.
- The broker bounds every queue, and the router and the HTML renderer are fuzzed.
- The password vault is locked by a passphrase, and backups are encrypted with a recovery code.

### Issues to look into, by risk

| # | Issue | Evidence | Direction |
| --- | --- | --- | --- |
| 1 | **The web engine runs as root with no sandbox.** Servo runs arbitrary JavaScript from the internet with its JIT on. A bug in it is root on the device, with the database, secrets and bus. | browser-host on the Pi: uid 0, full capabilities, no seccomp. Servo is pinned at 0.9.0 with `js_jit`. | Run it as its own user with Landlock and seccomp, a GPU device and network as its only reach, and a bus connection that carries a service identity limited to `web`. Highest priority in this list. |
| 2 | **All 30 services are root, and root may do anything on the bus.** A flaw in any one network-facing or media-parsing service is a flaw in all of them. | `policy.rs`: “System services and tools may do anything.” videod and audiod parse media containers as root; maild, feedd, sociald, jellyfind and weatherd talk to the internet as root. | A Unix user per service, started by session as it already does for apps. Then a per-service bus policy: which services each may call. Start with videod, audiod, maild and computersd. |
| 3 | **Data at rest is not encrypted.** Anyone who takes the SD card reads all mail, documents and the secrets store, whose key sits in a file beside it. | `/data` is plain ext4. `/data/secrets/key` is 32 bytes next to `secrets.db`. | Encrypt `/data` (dm-crypt or fscrypt; ChaCha20-based Adiantum suits a CPU without AES). The key has to come from a passphrase at start-up, since the Pi 4 has no secure element. That is a product decision: a passphrase on every boot, or accept the risk for a desk machine. |
| 4 | **A network service listens on all interfaces.** computersd accepts connections on TCP 7381 from any address once it is on. | `netstat` on the Pi: `0.0.0.0:7381`. Its doc says “on the home network”. | I did not review its handshake. It deserves a focused review and fuzzing, since it can inject mouse and keyboard input. Bind it to the local subnet, and run it unprivileged with only the right to send input. |
| 5 | **Nothing is signed.** Apps install with whatever permissions their manifest lists, granted without a prompt for bundled apps. System updates are copied over SSH and checked only against the sender’s own hash. | `install.rs` grants `manifest.permissions`; `tools/update-pi` compares SHA-256. No signature checks outside backups and remote files. | Fine while every image is a dev image. Before anyone else runs it: signed app bundles with a prompt for what they ask, signed system images, and the Pi 4’s signed boot. Blocks the app store. |
| 6 | **Every image is a dev image.** A root shell runs on the console with no login, root has an empty password, SSH allows root with the dev key, and programs in the writable `/opt/idealos` overlay replace the image’s own. | `session.conf`, `/etc/shadow` on the Pi, `dev-exec`, `post-build.sh` (“A release defconfig will drop this marker”). | Define the release configuration now, even if unused: no console shell, no dev key, no overlay, no `/data/session.conf` override. Dropbear should refuse the empty password by default, but that is worth confirming. |
| 7 | **No dependency auditing in CI.** | No `cargo audit`, `cargo deny` or Dependabot in `.github`. The workspace pulls in Servo, Wasmtime, swc and wgpu. | Add `cargo deny` (advisories and licences) to CI and a weekly advisory run. |
| 8 | **`db`, `secrets`, `perm` and `compositor` are open to every app.** Each checks callers itself. | `OPEN_SERVICES` in `protocol/src/perm.rs`. | These four are the trusted core, so their request handling is where a confined app would attack. `db` filters by grant in SQL, which is a good design. The compositor’s request handler (467 lines in one function) and `secrets` deserve the same fuzzing the router has. |
| 9 | **Kernel settings left at permissive defaults.** | `protected_symlinks=0`, `protected_hardlinks=0`, `kptr_restrict=0`, `dmesg_restrict=0`; no module signing. | One sysctl file (see Linux changes). Cheap. |
| 10 | **The SQL the language model writes runs against real data.** | `db/src/sql.rs` | Already handled with care: an authorizer allows only named views, one statement, read-only, with a time limit. Listed so it keeps its tests as views are added. |

Issues 1 and 2 are one project: give services identities the way apps have them. It reuses the sandbox crate and session’s existing code for starting apps, and it turns the bus from “apps are checked, services are trusted” into least privilege for everything.

## Further suggestions

These are 90 more ideas beyond the ranked items above, kept short. None has been done; all are suggestions. Each is marked **checked** when I confirmed the starting point in the code or on the Pi, and **idea** when it comes from general practice and still needs a look at the code.

### Architecture and code

1. Start app processes from a warm, pre-loaded app-host (a zygote), so each app shares the loaded runtime and starts faster. **idea**
2. app-host is a 39 MB binary because it carries swc, Wasmtime and QuickJS. Split the Wasm runtime into its own host so TypeScript apps do not map it. **checked** (size seen on the Pi)
3. Send large bus results (query results, HTML trees) as a shared memory descriptor instead of JSON through the broker. The broker already passes descriptors. **idea**
4. Add a version number to each service’s protocol, so an app built against an older SDK fails clearly. **idea**
5. Generate `osctl`’s usage text and argument checks from the protocol schema; the usage is one very long hand-kept block. **checked**
6. Use one allocator choice for all services. busd and the compositor both call `malloc_trim` by hand to give memory back, which points at glibc fragmentation; mimalloc or `MALLOC_ARENA_MAX=2` may remove the need. **checked** (no alternative allocator in use)
7. Parse each scene request into its typed form on the bus thread, not the frame thread. Today the frame thread turns the JSON value into typed operations. **checked**
8. Keep architecture decisions as short dated records in `docs/`, so choices like “thick compositor” and “services are root” carry their reasons. **idea**
9. Move the 80 `IDEALOS_*` environment variables into one documented settings file per service. **checked** (count)
10. Give each service a `--check` mode that validates its state files and exits, for use after updates. **idea**
11. Add a health request every service answers, so session and the updater test liveness one way. **idea**
12. Record Pi memory per process in the nightly metrics, to catch growth early. **idea**

### Performance

13. Stop (freeze) apps whose windows are minimized or fully covered, and thaw them on show. Saves CPU and lets their memory be compressed. **checked** (no freezing exists in session)
14. Ask the kernel to compress a background app’s memory ahead of need (`memory.reclaim` in cgroup v2). **idea**
15. Replace the pure-Rust JPEG decoder with one that uses NEON. **checked**
16. Keep the glyph atlas and shaped-text cache across compositor restarts. **idea**
17. Cache thumbnails for photos and album art as blobs at the sizes lists use, instead of decoding originals. **idea**
18. Run window animations at a steady 30 frames a second at 3440x1440, where 60 cannot be reached. Even pacing looks smoother than frames of 33 to 66 ms. **checked** (bench numbers)
19. Drop shadows and blur automatically while a frame’s cost is over budget, and restore them when idle. **idea**
20. Lower the render resolution only during animations and return to native when still. **idea**
21. Give dbd a third reader thread now that there are four cores and reads are the common case. **checked** (`READERS = 2`)
22. Preload app-host and the most used apps’ sources into the page cache at boot. **idea**
23. Use a faster hash than SHA-256 for new blobs. **checked** (60 MB/s measured)
24. Measure boot time by phase and set a target; remove unused kernel modules (joydev, bnep) from the image. **checked** (modules loaded)
25. Add `initial_turbo` and `disable_splash` to `config.txt` for a faster boot. **idea**
26. Compress text blobs (HTML, extracted PDF text) in the blob store. **idea**
27. Let lists ask for only the fields they show everywhere; the query layer supports it, apps may not all use it. **idea**
28. Keep one HTTPS connection pool per fetching service, so each sync does not pay a new TLS handshake in software crypto. **idea**
29. Stop sysmond’s sampling entirely when no app watches. It is designed that way; confirm it holds. **idea**
30. Profile NetworkManager’s cost: it has used more CPU than dbd over 8 hours and holds 18 MB. iwd is lighter. **checked** (CPU and memory seen on the Pi)

### Database

31. Let apps declare indexes for their own document types, as system schemas do with `x-indexes`. **idea**
32. Add a trigram index for “contains” search in titles and names. **idea**
33. Run `PRAGMA quick_check` weekly and report the result in Settings. **idea**
34. Give each app a storage quota, shown in the Storage app. **idea**
35. Record a link’s kind in the `links` table (attachment, reply, member), so graph queries can filter. **idea**
36. Tune the WAL checkpoint so it runs when idle, never in the middle of a user’s write. **idea**
37. Log where a slow write spent its time. **checked** (only the total is logged)
38. Prune `change_sets` rows whose versions are all gone, in small batches when idle. There are 179,051 for 33,597 documents. **checked** (counts)
39. Add an `updated` index per synced type so sync finds changes without walking versions. **idea**
40. Store the device’s own id and schema version in every backup header, to refuse a restore into a mismatched build clearly. **idea**
41. Offer “export everything” as plain files (JSON and blobs) from Settings, as the escape hatch a database-only system needs. **idea**

### Apps and experience

42. Dictionary, from a Wiktionary archive through zimd.
43. Translate, with a small on-device model through modeld.
44. Maps, offline, from vector tiles. Large.
45. Internet radio in Music.
46. Photo editing basics: crop, straighten, exposure.
47. Character and emoji picker, system wide.
48. Font viewer and installer.
49. System log viewer with filters by service.
50. Remote desktop viewer (VNC or RDP client).
51. Mail rules and filters.
52. Contacts: find and merge duplicates.
53. Kanban view in Todo.
54. A welcome and setup assistant for first boot: Wi-Fi, time zone, accounts, backup.
55. A help viewer that opens each app’s how-to pages.
56. System-wide search that also runs actions (open app, change setting).
57. A “recently deleted” view, part of History.
58. Sticky notes as a desktop widget.
59. Comics and image-archive reader.
60. A lock screen. There is none in the compositor, session or Settings. **checked**

### Linux

61. Raise `vm.watermark_scale_factor` so background reclaim starts earlier and programs are not stalled in direct reclaim. **checked** (at the default 10)
62. Set `vm.compaction_proactiveness=0` to avoid background compaction bursts. **checked** (at 20)
63. Lower `vm.vfs_cache_pressure` to keep directory and inode caches for the blob store. **checked** (at 100)
64. Turn Wi-Fi power saving off while on mains power, to cut latency spikes. **idea**
65. Run a small caching DNS resolver, since each sandboxed fetch helper starts cold. **idea**
66. Enable kernel same-page merging for app-host heaps if many apps hold identical pages. Measure first. **idea**
67. Enable IPv6 privacy addresses. **idea**
68. Set `rp_filter` to strict. **checked** (0 today)
69. Use `threadirqs` and give the display and GPU interrupt threads a priority just under the compositor’s. **idea**
70. Reserve one core for the compositor’s frame thread with a cpuset, and measure whether it beats priorities alone. **idea**
71. Set `POWER_OFF_ON_HALT=1` in the bootloader configuration so Shut Down really powers the board down. **idea**
72. Mount the data partition with `lazytime`. **idea**

### Raspberry Pi hardware

73. Fan control from temperature through a GPIO fan overlay. **idea**
74. Show under-voltage and throttling events as a notification; a weak power supply silently slows the Pi. **idea**
75. Camera support (CSI or USB) for Scanner and photos. **idea**
76. A USB audio adapter as the recommended output; the headphone jack’s driver logs errors on close. **checked** (four `bcm2835-audio` errors in the kernel log)
77. A USB Bluetooth adapter and `disable-bt` for the built-in chip, as issue 693 found. **checked** (memory of earlier work)
78. Official touch display support. **idea**
79. Lower the reserved CMA from 512 MB if video at 4K is not needed; 300 MB was free tonight. **checked**

### Frame-rate stability

80. Send apps a “frame” signal after each refresh and have the SDK commit at most once per signal, so apps render in step with the display and never queue wasted commits. **checked** (no such callback in the scene protocol)
81. Have the SDK batch all changes in one turn of its event loop into one commit. Confirm it does. **idea**
82. Make the compositor’s logger non-blocking. A log line written on the frame thread waits if session is slow to read the pipe. **idea**
83. Call `release_freed` (unlock, trim, lock again) only when idle. It is called from picture handling today. **checked** (call site in `desktop/images.rs`)
84. Add a watchdog thread that records what the frame thread was doing whenever a frame runs over 30 ms. **idea**
85. Use arena allocation for per-frame data, so a frame makes no allocator calls. **idea**

### Security

86. A firewall. The image has no nftables or iptables, so every listening port is open to the whole network. **checked**
87. Build the image’s C code with full RELRO, PIE and stack protection. The defconfig sets none explicitly. **checked** (not set; defaults not confirmed)
88. A policy for new USB devices: a new keyboard is accepted silently, which is how a malicious USB stick types commands. **checked** (no such policy found)
89. A mark only the system can draw on permission prompts, so an app cannot imitate one. **idea**
90. Wipe secrets from memory after use in secretsd and passwordsd, and turn off core dumps for them. **idea**
91. Permissions for reading the clipboard, taking screenshots and injecting input, each asked per app. Review which exist. **idea**
92. In the Web app: HTTPS-only mode, a tracker blocklist, and storage kept apart per site. **idea**
93. Track CVEs for the image’s packages with Buildroot’s `pkg-stats`, and for the kernel on a schedule. **idea**
94. Start SSH with password login explicitly off, and off altogether in a release image. **checked** (dropbear runs with `-R` only; root’s password is empty)
95. Limit attempts and add a delay on computersd’s port. **idea**

### The ideas, checked against the code

I searched the code for each item above that was marked “idea”. A search that finds nothing is good evidence, not proof.

**Confirmed missing (the suggestion stands):** 1 warm app-host, 4 protocol version, 8 decision records, 10 a `--check` mode, 11 a health request, 13 freezing hidden apps, 16 keeping the glyph atlas, 19 and 20 automatic quality drop, 22 preloading at boot, 25 boot settings, 28 connection reuse (`crates/fetch/src/http.rs` says “no keep-alive” by design), 31 app-declared indexes, 32 trigram search, 34 quotas, 35 link kinds (the `links` table holds only source, field and target), 41 export everything, 42 dictionary, 45 radio, 46 photo editing, 47 character picker, 48 font installer, 50 remote desktop, 51 mail rules, 52 merging contacts, 53 kanban, 54 setup assistant, 57 recently deleted, 58 sticky notes, 64 Wi-Fi power saving, 65 DNS cache, 66 same-page merging, 67 IPv6 privacy, 69 threaded interrupts, 71 power off on halt, 73 fan control, 78 touch display, 82 non-blocking logger (the compositor uses `env_logger` straight to its pipe), 84 frame watchdog, 85 arena allocation, 92 web privacy features, 93 CVE tracking, 95 attempt limit in computersd.

**Already exists (drop the suggestion):**

- 12: the nightly already records memory per process (`tools/pi-metrics.ts`).
- 17: importd already makes thumbnails (`crates/importd/src/convert.rs`).
- 27: apps already ask for only the fields they need in 34 places.
- 29: sysmond already stops its timer with no watchers.
- 38: empty change sets are already pruned (`crates/db/src/retention.rs`), so the 179,051 that remain are in use.
- 55: a help viewer exists (`openHelp`, used by Mail and others).
- 81: the SDK already batches one turn’s changes into one commit. It is not enough, as the flood test showed.

**Partly exists:**

- 3: descriptors already carry blobs into the database (`put_blob` takes a memory file). Results still go as JSON.
- 26: document fields are LZ4-compressed (`crates/db/src/bodies.rs`). Blobs are not.
- 33: `quick_check` runs on a compacted copy before it is used, not on the live database on a schedule.
- 36: the checkpoint is tuned only in a benchmark tool.
- 49: the Inspector has a Logs tab per app. There is no viewer for the whole system log.
- 56: a launcher exists. I did not check whether it runs actions.
- 72: `/data` is mounted `noatime`, which covers most of what `lazytime` would.
- 74: under-voltage is counted in the `system-state` script, but never shown to the user.
- 75: V4L2 is used for video decoding only. There is no camera support.
- 90: `zeroize` is used by passwordsd and the backup crypto, not by secretsd. Nothing limits core dumps.
- 91: the clipboard has a permission. Screenshots and input injection have none in the permission list; they may be limited to system tools, which I did not check.

**New suggestions from this pass:**

96. A way to uninstall an app. There is none in osctl, session, app-host or Settings. **checked**
97. A time budget for calls in the frame loop. **checked, measured**
98. Fairness between connections when handling calls. **checked**
99. A bounded call queue with back-pressure to the app. **checked** (the channel is unbounded)
100. A notice naming an app that floods, with a button to stop it. **idea**
101. A flood test in the nightly. **idea**
102. Find why every window close animation misses one refresh (first frame encode of 20 to 24 ms). **measured**

## Open questions and what was not measured

### Decisions that are Josh’s

- [x] **Decided by Josh on 2026-12-26: the baseline hardware is the 2 GB Pi 4 with a 16 GB SD card.** So memory and disk decisions are made against 2 GB and a 16 GB card, the README and feature list should stop naming 8 GB, and an 8 GB board or a USB SSD is an optional extra, not something the system may rely on.
- [ ] Is a USB 3 SSD for `/data` acceptable hardware for the reference machine?
- [ ] Would a passphrase at every start be acceptable in exchange for an encrypted `/data`?
- [ ] May the leftover test folders on the Pi’s `/data` (about 4.2 GB) be deleted?
- [ ] Is anyone other than Josh expected to run this soon? That decides when signing and a release configuration are due.

### What this report did not measure

- **Frame rates were re-run only for drags.** The evening of Dec 25 I measured moves and resizes under load at 3440x1440 (see the frame-rate section). Animation, scrolling and full-redraw numbers are still from the saved reports of 2026-12-24. An earlier version of this report said the Pi was at 1920x1080; the compositor reports 3440x1440, so that was wrong or the monitor changed.
- **The kernel’s build options could not be read** on the Pi (`/proc/config.gz` is missing), so timer rate and some scheduler options are unconfirmed.
- **Table sizes inside the database are unknown.** Only bytes by document type are reported. Whether email bodies are stored apart on the Pi was not checked.
- **The slow Contact writes were seen, not explained.**
- **GPU contention between Servo and the compositor was reasoned about, not measured.**
- **computersd’s handshake was not reviewed**, and no service’s request parsing was fuzzed or attacked as part of this.
- **Not every crate was read closely.** The compositor’s frame loop, the database, the broker, the sandbox, session and the image configuration were read in detail. maild, importd, backupd, videod, the SDK and the apps were sized and skimmed.
- **The clock changes are untested.** `arm_boost=1` is supported by the firmware for this board. `v3d_freq` is outside the supported range.

### What was done on the Pi

All under the lease. Nothing was installed, restarted or reconfigured. Settings, logs and `/proc` were read. Short speed tests wrote and deleted about 50 MB of scratch files under `/data/arch-analysis`, which was removed. One `fstrim /data` was run, which trimmed 543 MB of already-free space and changes no data.

### Sources

- [Raspberry Pi: 1.8 GHz on recent Pi 4 boards](https://www.raspberrypi.com/news/bullseye-bonus-1-8ghz-raspberry-pi-4/)
- [Raspberry Pi config.txt reference](https://www.raspberrypi.com/documentation/computers/config_txt.html)
- Search results, not opened in full: [KWin real-time scheduling](https://blog.martin-graesslin.com/blog/2017/09), [F2FS paper](https://web.stanford.edu/class/cs240/readings/f2fs.pdf), [Phoronix F2FS and ext4](https://www.phoronix.com/review/clear-linux-f2fs/2), [Pop!\_OS zram settings](https://github.com/pop-os/default-settings/pull/163), [Jeff Geerling on Pi USB storage](https://www.jeffgeerling.com/blog/2020/raspberry-pi-usb-boot-uasp-trim-and-performance/)
