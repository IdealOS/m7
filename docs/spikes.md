# Spikes

Results of the early spikes from the implementation plan's "First steps". Each spike is a
binary under `spikes/` that prints a Markdown report, so the same command can be rerun on
the Mac, in QEMU and on the Pi and the tables compared. All three binaries ship in the
device images, and `make pi-report HOST=...` runs B, C and D on a board in one go.

| Spike | Question | Status |
| --- | --- | --- |
| A | wgpu to KMS in QEMU (lavapipe dumb-buffer copy, virgl GLES) | **Done (lavapipe copy path)**, in a stock VM and in the idealos image; virgl not available in Homebrew QEMU |
| B | wgpu to KMS on the Pi 4 (V3DV with dmabuf import) | Blocked: needs a Pi (the image is built) |
| C | Loro plus SQLite: writes, JSON copy, FTS5, at 10,000 docs | **Mac done**; Pi pending |
| D | Memory and startup of 8 rquickjs app processes | **Mac done**; Pi pending |
| E | Servo on aarch64, rendering offscreen | **Done in the build VM and the idealos QEMU image**; dmabuf export and Pi numbers pending (need a GPU) |
| F | Gmail OAuth sign-in and one mailbox sync | Not started: needs a Google Cloud OAuth client |
| G | An app drawing 3D with the GPU: WebGL from QuickJS into a surface, frames shared zero-copy (the Snowflakes app) | Defined, not started |
| H | PDFs with hayro (pure Rust): render speed, memory, fidelity, text with positions | **Done (Linux x86 and Pi 4)**: go for hayro; workers need a memory cap and a time limit |
| I | Screen sharing through the Pi 4's hardware ISP and H.264 encoder, zero-copy from the scanout buffers | **Done on a Pi 4**: at 1920x1080 the encoder reads the screen itself and 30 fps passes every bar; at 3440x1440 the ISP is needed, and 30 fps costs the desktop 3.3 ms a frame (15 fps is free) |
| J | Photos on the Pi 4: JPEG thumbnails, HEIC with libheif, EXIF with kamadak-exif, a grid of thumbnails in the compositor | **Done on a Pi 4 and an M3**: thumbnails at 256 px (14 a second on four cores); HEIC is a go for background import (2–3 s a photo per core); the grid scrolls at 30 fps whatever the images; decoding must leave the compositor's thread |
| K | Offsite backup to our own server, then sync between devices and real-time collaboration (design) | **Designed, not started**: our own Rust `backup-server` under pm2 first; keep Loro over Automerge; epic moxonhq/moxon-os#142 |
| L | H.264 decoded by the Pi 4's hardware onto a KMS overlay plane, zero-copy (#221) | **Done on a Pi 4**: 1080p30/24 and 720p60 play at their own rate on an overlay plane for about 1 ms of CPU a frame; the decoder alone runs 1080p at 1.7x real time; CMA is the limit with the desktop running |
| M | Small language models on the Pi 4 (2 GB) with llama.cpp, for the PDF indexer | **Done on a Pi 4**: a session leaves ~1.4 GB free, no swap; Qwen3-0.6B Q8_0 peaks at 820 MB, reads 9 and writes 3.6–4 tokens/s (throttled, no heatsink); the 1.5B doesn't fit comfortably |
| N | One small LLM on the Pi 4 for sorting mail, summaries and SQL | **Done on a Pi 4 and an M3**: no ready-made model is good enough at a size the 2 GB Pi runs well; fine-tune our own Qwen3.5-0.8B (Q4_0, ~930 MB, ~23 tokens/s reading, ~4 writing) from a bigger teacher; Qwen3.5-2B IQ4_NL is the best off-the-shelf but runs at ~5 tokens/s reading and leaves too little memory |
| O | Apps compiled to WebAssembly in app-host, with Wasmtime beside QuickJS (#840) | **Done on a Pi 4**: go, compiling at install; launches as fast as QuickJS (13 ms warm), compute 39–176× faster, 1 MB more binary without the compiler (10 MB with it), about 2 MB more memory per app |

Unless a section says otherwise, numbers are from an Apple M3 on macOS, release build. Expect the Pi 4
(Cortex-A72 at 1.8 GHz, SD card or USB SSD) to be roughly 5–10× slower on CPU-bound rows
and much slower on fsync-bound ones. **The Pi numbers are the ones that decide things;
these only show the design is sound and the benchmark works.**

## Spike A: wgpu to KMS inside QEMU

`tools/spike-kms [--buffers 2|3] [--frames N] [--windows N]` (or `make spike-kms`).

**Setup.** The spike runs in a small Lima VM ([idealos-spike.yaml](https://github.com/moxonhq/moxon-os/blob/main/tools/lima/idealos-spike.yaml)),
not in a Buildroot image:

- QEMU 11.1 from Homebrew with HVF acceleration, 4 vCPUs and 4 GiB of RAM;
- stock Ubuntu 26.04 arm64 (kernel 7.0) with a `virtio-gpu-pci` display;
- Mesa 26.0 lavapipe (llvmpipe Vulkan 1.4) from apt.

The guest sees the same `virtio_gpu` DRM device the idealos QEMU image will see. That
answers the spike without the Buildroot build (see "Disk space" below).

**What [kms-probe](https://github.com/moxonhq/moxon-os/blob/main/spikes/kms-probe/src/main.rs) does:**

1. Opens `/dev/dri/card0`, finds the connected connector, its preferred mode and a CRTC.
2. Renders the Phase 0 demo (20 windows, 407 nodes) with the real compositor renderer
   into a `Bgra8UnormSrgb` offscreen texture, then reads it back.
3. Copies the rows into an `XRGB8888` dumb buffer (the same bytes on little-endian).
4. Page-flips on vblank, animating a window and the HUD text on every frame.
5. Captures the guest's scanout from the host through QEMU's QMP `screendump`
   ([qmp-screendump.ts](https://github.com/moxonhq/moxon-os/blob/main/tools/qmp-screendump.ts)). That proves the pixels reached
   the display, not just a buffer.

![kms-probe on virtio-gpu, captured over QMP](screenshots/spike-a-qemu-kms.png)

Display: `virtio_gpu`, Virtual-1 at 1280×800, 75 Hz (13.3 ms per vblank). 600 frames per run.

| Stage | 2 buffers p50 / p99 | 3 buffers p50 / p99 |
| --- | --- | --- |
| Render + GPU readback (lavapipe) | 9.9 / 16.0 ms | 9.9 / 12.3 ms |
| Copy into dumb buffer | 0.96 / 1.27 ms | 0.96 / 1.20 ms |
| Wait for page flip | 2.4 / 17.2 ms | 2.4 / 3.7 ms |
| **Whole frame** | **13.5 / 30.3 ms** | **13.4 / 14.5 ms** |
| Frame rate | 66.5 fps | **74.6 fps (vsync-locked)** |

Setting up the wgpu device on lavapipe takes 20–40 ms.

### Findings

1. **The copy path works and keeps up.** lavapipe renders the 20-window demo at
   1280×800 in about 10 ms on 4 vCPUs, and the copy into the dumb buffer adds 1 ms.
   - This is the KMS backend's design for QEMU, and the fallback for any GPU that can't
     export dmabufs.
   - The [`Offscreen`](https://github.com/moxonhq/moxon-os/blob/main/crates/compositor/src/headless.rs) target used here is the
     same code that renders screenshots.
2. **Use three scanout buffers.** With two, the next frame can't start until the pending
   flip lands, because the only free buffer is still on screen.
   - Any frame that runs over the 13.3 ms vblank period costs a whole extra period.
     That's the 30 ms p99 above.
   - In the first run, with QMP captures competing for CPU, render was about 1 ms
     slower. Every frame missed a vblank, for a steady 38.9 fps.
   - With three buffers the next frame renders while the flip is pending, and the rate
     stays locked at 75 Hz.
3. **virgl isn't an option with stock Homebrew QEMU.** It has `virtio-gpu-pci` but no
   `virtio-gpu-gl` device, because it isn't built with virglrenderer. GPU acceleration
   in the QEMU target would need UTM's QEMU build or a custom one. lavapipe is fast
   enough for development, so this can wait.
4. **No fonts means a panic.** cosmic-text panics ("no default font found") on a system
   with no fonts, which is what a minimal image is.
   - Both Buildroot defconfigs now include DejaVu.
   - Bundling a UI font into the compositor (an open M1 item) would remove the
     dependency, and the compositor should return an error rather than panic.
5. **The 9p mount serves stale files.** Lima's 9p mount for QEMU guests caches
   aggressively. A source edit on the host wasn't visible in the guest. `tools/spike-kms`
   rsyncs the repo into the guest instead, as the build VM scripts already do.
6. **Damage tracking will matter on the copy path.** Every frame here re-renders and
   copies the full screen. With region damage, only changed rows would need copying, and
   the readback could shrink too.

### In the idealos QEMU image

`kms-probe` ships in every image. These numbers come from running it on the
Buildroot 2026.08.2 image (kernel 6.12.58, Mesa 26.1.8, LLVM 22.1.8, lavapipe),
three buffers, before the compositor's KMS backend took over the display (its
display code is now shared with the probe, and `make smoke-qemu` checks the
compositor instead):

| Stage | p50 | p99 |
| --- | --- | --- |
| Render + GPU readback | 10.9 ms | 14.0 ms |
| Copy into dumb buffer | 1.0 ms | 1.7 ms |
| Wait for page flip | 0.0 ms | 0.0 ms |
| **Whole frame** | **12.0 ms** | **15.2 ms** |

![kms-probe on the idealos QEMU image](screenshots/phase0-qemu-image.png)

Rendering costs about the same as in the Ubuntu VM. The flip wait is zero because QEMU
with `-display none` completes page flips immediately instead of on vblank, so the
~80 fps here is the render-bound rate, not a refresh rate. Use the Ubuntu VM (which has a
VNC display) or real hardware to measure vsync pacing.

Getting the image to build and boot took these fixes, none of which a static review
of the defconfigs would have caught:

- **Silently dropped options.** With headers taken from a custom kernel, Buildroot must
  be told the header series (`BR2_PACKAGE_HOST_LINUX_HEADERS_CUSTOM_6_12`). Without it,
  Buildroot assumed 2.6 headers, so glibc was ruled out, the toolchain fell back to
  uClibc, and Rust and the idealos package were dropped. lavapipe also needs
  `BR2_PACKAGE_MESA3D_LLVM`, and eudev needs `BR2_ROOTFS_DEVICE_CREATION_DYNAMIC_EUDEV`.
  `make check-defconfigs` now fails on any dropped or renamed option.
- **Renamed option.** Mesa's Gallium `SWRAST` driver became `SOFTPIPE`/`LLVMPIPE`;
  the old name stops the build. The image uses llvmpipe.
- **Kernel host tools.** arm64's defconfig builds `certs/extract-cert`, which needs host
  OpenSSL (`BR2_LINUX_KERNEL_NEEDS_HOST_OPENSSL`).
- **Crates for a local package.** Buildroot vendors crates in its download step, which
  local packages skip, then builds `--offline`. `idealos-userspace.mk` runs `cargo vendor`
  in a pre-build hook.
- **Rust version.** The 2026.02 LTS branch ships Rust 1.88; cosmic-text needs 1.89 and
  ordered-float 1.90. The build moved to 2026.08.2 (Rust 1.97.1).
- **Found on first boot:** BusyBox lacked `findfs`, so `/data` never mounted; the Vulkan
  loader (`libvulkan.so.1`) was missing, so wgpu could never have found lavapipe (this
  affects the Pi image too); and the custom `inittab` didn't set the hostname.

The first full build took about 2.5 hours in the build VM (6 vCPUs, 10 GiB), most of it
LLVM, which is built twice (for the host and the target). The build output is about
31 GB in the VM, plus 2 GB of downloads. A 16 GiB VM on a 24 GiB Mac pushed macOS into swap, which comes out of
free disk, so the VM is now 10 GiB.

## Spike C: Loro plus SQLite

`make spike-db` (or `db-bench --docs N --updates N --body-bytes N --db PATH --keep`).

What it does: it follows M3's write path ([store.rs](https://github.com/moxonhq/moxon-os/blob/main/spikes/db-bench/src/store.rs)).
Each email is a Loro document. One SQLite transaction (WAL mode, `synchronous=NORMAL`) writes:

- the Loro snapshot (`doc_state`);
- a JSON copy (`doc_json`);
- a contentless FTS5 row.

An edit loads the doc, changes it, appends only the incremental Loro update to `changes`,
and rewrites the JSON and FTS rows. Compaction folds the update log back into a snapshot.
At the end, every JSON copy is checked against its rebuilt Loro doc.

The corpus is 10,000 synthetic emails with ~2 KB bodies and a fixed seed.

| Operation | p50 | p99 | Throughput |
| --- | --- | --- | --- |
| Insert (Loro doc + snapshot + JSON + FTS, 1 txn each) | 0.117 ms | 2.5 ms | 5,200/s |
| Update (load, edit, log update, rewrite JSON + FTS) | 0.120 ms | 4.3 ms | 5,150/s |
| Load doc from snapshot + updates | 0.019 ms | 0.046 ms | 47,000/s |
| Compact one doc | 0.071 ms | 0.087 ms | 13,900/s |

| Query (10,000 docs) | Rows | Median |
| --- | --- | --- |
| Inbox: unread, label INBOX, newest 50, **no index** | 50 | 18.8 ms |
| Same, with a `(type, json_extract(date))` expression index | 50 | 0.21 ms |
| From one sender with one label (full scan) | 120 | 16.6 ms |
| FTS5: one rare word | 50 | 0.12 ms |
| FTS5: two common words, top 50 by bm25 rank | 50 | 7.0 ms |

Other results:

- An average Loro update is 95 bytes; an average snapshot is 2,649 bytes.
- Consistency: 0 JSON copies differed from their Loro doc.
- The database file is 89.8 MB, about 9 KB per doc for ~2.2 KB of content.

### Findings

1. **The dual-copy design holds up.** Keeping the Loro doc and the JSON copy in one
   transaction costs about 0.1 ms per write, and the two copies never diverged. Even at 10×
   slower, the Pi stays well under a frame per interactive edit.
2. **Log updates and compact later; don't rewrite snapshots on every edit.** An update is
   about 28× smaller than a snapshot. Compaction is cheap enough to run during idle time
   or on a document's first load after N updates.
3. **Live queries need indexes.** An unindexed `json_extract` scan of 10,000 docs takes
   about 18 ms here, and probably 100–200 ms on the Pi. That's too slow to re-run on
   every commit. With an expression index, the same query takes 0.2 ms.
   - M3's query compiler should emit SQL that matches expression indexes exactly. The
     schema files should declare which fields get indexes.
   - Queries that can't use an index (such as filtering on array membership alone)
     should be flagged in `osctl db query --explain`.
4. **Storage is about 4× the content.** Body text is stored twice, in the Loro snapshot
   and in the JSON copy, plus the FTS index. That's fine for email at this scale, but it
   matters for a 1 GB mailbox on an SD card. Options to measure later:
   - leave large text fields out of the JSON copy and read them from Loro on demand;
   - enable SQLite page compression.
5. **The p99s are probably fsync.** Insert and update p99s (2–4 ms) are 20–40× the median.
   That fits WAL commits and checkpoints, but I haven't profiled it to confirm.
   - On an SD card this tail will dominate.
   - Bulk imports (first mail sync) should batch many docs per transaction.
   - `dbd` should run checkpoints off the request path.
6. **Gotcha found:** `json_each` has a hidden column named `json`. Inside a
   `json_each(json, ...)` subquery, a bare `json` silently binds to that column, so every
   filter matched nothing. The query compiler must always qualify columns (`doc_json.json`).
   A regression test now checks the SQL queries against an in-memory filter.

## Spike D: QuickJS app processes

`make spike-js` (or `js-bench --processes N --rows N --bundle-kb N --updates N`).

What it does:

- It spawns copies of itself as app processes. Each one starts an rquickjs runtime and
  runs [app.js](https://github.com/moxonhq/moxon-os/blob/main/spikes/js-bench/src/app.js), a stand-in for an app plus the SDK:
  - SolidJS-style `signal` and `effect`;
  - 500 labels, each bound to a signal;
  - every change emits a `set` op, batched into one `commit` frame per flush;
  - about 100 KB of extra code, so parse time and bytecode memory are realistic.
- Each process reports how long it took to become ready. The parent reads its resident
  memory.
- Throughput is measured in the parent process.
- A test decodes every frame the app emits with the Rust `protocol` crate. That proves
  the JS side and the compositor's types agree.

| Process | Ready in | RSS | QuickJS heap |
| --- | --- | --- | --- |
| Empty runtime (baseline) | 5.7 ms | 2.4 MiB | 93 KiB |
| App, 500 live labels, 100 KB bundle (each of 8) | 8–17 ms | 7.4 MiB | 1,287 KiB |

Other results:

- All 8 apps were ready in 62 ms, started one after another.
- Total RSS for the 8 apps was 59 MiB, about 5 MiB per app above the empty baseline.
- Signal updates: 790,000 per second. Each update produced a `set` op, and 100,000
  updates came to 6 MB of commit JSON.

### Findings

1. **One process per app is affordable.** At about 7.5 MiB each, 8 apps use about
   60 MiB, under 1% of the Pi's 8 GB, and startup is far below what a person notices.
   Even with a 5–10× slowdown, an app should be ready in under about 200 ms on the Pi.
2. **Signals aren't the bottleneck.** The JS side can produce far more ops than the
   compositor can show in a frame. The limits will be JSON encoding and the bus socket.
   Batch per microtask, as the plan says, and measure bus round trips in M2.
3. **About 60 bytes of JSON per `set` op.** A list that changes 1,000 rows sends about
   60 KB. That's fine over a Unix socket. If profiling ever points at it, a binary
   encoding for scene ops can come later.
4. **Caveat on memory:** on macOS, RSS counts shared library pages in every process. On
   Linux, the spike reads `VmRSS`. Proportional set size (`Pss` in
   `/proc/PID/smaps_rollup`) would give a truer per-app number when 8 apps share the
   same `app-host` binary.

## Spike E: Servo on aarch64, offscreen

[`spikes/servo-offscreen`](https://github.com/moxonhq/moxon-os/blob/main/spikes/servo-offscreen/src/main.rs)
embeds Servo 0.8.0 (from crates.io) the way `browser-host` would: no window, the page drawn
into Servo's `SoftwareRenderingContext`, an event loop of our own woken by Servo's
`EventLoopWaker`. It saves the page, sends a wheel event and saves the scrolled page, then
asks EGL to export the frame as a dmabuf and checks the exported pixels against a read-back.
It prints a Markdown report. It's outside the Cargo workspace (Servo and its dependencies are 751
crates no other binary wants) and builds only on Linux:

```
cd spikes/servo-offscreen && cargo build --release   # in the build VM
servo-offscreen URL [OUT_PREFIX] [WIDTHxHEIGHT]
```

To run it in the QEMU image it needs fontconfig and its few libraries beside it
(`LD_LIBRARY_PATH`), a `fonts.conf`, and a CA bundle in `SSL_CERT_FILE`, none of which the
image has yet.

**Building.** Servo publishes official aarch64 Linux builds of servoshell (48 MB download), so
the "hours of build time" weren't needed to try it. Our own embedder built from scratch in
**9 minutes** in the build VM (6 cores): SpiderMonkey comes prebuilt from mozjs's releases.
The target directory is 2.5 GB. With media (GStreamer), clipboard (X11/Wayland) and devtools
left out, the stripped binary is **104 MB** and needs only libstdc++, zlib and fontconfig
(FreeType and Servo's resources are built in). servoshell, by contrast, links GStreamer, X11
and Wayland.

**Results in the idealos QEMU image** (Mac M3 under HVF, 1280x800, llvmpipe from the image's
Mesa 26.1.8; servoshell's own `-z -o` screenshots looked the same):

| Page | First frame | Loaded | Wheel to frame | Resident memory |
| --- | --- | --- | --- | --- |
| example.com | 111 ms | 142 ms | 16 ms | 274 MB |
| news.ycombinator.com | 219 ms | 456 ms | 19 ms | 265 MB |
| en.wikipedia.org (Raspberry Pi) | 156 ms | 678 ms | 2 ms | 471–484 MB |
| github.com/servo/servo | 466 ms | 948 ms | 25 ms | 407 MB |

Servo itself starts in 20–40 ms (250–550 ms the first time, cold). Paints take a median of
2–8 ms on llvmpipe; the slowest, when images first arrive, 70–180 ms. Wikipedia never stops
painting (about 1,000 frames in the run): something on the page animates for ever.

### Findings

1. **Servo renders real sites on aarch64 Linux, inside our image, with our Mesa.** Wikipedia,
   GitHub and Hacker News are readable and laid out properly. Faults seen: some icons
   (CSS masks or SVG) come out as black squares, CJK text needs a font the image doesn't
   have, and Wikipedia's scripts hit missing APIs (`IntersectionObserver`). So sites
   mostly work, but not every site will.
2. **The embedding API fits `browser-host`.** No window is needed. Servo calls us when it has
   work (`EventLoopWaker`) and when a frame is ready; we call `paint()`. Input goes in as
   `InputEvent`s (the wheel event scrolled the page on the next frame), and the delegate
   reports load state, title and history. `RenderingContext` is a public trait, so
   `browser-host` can bring its own context: one on the Pi's GPU (V3D, GLES 3.1; Servo asks for
   GLES 3.0) whose frames go out as dmabufs, rather than Servo's software one.
3. **The dmabuf path is unproven: it needs a GPU.** In the image, EGL advertises
   `EGL_MESA_image_dma_buf_export` and describes the frame (linear `AB24`, one plane), but
   llvmpipe hands back no file descriptor, since its buffers are plain memory. Ubuntu's EGL
   in the build VM lacks the extension altogether. On the Pi, V3D buffers are real dmabufs, and
   the compositor already imports dmabufs there (`import_dmabuf`, for direct scanout). In QEMU,
   `browser-host` would fall back to reading frames back and sending them as a memfd.
4. **Memory is the cost to plan for: 270–480 MB per page.** On a 2 GB Pi 4, next to the
   compositor, db and apps, that's room for two or three heavy tabs. Keep background tabs
   unloaded or discarded rather than all resident, and run `browser-host` with a memory
   limit so a bad page can't take the system down.
5. **Size.** 104 MB for the browser against 152 MB free on the QEMU root partition (512 MB then, 1 GB since;
   with LLVM for llvmpipe in it) and about 290 MB free on the Pi 4's. It fits, without much
   room for growth.
6. **The image can't resolve names.** `/etc/resolv.conf` links to `/run/resolv.conf`, but
   NetworkManager writes `/run/NetworkManager/resolv.conf`, so nothing on the device can look
   up a host name yet (everything so far connects by address). The browser will be the first
   thing to need it.

What's left for Spike E: run the same binary on the Pi 4 (llvmpipe isn't in the Pi image,
so it needs a GPU-backed `RenderingContext`, which is the dmabuf work above), to get Pi
numbers and prove the export.

## Spike G: an app drawing with the GPU (Snowflakes)

**Question.** Can an ordinary app, sandboxed and written in JavaScript, draw 3D with the
GPU at a full frame rate on a Pi 4, with the compositor still drawing only pixels it's
handed? The test app is **Snowflakes**, after the looping "3D Snowflakes Falling"
screensaver videos (AEPlug's, `youtube.com/watch?v=kLNJa7aVrgY`): a window filled
with hundreds of pale blue and white crystal snowflakes over a deep blue background,
falling and tumbling in 3D, so some face the viewer and some are seen edge-on as thin
streaks. They're translucent and glow, and they're at many depths: the nearest large
and soft with depth of field, the farthest small and sharp.

**Approach.** As the web browser does it (M13): the GPU work happens in the app's own
process, and the compositor shows finished frames in a `surface` node. Nothing new runs
in the compositor; no shader from an app ever reaches it.

1. **A GL context in `app-host`, for apps with a `gpu` grant.** Surfaceless EGL on the
   render node, GLES 3 (V3D on the Pi, Mesa's CPU renderer in QEMU, the Mac's GPU through
   surfman), as `crates/browser-host/src/egl.rs` and `gl.rs` already do. Made once, when
   the app first asks, so apps without the grant pay nothing. The sandbox lets those apps
   open `/dev/dri/renderD128` and nothing else new.
2. **WebGL in QuickJS, the part three.js and the snowflakes need.** WebGL2, not WebGPU:
   it maps almost one to one onto GLES 3, which V3D has, where WebGPU would need V3DV
   (Spike B) and far more binding code. WebGL1 would be smaller still, but three.js has
   needed WebGL2 since r163, so WebGL1 only if the binding work turns out much larger
   and the three.js check is dropped. A `canvas` object with `getContext("webgl2")`:
   buffers, vertex arrays, programs, uniforms, textures (from blobs and from
   `Uint8Array`s), framebuffers, blending, depth, `drawArrays`, `drawElementsInstanced`.
   Each call is checked in Rust (sizes, ids, enum values) before it reaches the driver;
   nothing passes straight through. Not all of WebGL2: only what the app and one
   three.js scene need, and a list of what's left.
3. **Frames to the screen, zero-copy.** A canvas is a `surface` node in the app's window
   (`canvas({ w: "fill", h: "fill" })` in the SDK), sized in screen pixels, with the
   pointer forwarded. `app-host` renders into a ring of three buffers it shares with
   the compositor as dmabufs: GBM buffer objects on the render node, each made a GL
   framebuffer through `EGL_EXT_image_dma_buf_import`, their file descriptors sent once
   per size on the surface's `attach` stream (parts can already carry descriptors).
   Each frame says which buffer it's in, with a sync file the compositor waits on
   before reading it; the compositor imports each buffer once as a wgpu texture (as
   `Offscreen::import_dmabuf` already does for scanout buffers) and samples it in
   place, and hands it back once a newer frame is on screen. No readback, no copy.
   `requestAnimationFrame` is paced by the compositor: the next frame is asked for once
   the last is shown. Where export or import fails (Mesa's CPU renderer in QEMU, the
   Mac), it falls back to reading back into memfds, as `browser-host` does now, and the
   report says which path ran.
4. **The surface drawn straight into the frame.** Today a surface's frame is an image
   in its window's layer; with buffered windows, each new frame would redraw part of
   the window's buffer and then be copied again. Instead the compositor draws the
   surface's texture itself, clipped to the window, in the window's place in the
   stacking order, so a frame costs one sample of the app's buffer.
5. **The Snowflakes app** (`apps/snowflakes`). Flake textures made at start in
   JavaScript: six-fold symmetric branches drawn into a texture, eight or so variants,
   each with a few blurred copies (mipmaps or a pre-blurred atlas) for depth of field.
   About 400 flakes drawn with one instanced draw call over a blue gradient, each with
   its own variant, size, depth, tumble axis and speed, and drift. The fragment shader
   brightens each flake by its angle to a light, so it glints as it turns, picks the
   blur level from its distance from the focal plane, and blends additively for the
   glow. Back to front, so translucent flakes overlap properly. A control for how many
   flakes, to find where the Pi runs out; a bloom pass is a stretch goal, if the budget
   allows.

**What to measure**, on the Mac, in QEMU and on the Pi 4 at 1080p and 3440x1440, with
the window at half and at full screen:

| Measure | Why |
| --- | --- |
| Frame rate and the app's frame time (JS, GL) | Whether 60 fps holds, and what costs most |
| Zero-copy against the readback fallback, per frame | What sharing dmabufs saves on the Pi: forced to the fallback for comparison |
| Time from the app finishing a frame to it on screen | That the sync files and buffer ring don't add a refresh |
| The compositor's frame time while it runs | What a 3D app costs everything else: the KMS backend's frame log, with and without buffered windows |
| Memory of the app process, GPU memory included | What one 3D app takes of the Pi's 2 GB |
| Flakes at 30 and 60 fps on the Pi | The budget an app can plan to |
| A shader that loops for ever | What a GPU hang does to the compositor, and whether V3D's reset recovers it |

**Done when** Snowflakes runs at 60 fps in a half-screen window on the Pi 4 at 1080p
(or the report says why not and what would fix it), its frames reach the screen as
dmabufs with no copy on the Pi, a three.js scene runs unchanged
on the same WebGL2 subset, an app without the grant can't open the GPU, and the report
answers the questions below.

**Questions it should answer.**

- **WebGL2 or WebGL1.** How much binding code WebGL2 took, and whether WebGL1 would have
  been enough for the apps we expect.
- **Which buffers V3D shares.** The formats and modifiers GBM, GLES and Vulkan agree on
  (linear only, or V3D's tiled layout, which samples faster), and whether the
  compositor's Vulkan device and the app's GLES context share them cleanly.
- **Browser frames too.** Whether the same path settles Spike E's open item, `browser-host`
  sharing Servo's frames as dmabufs instead of reading them back.
- **Surfaces and buffered windows.** What drawing surfaces straight into the frame costs
  and saves, with buffered windows on and off.
- **The grant.** How Settings shows and asks for `gpu`, and how the window frame shows
  an app holds it: the driver is shared, so a driver bug is a way out of the sandbox.
- **Hangs and memory.** What the compositor does when the GPU resets, which app to stop,
  and how to cap an app's GPU memory, which cgroups don't count.

**Out of scope:** WebGPU, audio, more than one canvas per app, the Pi 3 (no usable GPU
driver), and zero-copy on the Mac and in QEMU (they use the readback fallback).

## Spike H: PDFs with hayro

`make spike-pdf` on a computer, or `tools/spike-pdf HOST [PORT]` on a running dev
image (after `tools/spike-pdf-corpus`, and with `pdf-bench` in the image or pushed to
`/opt/idealos/bin`).
The binary is [spikes/pdf-bench](https://github.com/moxonhq/moxon-os/tree/main/spikes/pdf-bench).

The question: is [hayro](https://github.com/LaurenzV/hayro) 0.7, a PDF renderer in pure
Rust (`forbid(unsafe_code)`, CPU only, MIT/Apache), good enough to draw and read PDFs
on the Pi 4, or does PDF support need pdfium (C++, from Chromium) behind FFI?

- **Corpus.** pdf.js's own test suite at a fixed commit: 1,111 PDFs, most of them bug
  reports, fuzzed files and edge cases, so far harsher than everyday PDFs. From it,
  13 picks stand for kinds of document (a paper, a 352-page book, scans in JBIG2, CCITT
  and greyscale, photos in JPEG and JPEG 2000, an A3 architectural plan, a form, two
  encrypted files), plus a 12-slide deck made with LibreOffice.
- **`bench`** opens each pick and renders up to 20 pages spread through it, 1,000 px
  wide (1x, a reader window on a 1080p screen) and 2,000 px (2x), then again on
  several threads with a cache each, then reads each page's text. Each file runs in a
  process of its own, so its peak memory is its own.
- **`sweep`** renders page 1 of every PDF in a child process with a time limit, which
  is what pdfd's sandboxed worker would see: rendered, refused, crashed or too slow.
- **Fidelity** was checked against poppler's `pdftoppm -cropbox` at the same width,
  with a script kept out of the repo (it needs Python with Pillow): page 1 of each
  PDF, both scaled to 200 px wide so anti-aliasing washes out, then the share of
  inked pixels differing by more than 48 of 255. The worst were looked at by eye.
- **Text** comes from a `Device` of our own ([text.rs](https://github.com/moxonhq/moxon-os/blob/main/spikes/pdf-bench/src/text.rs)):
  hayro hands it each glyph with its Unicode and transform, and it joins them into
  lines with boxes in page points. Compared with poppler's `pdftotext` word for word.

Numbers below are from a 2-core Intel Xeon at 2.1 GHz (a Linux cloud VM), release
build. Expect the Pi 4 to be roughly 4–8× slower per core.

| File | Pages | Open ms | 1x p50 ms | 1x max ms | 2x p50 ms | 2x max ms | 2 threads, pages/s at 1x | Text ms/page | Peak MB |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 22060_A1_01_Plans.pdf (A3 vector plan) | 1 | 4.0 | 533 | 533 | 612 | 612 | 1.8 | 1.1 | 233 |
| file_pdfjs_form.pdf | 1 | 0.1 | 7 | 7 | 22 | 22 | 121.6 | 0.4 | 65 |
| freeculture.pdf (book) | 352 | 2.9 | 15 | 63 | 30 | 84 | 102.7 | 0.9 | 118 |
| images.pdf | 1 | 0.9 | 160 | 160 | 174 | 174 | 5.6 | 0.3 | 260 |
| issue17069.pdf (AES, empty password) | 1 | 0.7 | 30 | 30 | 72 | 72 | 33.1 | 14.5 | 67 |
| perf_codecs_ccitt.pdf | 1 | 0.1 | 23 | 23 | 62 | 62 | 45.0 | 0.0 | 70 |
| perf_codecs_jbig2.pdf | 1 | 0.1 | 85 | 85 | 133 | 133 | 11.5 | 0.1 | 79 |
| perf_codecs_jpx.pdf (JPEG 2000) | 1 | 0.3 | 284 | 284 | 276 | 276 | 3.5 | 0.1 | 277 |
| perf_images_jpeg_large.pdf | 1 | 0.9 | 99 | 99 | 106 | 106 | 11.2 | 0.1 | 111 |
| perf_images_scan_bilevel.pdf (scan with OCR text) | 1 | 0.2 | 133 | 133 | 170 | 170 | 6.8 | 3.2 | 175 |
| perf_images_scan_gray.pdf | 1 | 1.2 | 41 | 41 | 88 | 88 | 24.5 | 1.9 | 68 |
| secHandler.pdf (AES-256) | 1 | 9.5 | 6 | 6 | 22 | 22 | 113.2 | 0.3 | 60 |
| slides.pdf | 12 | 0.5 | 10 | 21 | 16 | 31 | 137.2 | 0.4 | 47 |
| tracemonkey.pdf (paper) | 14 | 0.6 | 30 | 61 | 56 | 110 | 56.9 | 5.0 | 86 |

Sweep of all 1,111 (10 s limit, 800 px wide):

| Outcome | Files |
| --- | --- |
| Rendered | 1,091 |
| Refused to open | 18 |
| Crashed (panic or signal) | 0 |
| Over 10 s | 2 |

Per rendered file, process start included: p50 16 ms, p95 244 ms, max 4.9 s. Of the
18 refused, 7 need a password (poppler refuses those too) and 5 poppler can't open
either (broken xrefs, a Brotli filter). The other 6 poppler renders: two that hayro
wrongly takes as needing a password, two fuzzed files, one with an encrypted
attachment and one malformed. Of the two over the limit, one
poppler can't open either; the other, `issue16263.pdf` (58 KB, one page), was still
running after 120 s.

Fidelity, page 1 of the 1,066 both could render at the same size:

| Share of inked pixels that differ | PDFs |
| --- | --- |
| 1% or less | 41% |
| 5% or less | 59% |
| 25% or less | 83% |
| 50% or less | 90% |

The share overstates differences: tracemonkey's first page scores 7.8% and is the same
to the eye. Looking at a random dozen above 50% and a dozen between 10 and 50%,
**poppler was as often the one that was wrong**: blank pages, boxes for glyphs or
garbled images where hayro drew the page. Where hayro was wrong it was annotations
and form fields with no appearance stream (poppler draws these itself; hayro only
draws appearance streams), one JPEG 2000 with a soft mask in odd colours, and
substitute fonts where a font isn't embedded.

Text, words found in poppler's text (ligatures such as ﬁ written as letters):

| Page | poppler's words | Found |
| --- | --- | --- |
| tracemonkey p1, p5 (two columns) | 757, 1,372 | 97.5%, 99.1% |
| freeculture p50, p200 | 429, 440 | 98.8%, 98.9% |
| slides p2 | 68 | 100% |
| scan with invisible OCR text | 919 | 100% |
| form | 11 | 100% |
| issue17069 (rotated watermark) | 31 | 61% |

Lines come out in reading order on both columns of the paper, with boxes that match the
page; rotated text is the gap, because the line joiner assumes horizontal lines.

### On the Pi 4

`tools/spike-pdf` on a Raspberry Pi 4 Model B with 2 GB of RAM, booted from an SD card.
This board's cores top out at 1.5 GHz (an early Pi 4; later ones run at 1.8 GHz, so
expect those to be about 15% faster). The image was the Buildroot rpi4 build from
this branch; `pdf-bench` (5.7 MB stripped) was pushed to `/opt/idealos/bin` instead
of reflashing. The desktop wasn't running (session had been stopped), so nothing else
was competing for the cores: this is the best case. 47 °C afterwards, well short of
throttling. The corpus was fetched on a Mac without LibreOffice, so there's no slide
deck here.

| File | Pages | Open ms | 1x p50 ms | 1x max ms | 2x p50 ms | 2x max ms | 4 threads, pages/s at 1x | Text ms/page | Peak MB | 1x p50, × x86 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 22060_A1_01_Plans.pdf (A3 vector plan) | 1 | 16.4 | 4,895 | 4,895 | 3,949 | 3,949 | 0.4 | 4.8 | 157 | 9.2 |
| file_pdfjs_form.pdf | 1 | 0.3 | 24 | 24 | 89 | 89 | 40.7 | 1.3 | 51 | 3.4 |
| freeculture.pdf (book) | 352 | 11.2 | 61 | 258 | 174 | 343 | 33.5 | 5.2 | 91 | 4.1 |
| images.pdf | 1 | 3.0 | 714 | 714 | 841 | 841 | 1.4 | 1.0 | 100 | 4.5 |
| issue17069.pdf (AES, empty password) | 1 | 2.3 | 147 | 147 | 337 | 337 | 7.2 | 74.5 | 57 | 4.9 |
| perf_codecs_ccitt.pdf | 1 | 0.3 | 125 | 125 | 299 | 299 | 8.5 | 0.1 | 61 | 5.4 |
| perf_codecs_jbig2.pdf | 1 | 0.3 | 337 | 337 | 511 | 511 | 3.1 | 0.1 | 63 | 4.0 |
| perf_codecs_jpx.pdf (JPEG 2000) | 1 | 1.1 | 1,274 | 1,274 | 1,403 | 1,403 | 0.7 | 0.1 | 142 | 4.5 |
| perf_images_jpeg_large.pdf | 1 | 2.9 | 640 | 640 | 888 | 888 | 1.6 | 0.1 | 97 | 6.5 |
| perf_images_scan_bilevel.pdf (scan with OCR text) | 1 | 0.5 | 622 | 622 | 829 | 829 | 1.6 | 13.2 | 125 | 4.7 |
| perf_images_scan_gray.pdf | 1 | 3.2 | 181 | 181 | 392 | 392 | 6.0 | 13.9 | 51 | 4.4 |
| secHandler.pdf (AES-256) | 1 | 52.1 | 26 | 26 | 94 | 94 | 38.5 | 0.9 | 47 | 4.3 |
| tracemonkey.pdf (paper) | 14 | 2.7 | 176 | 359 | 288 | 538 | 22.0 | 22.8 | 71 | 5.9 |

That's one of four runs. The others agree to within about 20% on single-page files
(the plan took 4.8–5.9 s at 1x) and closer on the multi-page ones. Two cautions about
the columns. Open times swung between runs, up to 200× slower in the first two (cold
caches, or the cores still clocked down to 600 MHz, most likely), so treat them as
noisy. And on single-page files the 2x render can beat the 1x one, because 1x runs
first and pays for parsing the page's objects.

More threads help. Pages per second at 1x, the same files with `--threads 1`, `2` and `4`:

| File | 1 thread | 2 threads | 4 threads |
| --- | --- | --- | --- |
| freeculture.pdf (20 pages) | 12.0 | 21.6 (1.8×) | 33.5 (2.8×) |
| tracemonkey.pdf (14 pages) | 7.2 | 13.4 (1.9×) | 22.0 (3.1×) |

Sweep of all 1,111 (30 s limit, 800 px wide, each render capped at 1 GB of address
space with `ulimit -v`, as a sandboxed worker would be):

| Outcome | Files |
| --- | --- |
| Rendered | 1,088 |
| Refused to open | 18 (the same number as on x86) |
| Out of memory (1 GB cap) | 4 |
| Over 30 s | 1 (`bug1978317.pdf`) |

Per rendered file, process start included: p50 87 ms, p95 899 ms, max 11.9 s.

The four out of memory are allocation failures, not bugs in hayro's code: Rust aborts
the process when an allocation fails, and the abort counts as a crash.

- `issue19517.pdf` (6 MB) asks for 3.4 GB at once.
- `tiling-pattern-large-steps.pdf` (983 bytes) asks for 1.3 GB.
- `tiling-pattern-box.pdf` (60 KB) grows past 1 GB.
- `issue16263.pdf` (58 KB) grows until it asks for 512 MB at 7 s. That's the file that
  "ran past 120 s" on x86: it wasn't slow, it was eating memory the VM had to spare.

On x86 these rendered or ran on, because nothing capped them. The first Pi run had no
cap either. There `tiling-pattern-box.pdf` grew to 1.7 GB on a 2 GB board and woke
the kernel's OOM killer: once in the sweep, and twice more while reproducing it. It
chose `pdf-bench` each time, but it could have chosen anything (another program on the
board was running at the time), so `tools/spike-pdf` now sets the cap.

### Findings

1. **Go for hayro, now on the Pi too.** It opened 98% of a deliberately hostile corpus,
   drew what poppler draws or better on nearly all of it, opened all 13 encrypted files
   that need no password (RC4, AES and AES-256), and has a usable interpreter for text.
   On the Pi 4 it rendered the same files with no crash of its own; every failure was
   a hostile file running out of memory (finding 4). It's one more crate in the
   workspace that cross-builds like the rest (it built in the Buildroot image with no
   changes), where pdfium would be a prebuilt C++ library from outside Buildroot. Keep
   the `Renderer` trait so pdfium stays possible.
2. **On the Pi, documents are fine and heavy pages are slow.** Per core the Pi 4 at
   1.5 GHz is 4–6× slower than the x86 VM, and 9× on the vector plan. Text pages take
   25–180 ms at 1x (the form 24 ms, the book 61, the paper 176) and 90–290 ms at 2x,
   the worst page 360 ms at 1x. Four cores give about 3× (the book at 33 pages a
   second), so a screenful of two or three pages comes in about 0.1–0.2 s. Images,
   scans and JPEG 2000 take 0.1–1.3 s a page, and the A3 plan 4–6 s. So, as planned: pdfd shows a quick
   low-resolution render (or the last one, stretched) first, renders the pages near the
   screen at once on all four cores, and never holds the list up for one slow page.
   hayro itself renders each page on one thread (its vello_cpu threads are set to 0)
   and its author says no performance work has been done yet, so this should improve.
3. **Every worker needs a time limit, and 10 s a page is too tight on the Pi.** The
   slowest page that did render took 11.9 s, and one file (`bug1978317.pdf`) ran past
   30 s. A limit of 20 s a page covers everything that finished. pdfd kills a worker
   that overruns and shows that page as failed, as the plan has it.
4. **Every worker needs a hard memory cap, set per process.** Four corpus files need
   more than 1 GB; one asks for 3.4 GB at once, and another is 983 bytes long. Rust
   aborts when an allocation fails, so there's no panic to catch: the cap has to be on
   the worker process (`RLIMIT_AS` or a cgroup), pdfd treats SIGABRT as "page failed",
   and the cap must be well below the board's RAM, so the worker fails before the
   kernel's OOM killer picks a victim. Real
   documents peaked at 47–157 MB on the Pi, lower than x86's 230–280 MB for the same
   heavy files (not looked into). 384 MB per worker still covers both with room to
   spare; 256 MB would hold on the Pi alone.
5. **Text is good enough for search and highlights.** 98–100% of words, in reading
   order, with boxes, at 1–15 ms a page on x86 and 0.1–23 ms on the Pi (75 ms for the
   encrypted page with the rotated watermark). A 352-page book's text takes about 2 s
   on the Pi, so import can read every page. To do: rotated text, and NFKC rather than
   a ligature table. Fonts without a Unicode mapping give no text, as in any viewer.
6. **Missing in hayro, wanted later:** annotations and form fields without an
   appearance stream; two files it takes for password-protected that poppler opens;
   the outline (table of contents) isn't parsed, but the catalog is reachable through
   `XRef::root_id`, so reading it is ours to write. A password can be passed to
   `Pdf::new_with_password` (not tried here).
7. **Size:** `pdf-bench` is 9 MB with hayro's embedded fallback fonts and CMaps, and
   hayro brings in 85 crates (the `image` crate among them).

Not measured on the Pi 4: the slide deck (no LibreOffice where the corpus was
fetched), rendering with the desktop running alongside, and a board at 1.8 GHz.
## Spike I: screen sharing with the Pi's video hardware

`share-probe [--frames N] [--fps N] [--bitrate MBPS] [--stream WxH] [--isp] [--out FILE.h264] [--dump FILE.bgrx] [--serve PORT]`,
and `share-probe --list` for what the board offers. Branch `spike/screen-share`.

**Question.** Can the Pi 4 stream its own screen while the desktop keeps its frame rate?
The CPU (four A72 cores) and the GPU (V3D, already at 57 ms a frame at 3440x1440)
have nothing to spare, so the encoding has to happen somewhere else. The Pi 4's
VideoCore has a hardware H.264 encoder and an ISP that scales and converts colour. Linux
exposes both through `bcm2835-codec` as V4L2 memory-to-memory devices (on a stock kernel,
`/dev/video11` encode and `/dev/video12` ISP). The Pi 5 has no H.264 encoder, so this
only works on the Pi 4.

**Answer, from a Pi 4.** It depends on the screen size. The pipeline works zero-copy,
with no copy and no stall, at both sizes tried.

- **At 1920x1080**, yes at 30 fps. The encoder reads the scanout buffers itself, with
  no ISP. Sharing costs the desktop 0.8 ms a frame and 0.3 ms of CPU, and a frame is
  coded 27 ms after it's handed over. See [At 1920x1080](#at-1920x1080).
- **At 3440x1440**, yes at 15 fps, not at 30. Sharing 15 frames a second costs nothing
  measurable. Sharing 30 costs 3.3 ms a frame (39 fps drops to 34) and 1.7 ms of CPU,
  because the ISP reads the whole 20 MB screen each time and competes with the GPU and
  the display for memory. The ISP (15–17 ms) and the latency (about 40 ms with the
  hardware to itself) both miss their bars. See [Results on a Pi 4 at 3440x1440](#results-on-a-pi-4-at-3440x1440).

**Pipeline** ([pipeline.rs](https://github.com/moxonhq/moxon-os/blob/main/crates/compositor/src/backend/kms/share/pipeline.rs)):

```text
compositor --(direct scanout, Spike B)--> KMS dumb buffer (XRGB8888, e.g. 3440x1440)
                                             | same dma-buf, no copy
                                             v
                       ISP: scale to fit 1920x1080, RGB -> YUV420 (full-range BT.601)
                                             | ISP buffers exported as dma-bufs
                                             v
                       H.264 encoder: High profile, level 4.2, VBR, SPS/PPS on every keyframe
                                             | Annex B, SPS rewritten to say full range (vui.rs)
                                             v
                       file, and/or one viewer over TCP (ffplay, VLC, GStreamer)
```

- **Zero-copy.** Each scanout buffer is queued on the ISP as the same dma-buf that the
  display shows. The ISP's own buffers are exported (`VIDIOC_EXPBUF`) and queued on the
  encoder. The CPU only touches the coded bytes.
- **No ISP when it isn't needed.** If the screen already fits the encoder (1920x1080 or
  smaller) and the encoder reads XRGB, the scanout buffers go straight to the encoder.
  `--isp` forces the ISP step, for comparison. At 1080p the direct path costs half what
  the ISP does. `--mode WxH` picks a display mode other than the monitor's preferred
  one, in share-probe and kms-probe both.
- **Pacing** ([pace.rs](https://github.com/moxonhq/moxon-os/blob/main/crates/compositor/src/backend/kms/share/pace.rs)).
  A frame is handed over right after its flip, at most `--fps` times a second, on a
  deadline that moves on by one interval each time. The compositor doesn't draw into a
  buffer the hardware still holds. The time it waits for one is the stall row in the
  report, and it should be zero. If the encoder falls behind, the frame is dropped, not
  queued.
- **Late joiners.** SPS and PPS go out with every keyframe, and a keyframe every 2 s
  (`H264_I_PERIOD`). When a viewer connects, the encoder is asked for a keyframe at once
  (`FORCE_KEY_FRAME`). A viewer that falls 512 KB behind loses its backlog and waits for
  the next keyframe, so a slow network costs frames, not latency.
- **V4L2 without a crate** ([v4l2.rs](https://github.com/moxonhq/moxon-os/blob/main/crates/compositor/src/backend/kms/share/v4l2.rs)).
  About 15 ioctls through libc, in either API: the Raspberry Pi kernel's
  `bcm2835-codec` has been multi-planar only since 6.1, and older kernels are
  single-planar. Callers see one plane per frame either way. The tests check every
  structure size, field offset, ioctl number and control ID against
  `<linux/videodev2.h>`. `v4l2r` and `v4l` would have brought bindgen into the
  Buildroot build.
- **Colour** ([vui.rs](https://github.com/moxonhq/moxon-os/blob/main/crates/compositor/src/backend/kms/share/vui.rs)).
  The codec makes BT.601 either way, but says otherwise or nothing. The ISP writes full
  range and the SPS says nothing, so players would assume limited range. The encoder's
  own conversion is limited range, but its SPS says BT.709. Each SPS is rewritten to say
  what the pixels are: BT.601, full range after the ISP and limited without it, with sRGB
  primaries and transfer.

**Changes outside the spike:**

- **Scanout buffers are padded to 16 rows**
  ([display.rs](https://github.com/moxonhq/moxon-os/blob/main/crates/compositor/src/backend/kms/display.rs)).
  The codec works in 16-row macroblocks and computes a frame's size from rows rounded up
  to 16. On a 1080-row screen it would refuse a 1080-row dma-buf as too small. The
  framebuffer still covers only the shown rows. The cost is 8 rows a buffer at 1080p.
  At 1080p on the board the codec took the 1088-row buffers.
- **The Pi 4 kernel fragment** (`image/board/rpi4/linux.fragment`) names the codec
  options with the values `bcm2711_defconfig` already gives them (VCHIQ built in; MMAL,
  `VC_SM_CMA` and `VIDEO_CODEC_BCM2835` as modules), checked against the rpi4 build's
  `.config`. The fragment keeps a kernel update from dropping them unnoticed. The image
  on the board predates the fragment and loads all three modules.
- `share-probe` ships in the image beside `kms-probe`, `tools/lint-device` checks it,
  and `tools/deploy-one share-probe HOST` pushes it.

**To run on the Pi** (stop the session first, as for kms-probe):

```sh
share-probe --list                         # is bcm2835-codec there, and which formats?
share-probe --frames 600                   # the numbers
share-probe --frames 600 --fps 15          # the rate that leaves the desktop alone
share-probe --frames 600 --mode 1920x1080  # a screen the encoder reads itself
share-probe --frames 600 --mode 1920x1080 --isp   # the same through the ISP
share-probe --frames 60 --out s.h264 --dump s.bgrx   # check colours: s.bgrx is the last frame in s.h264
share-probe --frames 100000 --serve 5901   # then, on the Mac:
ffplay -probesize 32 -analyzeduration 0 -flags low_delay -framedrop -f h264 tcp://PI:5901
```

(Not `-fflags nobuffer`, as first written here: it throws away the keyframe ffplay
read while probing, and a still screen sends the next one many seconds later, so
nothing shows. mpv needs `--vd-lavc-threads=1` as well, or it holds frames back.)

### Results on a Pi 4 at 3440x1440

Pi 4 Model B (2 GB) at 192.168.86.51 on Wi-Fi, a 3440x1440 monitor at 60 Hz, kernel
6.12.47-v8, Mesa 26.1.8 V3DV, VideoCore core clock 550 MHz (`hdmi_enable_4kp60`). The
session ran with only a shell. The stream is 1920x800, the screen scaled by 0.56.

**What broke, and the fixes:**

1. **`bcm2835-codec` is multi-planar only** (caps `0x4204000`,
   `V4L2_CAP_VIDEO_M2M_MPLANE`). The spike was written for the single-planar API, so it
   found no device it could drive. v4l2.rs now speaks both: a `Device` maps CAPTURE and
   OUTPUT to the `_MPLANE` types and sends formats and buffers through one-plane
   `v4l2_pix_format_mplane` and `v4l2_plane` arrays.
2. **Red and blue were swapped.** The codec lists `BGR4` as "32-bit BGRA/X", which by
   V4L2's naming is XRGB8888's bytes, but the firmware reads it as R, G, B, X: the
   blue-grey desktop came out peach. It reads `AB24` (V4L2's RGBA) as B, G, R, A, so the
   probe asks for that. Found by converting a dump of the scanout buffer (`--dump`) and
   comparing it with the decoded stream: as BGRX, full-range BT.601, the mean error is
   0.9 in Y and 0.2 in U and V (out of 255). `AB24` and `BGR4` cost the same.
3. **Full-range colour with nothing in the stream to say so.** The ISP writes full-range
   BT.601 whatever it is asked for. Neither the colour space on either side nor
   `V4L2_PIX_FMT_FLAG_SET_CSC` with limited range changed a pixel. The driver echoes the
   request back, but the output stays the same. The SPS has a VUI, with
   `video_signal_type_present_flag` 0, so players assumed limited range: darker darks,
   brighter lights. vui.rs adds the video signal type, and ffprobe now reads
   `color_range=pc`, `smpte170m`, `bt709`, `iec61966-2-1`.
4. **The stream ran at 18 fps, not 30.** The pacing counted the interval from the last
   frame shared, which at 36 fps drawn shares every other frame. pace.rs keeps a deadline
   instead. Every number below is from after this fix.
5. **The ISP and latency rows measured the frame loop.** A finished buffer is only
   noticed once a frame, after the flip, so those rows counted whole frame times. The
   report now also times 60 frames with the hardware to itself, each waited for in
   `poll()`.
6. The fragment had `CONFIG_BCM2835_VCHIQ=m`; the defconfig builds it in (`=y`).
7. `make lint` failed on macOS: sink.rs was dead code where the Linux-only frame loop
   isn't built.

What didn't break: importing the scanout dma-bufs (vc-sm-cma) worked first time, the
driver kept the 13,760-byte pitch and sizes asked for, the encoder accepted every
control, and `S_FMT` capture-then-output was fine.

**The report**, `share-probe --frames 600` (30 fps), on an otherwise idle board:

```text
Pipeline: scanout buffers -> bcm2835-codec-isp (/dev/video12) -> bcm2835-codec-encode (/dev/video11), AB24 in, set up in 36 ms
Stream: H.264 1920x800 at up to 30 fps, 8 Mbit/s VBR, keyframe every 60 frames
CMA: 420 MB free of 512 MB

| Stage | p50 | p99 |
| --- | --- | --- |
| Render into the scanout buffer | 27.66 ms | 37.47 ms |
| Wait for the hardware to release a buffer | 0.00 ms | 0.00 ms |
| ISP: scale and convert | 28.88 ms | 39.13 ms |
| Encode | 57.77 ms | 73.90 ms |
| Handed over to packet out (ISP + encode) | 85.85 ms | 113.76 ms |

The hardware alone (60 frames, each waited for in poll()):

| Stage | p50 | p99 |
| --- | --- | --- |
| ISP: scale and convert | 17.09 ms | 17.37 ms |
| Encode | 22.19 ms | 23.11 ms |
| Handed over to packet out (ISP + encode) | 39.28 ms | 40.22 ms |

600 frames drawn in 17.77 s = 33.8 fps; 515 handed to the encoder, 0 dropped (no room), 515 coded
Packets: 5.3 KB average, keyframes 32.4 KB (9); 1.37 Mbit/s over the run
First packet carries SPS, PPS and an IDR slice: yes
CPU: 14.8 ms per drawn frame (10.7 user, 4.1 system; 50% of one core), drawing included
```

**Against `kms-probe --direct --damage --buffers 3`**: three rounds, each probe 600
frames, run in turn so drift hits them all alike. CPU is the process's whole run,
setup included.

| | kms-probe | share 30 fps | share 15 fps | share 1 fps |
| --- | --- | --- | --- | --- |
| Render p50 | 24.52 / 24.33 / 25.37 ms | 28.21 / 27.77 / 27.96 ms | 25.50 / 25.57 / 25.21 ms | 25.06 / 25.02 / 25.05 ms |
| Desktop frame rate | 38.5–39.9 fps | 34.0–34.6 fps | 37.9–38.4 fps | 38.9–39.2 fps |
| CPU for 600 frames | 7.86 / 7.62 / 8.02 s | 9.07 / 8.65 / 8.87 s | 8.02 / 7.82 / 7.67 s | 7.91 / 7.75 / 7.80 s |
| Stall p50 / p99 | | 0.00 / 0.00 ms | 0.00 / 0.00 ms | 0.00 / 0.00 ms |
| Handover to packet, in the loop | | 86 ms | 54 ms | 58 ms |

The cost isn't proportional to the frames shared. At 15 fps it's in the noise. At 30
the hardware never rests: about 40 ms of ISP and encoder work arrives every 33 ms.
Frames queue (86 ms in the loop), and render and CPU time grow. Memory bandwidth is
the likely shared limit. Scanout refresh alone reads 1.2 GB/s at this size, and the
ISP adds 20 MB a shared frame.

Earlier runs looked worse (+3 ms at "30 fps", which was really 18). Another session's
`pdf-bench --threads 4` was running on the same Pi then. All the figures here come
from runs with nothing else on the board.

**The stream to a Mac** (`--serve 5901`, and a test viewer that times what arrives and
saves it for ffmpeg). The viewer connected 6 s into the run, over Wi-Fi with a 10 ms
round trip:

- First byte, an IDR with its SPS and PPS, 100–122 ms after connecting.
- 598 frames in 20 s (29.9 fps), 1.4 Mbit/s. Gap between frames p50 30 ms, p99 92 ms.
- No decode errors (`ffmpeg -v error`), no resyncs.

**Text and colour.** Text is readable but soft. Body text about 13 px high on the
screen is about 7 px in a 1920-wide stream, and the 0.56 scale limits it, not the
bitrate: VBR used 1.4 of the 8 Mbit/s it was allowed. Colours match the screen (see
fix 2).

**Pass bars:**

| Question | Pass | Result |
| --- | --- | --- |
| Does the encoder accept the scanout dma-bufs (format, pitch, size)? | Starts at all | **Pass**, after the multi-planar and `AB24` fixes |
| Does sharing slow the desktop? | Within 1 ms; stall p99 under 1 ms | Stall **pass** (0.00 ms). Render **fails at 30 fps** (+3.3 ms, 39 → 34 fps) and **passes at 15** (+0.7 ms) |
| ISP cost at 3440x1440 to 1920x800 | Under 10 ms | **Fail**: 14.5–17.1 ms p50 |
| Latency, handover to coded bytes | Under 33 ms at 30 fps | **Fail**: 33–40 ms p50 with the hardware to itself; 86 ms in the frame loop at 30 fps |
| Bitrate for desktop text | Text readable at 8 Mbit/s | **Pass**: readable at 1.4 Mbit/s; the downscale, not the bitrate, softens it |
| CPU cost | Under 1 ms more | **Fails at 30 fps** (+1.7 ms a drawn frame), **passes at 15** (none measurable) |
| CMA headroom | Enough left for 3 ISP and 4 packet buffers | **Pass**: 420 MB free while sharing (70 MB while page cache had borrowed it) |

**What this means for the plan:**

- Share at 30 fps on screens that fit the encoder (1920x1080 or smaller), where it
  reads them itself. On larger screens, share at 15 fps by default, and skip frames
  with no damage. An idle
  desktop then costs nothing, and dragging costs less than a millisecond a frame.
- Put the V4L2 fds in the compositor's event loop. Packets then come out at the
  hardware's ~40 ms, not a frame later.
- Sharing one window (an ISP crop) reads less than the whole screen and keeps small
  text at full size. At 3440 wide that matters more than the bitrate does.
- Keep the `AB24` choice and the SPS rewrite when the pipeline moves into the
  compositor. Without them colours are wrong and nothing else says so.

**Not tested on the board:**

- Glass-to-glass latency. It needs a camera filming both screens. The parts measured:
  about 40 ms in the hardware, 86 ms in the loop at 30 fps, and a 10 ms network round
  trip, plus whatever ffplay adds. At 1080p: 27 ms and 40 ms.
- The image built with the new kernel fragment.

### At 1920x1080

The same Pi and monitor in its 1920x1080 mode (`--mode 1920x1080`), with an idle
board. Here the screen fits the encoder, which reads the scanout buffers itself.

**Against `kms-probe --mode 1920x1080 --direct --damage --buffers 3`**: six rounds,
each probe 600 frames, run in turn.

| | kms-probe | direct, 30 fps | direct, 15 fps | through the ISP, 30 fps |
| --- | --- | --- | --- | --- |
| Render p50, mean of 6 | 17.86 ms | 18.68 ms (+0.8) | 18.69 ms (+0.8) | 19.43 ms (+1.6) |
| Desktop frame rate | 49.7–53.2 fps | 48.9–50.9 fps | 50.7–51.3 fps | 46.9–48.1 fps |
| CPU for 600 frames, mean | 7.74 s | 7.94 s (+0.3 ms a frame) | 7.91 s (+0.3) | 8.67 s (+1.6) |
| Stall p50 / p99 | | 0.00 / 0.00 ms | 0.00 / 0.00 ms | 0.00 / 0.00 ms |
| Handover to packet, alone | | 26.9 ms (p99 29.0) | 29.7 ms | 30.7 ms (ISP 5.9) |
| Handover to packet, in the loop | | 40 ms | 40 ms | 63–65 ms |

Sharing a 1080p screen directly costs about the same at 30 fps as at 15. The encoder
reads the 8 MB screen once and converts it itself, so nothing else reads the frame
again. Through the ISP, the frame is read, written as YUV and read again, and that
costs twice as much.

**The stream to a Mac**: first IDR 120 ms after connecting, then 598 frames in 20 s
(29.9 fps) at 1.9 Mbit/s, with no decode errors and no resyncs. At 1:1, text is sharp.

**Colour.** The encoder reads `AB24` the right way round too. Its own conversion is
limited-range BT.601. Against `--dump`, BT.601 limited matches at Y 0.6, U 0.7, V 0.6,
while full range is 16 off in Y, and on saturated pixels BT.709 is twice as far off as
BT.601. But its SPS says limited-range BT.709, which would shift reds and blues in a
player that believes it. vui.rs now replaces the encoder's video signal type as well as
adding a missing one. Both paths now decode as what they are: `tv`/`smpte170m` direct,
`pc`/`smpte170m` through the ISP.

**Pass bars at 1080p:**

| Question | Pass | Result |
| --- | --- | --- |
| Does the encoder accept the scanout dma-bufs? | Starts at all | **Pass**: 1088-row buffers, 7,680-byte pitch, `AB24` |
| Does sharing slow the desktop? | Within 1 ms; stall p99 under 1 ms | **Pass** at 30 fps: +0.8 ms, stall 0.00 ms |
| ISP cost | Under 10 ms | Not needed. Forced with `--isp` at 1080p with no scaling, 5.9 ms |
| Latency, handover to coded bytes | Under 33 ms at 30 fps | **Pass** with the hardware to itself: 26.9 ms (p99 29.0). 40 ms in the frame loop |
| Bitrate for desktop text | Text readable at 8 Mbit/s | **Pass**: sharp at 1.9 Mbit/s |
| CPU cost | Under 1 ms more | **Pass**: +0.3 ms a frame |
| CMA headroom | Enough left for the buffers | **Pass**: 459 MB free |

The first mode change after the compositor stopped logged one kernel warning in vc4
(`__vc4_hvs_stop_channel`). Seven more mode changes and runs added none, and the
display kept working.

**Still open:**

- **The pointer isn't in the stream.** The pointer is on the hardware cursor plane, not in
  the scanout buffers. The viewer will need the cursor position and image sent alongside,
  or the compositor will need to draw it into a copy.
- **Damage.** Each shared frame is a full frame for the ISP to read, even when nothing
  changed. Skipping undamaged frames is the first thing the compositor version should do.
- The hardware-alone ISP time was 11–13 ms in runs while another process kept the CPU at
  full clock, and 15–17 ms on an idle board, with the VideoCore clocks reading the same.
  Not investigated.

## Spike J: photos on the Pi 4 (thumbnails, HEIC, EXIF, a grid)

The binary is [spikes/photo-bench](https://github.com/moxonhq/moxon-os/tree/main/spikes/photo-bench):

- `photo-bench jpeg FILE...` decodes each JPEG whole and at 1/8 with `jpeg-decoder`
  (the compositor's decoder, one thread), then makes a thumbnail: decoded at the
  smallest scale that still covers 256 px on the short side, shrunk to 256 by area
  averaging, turned upright from its EXIF orientation, and encoded at quality 80 with
  `jpeg-encoder` 0.7 (pure Rust). Each file runs in a process of its own, so its peak
  memory is its own. `--orientation 6` pretends every file is sideways, to time the turn.
- `photo-bench heic FILE...` (built `--features heic`) decodes each HEIC with libheif
  1.23.7 and libde265, on one thread and with libheif's tile threads, then makes a
  thumbnail from it and a full-size JPEG at quality 85 for showing.
- `photo-bench thumbs [--threads N] FILE...` makes thumbnails of every file on N
  threads at once, as an import would: photos per second.
- `photo-bench exif FILE...` reports what `kamadak-exif` 0.6 reads from each file.
  GPS is reported as present or not, never printed.
- `photo-bench grid --thumbs DIR` opens a window holding a `scroll` with a `grid` of
  120 `image` nodes, 180 px square, in the compositor (as a library, offscreen at
  3440x1440, the Pi's monitor). The thumbnails are handed to it as dbd would answer its
  blob fetches, so it decodes them as it decodes any image. It draws frames a vblank
  apart until every thumbnail shows, reporting how long handing them over held up the
  compositor's thread and each loading frame's time and uploads. Then the wheel scrolls the
  grid 40 px a frame, down and back up, for 240 frames, each frame going through layout,
  the draw list, damage over three buffers and the GPU, waited on, as `drag-bench` does.
  `--placeholders` never loads the thumbnails, so every tile stays a grey box.
  `--upload-kb N`, `--uploads N` and `--decoders N` set the compositor's upload budget
  a frame and its decoding threads (added with the stage that moved decoding off the
  compositor's thread; its numbers are in the Photos section of the plan).

**Running it.** On a Mac, `brew install libheif`, then
`RUSTFLAGS="-L /opt/homebrew/lib" cargo build --release -p photo-bench --features heic`.
For the Pi, libheif and libde265 were built in the build VM with Buildroot in an output
directory of their own (a defconfig of the rpi4 build's toolchain lines plus the two
packages, so the shared rpi4 output wasn't touched), and `photo-bench` linked against
them with the image's toolchain: `cargo build --release --target aarch64-unknown-linux-gnu
-p photo-bench --features heic` with
`CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER` set to the toolchain's
`aarch64-buildroot-linux-gnu-gcc` and `RUSTFLAGS="-C link-arg=--sysroot=OUT/host/aarch64-buildroot-linux-gnu/sysroot"`.
On the board it runs with `LD_LIBRARY_PATH` pointing at the two libraries. Without
`--features heic` it needs nothing outside the workspace. Every run is a timing run, so
claim the Pi exclusively first (`tools/pi-claim 192.168.86.51 "Spike J photo-bench"`),
keep the binary, libraries and photos under `/data/<branch>/`, and `tools/pi-release`
when done (see "Using the Pi" in AGENTS.md).

**Files.** Five camera JPEGs: a Panasonic DMC-ZS5 and a Casio EX-Z90 (12 MP, 2010), a
Nikon D600 (24 MP), and two iPhone 13 Pro Max photos (12 MP). One HEIC straight from
an iPhone 13 Pro Max (12 MP, 48 tiles of 512x512, stored sideways with an `irot`), and
the five JPEGs converted to HEIC by macOS (`sips`), and to PNG (`sips`) and WebP
(`cwebp -metadata exif`) for EXIF. None of those carry GPS, so a phone photo that does
(a Huawei) was converted to all four as well. None of the files were added to the repo.

**Where.** The Pi 4 is the 1.5 GHz board (2 GB) with the desktop running but idle (the
compositor at 2% CPU), `ondemand` governor, 44–52 °C. `photo-bench` was built in the
build VM with the image's toolchain and pushed to `/data/photo-spike` with the two
libraries beside it, rather than reflashing. The comparison machine is an Apple M3
(arm64, not x86: there was no x86 machine to hand), with Homebrew's libheif 1.23.7 and
libde265 1.1.3.

### JPEG: decoding and thumbnails

Five runs of each, median, in ms; the thumbnail columns are its steps.

| File | Size | Whole, Pi | 1/8, Pi | Thumb, Pi | of which decode / shrink / encode | Whole, M3 | 1/8, M3 | Thumb, M3 | Thumb KB | Peak MB, thumb / whole (Pi) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Panasonic DMC-ZS5, 4000x3000 | 4.5 MB | 529 | 200 | 213 | 199 / 11 / 3 | 130 | 62 | 65 | 16 | 14 / 122 |
| Casio EX-Z90, 3000x4000 | 3.2 MB | 632 | 439 | 470 | 439 / 24 / 8 | 128 | 59 | 61 | 19 | 12 / 115 |
| Nikon D600, 6016x4016 | 4.6 MB | 1,047 | 318 | 341 | 318 / 20 / 4 | 190 | 77 | 79 | 13 | 16 / 219 |
| iPhone 13 Pro Max, 4032x3024 | 1.6 MB | 532 | 124 | 139 | 122 / 14 / 4 | 92 | 31 | 32 | 14 | 11 / 116 |
| iPhone 13 Pro Max, 3024x4032 | 2.6 MB | 534 | 161 | 181 | 164 / 14 / 4 | 99 | 41 | 43 | 13 | 12 / 124 |

Turning a thumbnail a quarter (`--orientation 6`) adds 1.2 ms on the Pi (0.2 on the M3).
The Pi is 4–6× slower than the M3 on a whole decode and 3–7× at 1/8.

Thumbnails of the five files over and over, as an import makes them (40 each run, the Pi
warmed up first; its first single-thread run, cores still at 600 MHz, managed 3.7 a second):

| Threads | Pi, photos/s | Pi, p50 each | M3, photos/s |
| --- | --- | --- | --- |
| 1 | 4.9 | 196 ms | 16.8 |
| 2 | 9.1 | 222 ms | |
| 4 | 13.9 | 261 ms | 54.6 |

Peak memory was 28 MB on one thread and 42 MB on four.

### HEIC with libheif and libde265

Three runs of each, median, in ms. "4 threads" is libheif decoding a file's tiles in
parallel (`heif_context_set_max_decoding_threads`).

| File | Size | Decode, 1 thread, Pi | Decode, 4 threads, Pi | Peak MB (decode, Pi) | Thumb from the pixels, Pi | Display JPEG (q85), Pi | Display JPEG size | Decode, 1 thread, M3 | Decode, 4 threads, M3 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| iPhone 13 Pro Max (real), 3024x4032 | 2.5 MB | 3,077 | 1,432 | 124 | 243 | 623 | 1.8 MB | 796 | 254 |
| Panasonic (converted), 4000x3000 | 0.7 MB | 1,610 | 695 | 136 | 238 | 558 | 1.0 MB | 377 | 131 |
| Casio (converted), 3000x4000 | 1.2 MB | 2,010 | 848 | 137 | 203 | 582 | 1.5 MB | 486 | 157 |
| iPhone 13 (converted), 4032x3024 | 0.8 MB | 2,093 | 859 | 138 | 239 | 569 | 1.2 MB | 371 | 136 |
| iPhone 13 (converted), 3024x4032 | 1.3 MB | 2,347 | 1,155 | 139 | 265 | 622 | 1.7 MB | 506 | 191 |
| Nikon D600 (converted), 6016x4016 | 2.0 MB | 5,234 | 2,069 | 268 | 401 | 955 | 2.1 MB | 992 | 324 |

As an import (`thumbs`, each file decoded on one thread, the files in parallel): 0.3
photos a second on one core (p50 3.1 s, the Nikon 6.1 s) and 1.1 a second on four (3.6×);
the M3 did 1.6 and 4.8. Peak memory for the whole process, the decode, a copy for the
thumbnail and the display JPEG held at once, was 221–237 MB for 12 MP and 472 MB for
24 MP; four workers at once peaked at 266 MB in one process.

- **Slow, because libde265 is plain C on ARM.** Its only SIMD is SSE on x86 and NEON on
  32-bit ARM (`arm32/`), so neither the A72 nor the M3 gets any. The Pi is 4–5× slower
  than the M3 per core. An x86 machine would beat the M3 here.
- **None of the files has an embedded thumbnail,** the iPhone one included, so there's
  no shortcut: every HEIC is decoded whole. (libheif can decode one where it's present;
  `photo-bench heic` reports them.)
- **libheif turns the picture upright itself** from the file's `irot` and `imir`: the
  iPhone file decodes to 3024x4032, upright. Its EXIF also says orientation 6, and
  applying that as well would turn it a second time.
- **A display JPEG costs about as much space as the HEIC.** At quality 85 they were
  1.0–2.1 MB against 0.7–2.5 MB, so a HEIC photo with its JPEG takes 1.7–2.5× the
  original's space, as the plan expected.

**Building them in Buildroot.** Both are packages in Buildroot 2026.08.2
(`BR2_PACKAGE_LIBHEIF`, libheif 1.23.7; `BR2_PACKAGE_LIBDE265`, libde265 1.1.2), so
it's two lines in the defconfig. Built on their own in a separate output directory with
the image's external toolchain (gcc 15, glibc), they took 152 s with the sources
already downloaded and needed no patches. libheif needs C++ (gcc 10 or newer) and
threads; the image already has libstdc++. Buildroot's libheif build has libde265 as its
only HEVC decoder (no x265 encoder, no AOM, no dav1d), with parallel tile decoding on.
Stripped, libheif is 1.99 MB and libde265 0.34 MB. Both are LGPL-3.0+, linked
dynamically here; HEVC's patents are the open question, not the build.

### EXIF with kamadak-exif

| Container | Reads EXIF | Date taken | Offset | Make and model | GPS | Orientation | Pi, per file |
| --- | --- | --- | --- | --- | --- | --- | --- |
| JPEG (5 cameras, the Huawei) | yes | yes | iPhones only | yes | yes (Huawei) | yes | 0.04–0.22 ms |
| HEIC (iPhone, macOS-made, Huawei) | yes | yes | iPhones only | yes | yes | yes (6 on the iPhone's) | 0.05–0.10 ms |
| PNG (`eXIf` chunk, from `sips`) | yes | yes | iPhones only | yes | yes | yes | 0.03 ms |
| WebP (EXIF chunk, from `cwebp`) | yes | yes | iPhones only | yes | yes | yes | 0.08–0.92 ms |

`exif::Reader::read_from_container` found the EXIF in every one of the 24 files and read
the same 38–55 fields that were in the source. Only the iPhones write `OffsetTimeOriginal`;
the 2010–2012 cameras give a local time with no zone, so the device's zone fallback
the plan describes is needed. (These PNGs and WebPs got their EXIF from conversion tools;
how often real PNGs and WebPs carry any wasn't looked at.)

### A grid of thumbnails in the compositor

120 thumbnails in 180-px tiles, 11 columns, in a 2064x1188 window on a 3440x1440 screen
(the grid is 892 px taller than the window). The window is about half the screen, and
scrolling redraws all of it each frame. Times in ms, p50 / p99.

| | Desktop | Draw list | GPU | Frame | Max | Textures |
| --- | --- | --- | --- | --- | --- | --- |
| Pi: grey placeholders, no images | 0.9 / 1.3 | 0.9 / 1.3 | 28.0 / 37.2 | 29.7 / 39.8 | 41.8 | 0 |
| Pi: 256-px thumbnails | 1.2 / 1.6 | 1.3 / 1.7 | 30.7 / 37.2 | 33.3 / 40.3 | 40.8 | 42.8 MB |
| Pi: 180-px thumbnails | 1.4 / 1.7 | 1.4 / 1.9 | 30.7 / 36.8 | 33.9 / 40.0 | 41.7 | 21.2 MB |
| Pi: 128-px thumbnails | 1.3 / 1.5 | 1.4 / 1.7 | 30.5 / 37.3 | 33.4 / 40.2 | 43.4 | 10.7 MB |
| Pi: 30 thumbnails in 360-px tiles | 0.4 / 0.7 | 0.5 / 0.9 | 27.7 / 38.2 | 28.7 / 39.3 | 40.0 | 10.7 MB |
| M3: 256-px thumbnails | 0.2 / 0.2 | 0.2 / 0.2 | 1.1 / 2.2 | 1.5 / 2.5 | 2.8 | 42.8 MB |

Loading them, before any scrolling:

| Thumbnails | Compositor decoding all 120 (Pi) | Each | First frame on the GPU (Pi) | M3 |
| --- | --- | --- | --- | --- |
| 256 px | 1.11–1.27 s | 9–11 ms | 461–492 ms | 146 ms to decode, 67 ms first frame |
| 180 px | 0.97 s | 8 ms | 365 ms | |
| 128 px | 0.60 s | 5 ms | 261 ms | |
| none (placeholders) | | | 72 ms | |

What that shows:

- **Images cost the frame about 3 ms; the window's area costs the rest.** The grid
  scrolls at 30 fps on the Pi with grey boxes or with photos, and the thumbnails' size
  (128, 180 or 256 px) makes no difference to the frame. That's the cost of redrawing
  2.4 megapixels on the V3D every frame, the same limit `drag-bench --desktop real` hits
  (18–31 ms) and not something photos add.
- **Every image in the scroll stays in the draw list,** scrolled out of sight or not:
  120 drawn a frame, though about 66 show. So the renderer keeps every texture, and none
  is uploaded again while scrolling. In a plain `grid` 10,000 thumbnails would be 3.5 GB
  of textures, so the library has to be a virtual grid that makes only the rows near the
  window, as the plan has it. Then GPU memory is about 350 KB per thumbnail made (256 px),
  some 45 MB for a screenful and a few rows either side.
- **Decoding happens on the compositor's own thread,** in `blob_loaded`. A screenful of
  120 arriving at once stops the compositor for about 1.2 s on the Pi (0.6 s at 128 px),
  and uploading them all to the GPU in one frame takes another 0.4 s. Decoding images off
  that thread, or a few a frame, and spreading the uploads, is needed before Photos.
  (Done since: the compositor decodes on a worker and shows 2 MB of new pixels a frame;
  see the Photos stage in the plan.)

### Findings

1. **Thumbnails: as planned, 256 px at quality 80.** A 12 MP JPEG's thumbnail takes
   140–470 ms on one A72 core (the 24 MP Nikon 340 ms), almost all of it the 1/8 decode;
   shrinking takes 10–25 ms, turning 1 ms, encoding 3–8 ms. They come out at 13–19 KB,
   under 1% of the photo. An import makes 4.9 a second on one core and 13.9 on four
   (2.8×), in 28–42 MB, so 10,000 JPEGs take about 34 minutes on one core or 12 on four.
   Smaller thumbnails wouldn't make the grid scroll faster (finding 4); they'd halve its
   GPU memory and decode time, which 256 px can afford.
2. **Decoding at 1/8 is 2.5–4.3× cheaper than whole, except where it isn't.** It skips most
   of the inverse DCT but still Huffman-decodes every byte: the iPhone files took 23–30%
   of a whole decode, the Panasonic and Nikon 30–40%, and the Casio (baseline 4:2:2, no
   restart markers) 69% on the Pi, against 46% on the M3. Not looked into.
3. **HEIC: go, in the background.** It builds in Buildroot as two existing packages, in
   under three minutes, with no patches, and adds 2.3 MB. It's slow: 1.6–3.1 s for a
   12 MP photo on one A72 core, 0.7–1.4 s with four tile threads, 5.2 s for 24 MP, plus
   0.2 s for the thumbnail and 0.6 s for the display JPEG. Thumbnails alone came at 0.3
   photos a second on one core and 1.1 on four; with the display JPEG, about 0.9 on four,
   so 1,000 iPhone photos take about 18 minutes on four cores and 10,000 about 3 hours. Fine as a background import with progress; too slow to do
   while someone waits. The decode peaks at 125–140 MB for 12 MP and 270 MB for 24 MP,
   so `import-reader` needs a memory cap of about 384 MB per HEIC worker, and no more than
   two HEIC workers on a 2 GB board alongside the desktop. Take the orientation from
   libheif (it applies `irot` and `imir`), never from a HEIC's EXIF.
4. **The grid scrolls at 30 fps, and that's the compositor, not the photos.** 120
   thumbnails cost 3 ms of a 33 ms frame at 3440x1440. Scrolling redraws the whole
   window; shifting what's already drawn and drawing only the strip that comes into view
   (with buffered windows, say) would be the fix, and would help every scrolling list.
   Separately, image decoding and uploads must leave the compositor's main thread before
   Photos, or opening a library freezes the desktop for over a second.
5. **EXIF: kamadak-exif reads all four.** Date, offset, camera, GPS and orientation came
   out of JPEG, HEIC, PNG and WebP alike, in under 1 ms on the Pi. Older cameras write no
   offset.

Not measured: an x86 machine; a 1.8 GHz Pi; HEICs from newer iPhones (48 MP, 10-bit or
HDR gain maps); progressive JPEGs; real PNGs and WebPs with EXIF from cameras or phones;
and scrolling on the KMS backend itself rather than offscreen.

## Spike K: offsite backup, sync and collaboration

A design spike: no binary yet. The work is planned as epic
[moxonhq/moxon-os#142](https://github.com/moxonhq/moxon-os/issues/142), each step a sub-issue.

**Questions.**

1. What's next for the database and storage?
2. How do we back up to a server of our own, incrementally?
3. What would sync like iCloud Drive (documents and photos) take?
4. What would real-time collaborative editing between desktops and the web take?

### What's already in place

The database was built so this would be possible:

- **Blobs are named by SHA-256** (`crates/db/src/blobs.rs`): deduplicated and
  incremental by construction.
- **Snapshots store each distinct SQLite page once** (`crates/db/src/pages.rs`, since
  removed for restore points): a day's snapshot costs the few percent of pages that
  changed, not another copy.
- **Every document is a Loro CRDT** (`crates/db/src/lib.rs`): concurrent edits merge on
  their own. The feature list's "sync designed in via CRDTs" holds up.
- **USB backup and restore** (`crates/backupd`), **history compaction and blob
  sweeping** (`crates/db/src/retention.rs`) and the daily trim and vacuum work today,
  though the plan's M3 and M8 checkboxes aren't ticked.
- **Bound text fields are already collaborative text** (`splice`, `docs/api.md`).

### 1. What's next for the database and storage

From the plan and the backlog: encrypted backups with a recovery code, a recovery boot,
A/B system updates ("Later: encryption, recovery and system updates"); the history
viewer and database shell (M14); a size cap for mail (M10); email HTML stored twice
(about 579 MB, in `doc_json` and in Loro); and sync across devices (feature list,
Phase 3), which M9's "several cursors" waits on. Nothing leaves the device today: M8
backs up to USB drives only.

### 2. Offsite backup to our own server

**Our own small Rust service, `backup-server`, deployed with pm2** (an ecosystem file in
the repo). It stores encrypted objects it never reads.

- **Device side, an offsite target in `backupd`:** take a page snapshot, upload the
  pages and blobs the server doesn't hold, then the snapshot's page list. (Built
  per document instead, #144: pages can't leave mail out, since every table mixes
  every type. See `docs/offsite-backup.md`.) Pages are
  ~4 KB, so they go into ~8–16 MB pack files with an index, as restic does. Uploads run
  when the network is idle, throttled and resumable; mail, which Gmail still holds and
  which is most of the 1.2 GB Pi database, can be left out.
- **Encrypted on the device, always:** XChaCha20-Poly1305, with keys derived (Argon2id)
  from a recovery code that survives a dead SD card. Not AES: **the Pi 4's Cortex-A72
  (BCM2711) lacks the ARMv8 crypto extensions**, so AES is slow there. Objects are named
  by a keyed hash (an HMAC of the content hash), so the server can't confirm a device
  holds a known file, while deduplication still works.
- **Append-only device credentials:** a device can add backups but never delete them, so
  a compromised device can't destroy old ones. Pruning (daily for a month, then weekly
  for a year) takes an admin credential.
- **Restore** needs only the server address and the recovery code, onto a freshly flashed
  card, and gives the planned recovery boot a source that isn't a USB drive.

| Option considered | For | Against |
| --- | --- | --- |
| **Our own Rust server under pm2 (chosen)** | One binary; append-only enforced by design; uses the page store's knowledge of changed pages | Code to maintain |
| S3-compatible storage (MinIO, Garage, B2, R2) | No server code | Append-only needs per-key policies; another stack to run |
| restic and `rest-server` | Mature, `--append-only` | An external Go binary; re-reads the whole database file each run to find changes (~30 s or more on an SD card); AES, slow on the Pi 4 |

**External dependencies to settle first:** the server's hostname and TLS certificate,
its storage directory and disk space, pm2 on the server, and where the recovery code is
kept.

### 3. Sync between the user's devices

**Sync isn't backup:** it spreads a deletion or a corrupted document to every device
within seconds. Offsite backup comes first and stays separate.

Loro exports just the updates another replica lacks, given its version vector, and
merging is automatic, so sync is: per document, exchange updates, plus missing blobs.
UUIDv7 ids are unique without coordination; live queries already fire on remote
changes; unknown fields are allowed, so devices on different versions can sync. What a
CRDT doesn't decide:

- **What syncs:** a per-type rule in `schemas/` (`user`, `device`, `none`). Notes, text,
  photos, contacts and playlists sync; display settings, `MailAccount` and mail don't
  (mail is fetched from Gmail on each device); secrets never do.
- **Rules that span documents** ("only one of X", order kept in another document) need a
  repair rule per type; **deletes** meeting edits need a per-type choice; **links** must
  tolerate targets that haven't arrived.
- **History:** a device offline longer than the server keeps updates gets a snapshot.
- **Photos fetched on demand,** as iCloud's "optimize storage" does: a blob state "known
  but not here", readers that handle "fetching", and eviction under an SD-card budget.
- **End-to-end encryption:** the server holds encrypted per-document update logs and
  blobs and never runs Loro; devices compact. Enrolling a device pairs it from an
  existing one; the recovery code covers losing all of them.

A new system service, `syncd`, with the `network` grant, does the work. The server is the
same Rust service as backup, so there's one thing to deploy and watch.

### 4. Real-time collaboration, desktops and the web

The same CRDT and server, plus:

- **Latency:** a WebSocket room per open document, updates within ~50–100 ms.
- **Presence:** cursors, selections, who's viewing; sent, never stored (Loro's ephemeral
  store). Other people's carets in the compositor's TextArea, kept in place by Loro's
  stable cursors.
- **Undo only my changes** (Loro's undo manager), not whole change sets.
- **Remote updates batched** about every 50 ms on the Pi: each update to a big document
  rewrites its `doc_json` and search index.
- **Other people:** identities, invitations, owner/editor/viewer, and a key per shared
  document wrapped for each member and rotated on removal. Collaborators' updates are
  untrusted input to dbd: size and rate limits, and schema checks on the client.
- **The web:** Loro's JavaScript package (`loro-crdt`) with its CodeMirror or ProseMirror
  bindings; decryption in the browser with WebCrypto; an editor per document type,
  starting with text and notes.

### Loro or Automerge

**Keep Loro.** Automerge 3 is mature and cut memory sharply
([Automerge 3.0](https://automerge.org/blog/automerge-3/)), and automerge-repo has a
sync server. But its end-to-end encryption, Keyhive with the Beelay and Subduction sync
protocols, is still alpha ([Keyhive API guide](https://automerge.org/docs/keyhive/ark-api-guide/)),
and switching would mean migrating every stored document and the history and undo code
(`crates/db/src/history.rs`), which is built on Loro versions. Loro now has its own sync
protocol ([loro-dev/protocol](https://github.com/loro-dev/protocol),
[announcement](https://loro.dev/blog/loro-protocol)): rooms over one WebSocket, an
end-to-end encryption layer in which the server never decrypts, and a Rust server
skeleton (0.1, November 2025). Its Rust licence is reported as both AGPL and MIT, so it
must be checked before the server reuses any of it. Automerge-repo's storage and sync
design and Keyhive's group-key model are worth borrowing ideas from. Sub-issue #155
measures both on the Pi 4 and records the decision.

### Order

1. **Offsite backup:** the server (#143), encryption (#145), the backupd target (#144),
   restore (#146), retention and checks (#147); optionally storing email HTML once
   (#148), which shrinks every backup.
2. **Sync between the user's devices:** the CRDT decision (#155), sync rules (#149),
   `syncd` (#150), photos on demand (#151).
3. **Collaboration:** real-time rooms and presence (#152), sharing with others (#153),
   the web client (#154).

## Spike L: H.264 hardware decode onto an overlay plane

`decode-probe FILE.h264 [--fps N] [--repeat N] [--format nv12|yu12] [--drm-buffers] [--window WxH] [--null] [--dump FILE.yuv] [--card PATH] [--mode WxH]`,
and `decode-probe --list` for the decoder's formats and the display's planes. Branch
`spike/h264-decode`, issue moxonhq/moxon-os#221 (the first step of #168, for the Jellyfin client #220).

**Question.** Can the Pi 4's H.264 decoder (`bcm2835-codec-decode`, a stateful V4L2
memory-to-memory device, `/dev/video10`) decode 1080p into dma-bufs that a vc4 overlay
plane shows as they are, at the clip's frame rate, with no copy?

**Answer, from a Pi 4: yes.** Every 1080p30, 1080p24 and 720p60 clip tried played at its
own rate, frames going straight from the decoder to an overlay plane, for about 1 ms of
CPU a frame. Both ways of sharing the memory work. The decoded pixels match ffmpeg's
decode of the same frame (PSNR 95 dB, which is rounding in the RGB conversion used to
compare them).

**Pipeline** ([decoder.rs](https://github.com/moxonhq/moxon-os/blob/main/spikes/decode-probe/src/decoder.rs),
[run.rs](https://github.com/moxonhq/moxon-os/blob/main/spikes/decode-probe/src/run.rs)):

```text
file.h264 --(split into access units on the CPU, annexb.rs)--> decoder OUTPUT queue (MMAP, 8 x 2 MB)
                                                                  | the VPU decodes
                                                                  v
                     decoder CAPTURE queue: NV12 or YU12, 1920x1088 coded, pitch 1920
                                                                  | one dma-buf per frame
                                                                  v
                     KMS framebuffer (AddFB2, two or three planes in the one buffer)
                                                                  | SETPLANE, scaled by the HVS
                                                                  v
                     vc4 overlay plane over a plain primary plane
```

- **Access units.** The file is split on the CPU into one coded picture per input
  buffer (H.264 7.4.1.2.3: delimiters, SEI, SPS, PPS and first slices start one), so a
  buffer's timestamp names a frame. The split matches ffprobe's frame count on every
  clip, B-frames and four slices a picture included.
- **Memory, either way.** By default the codec allocates the frames (MMAP), exports each
  (`VIDIOC_EXPBUF`) and DRM imports it (`PRIME_FD_TO_HANDLE`). With `--drm-buffers` DRM
  allocates dumb buffers and the decoder writes into them (`V4L2_MEMORY_DMABUF`). Both
  give the same numbers. DRM's dumb-buffer pitch for 8-bit rows matched the decoder's
  (1920), so frames aren't sheared.
- **Pacing.** Frames come out in display order and are shown one per frame period.
  Legacy SETPLANE on vc4 returns once the frame is latched at vblank, so when it returns
  the frame before is off screen and its buffer goes back to the decoder.
- **Buffers.** The decoder asks for 1 CAPTURE buffer at least (it keeps reference frames
  inside the VPU); the probe uses 5: one on screen, one being latched, the rest ahead.

**Results on a Pi 4** (the board, kernel and display of Spike I: 6.12.47-v8, a 3440x1440
monitor at 60 Hz). Session stopped, video scaled to 2560x1440 (pillarboxed). Clips made
with x264 from ffmpeg's `testsrc2`, 20 s each.

| Clip | Memory | Shown | Dropped | Late on plane, p99 | CPU a frame |
| --- | --- | --- | --- | --- | --- |
| 1080p30 High, B-frames, 8 Mbit/s, NV12 | codec's | 597 of 600 | 3 (while writing a 3 MB dump to the SD card) | 0 ms | 1.11 ms |
| the same | DRM's (`--drm-buffers`) | 600 of 600 | 0 | 0 ms | 1.06 ms |
| the same in YU12 | codec's | 600 of 600 | 0 | 0 ms | 1.05 ms |
| 1080p24 Main, 4 slices a picture, 6 Mbit/s | codec's | 480 of 480 | 0 | 0 ms | 1.17 ms |
| 720p60 High, 5 Mbit/s | codec's | 1200 of 1200 | 0 | 10.5 ms | 0.73 ms |

- **Decoding alone** (`--null`): 1080p30 High at **51.6 frames a second** with the
  session stopped and **54.8 with the desktop running** (the decoder is the VPU's, so the
  desktop barely touches it): 1.7–1.8x real time. 0.4 ms of CPU a frame.
- **Startup**: the first frame is out 63–67 ms after the first access unit goes in at
  1080p, 33 ms at 720p. That is what a player's start and seek wait on.
- **"Access unit to frame" is not decode time.** It reads 1.4–3.4 s because the VPU
  takes in about 80 access units ahead of its output, whatever V4L2 has queued. A player
  can't measure decode time from it and shouldn't need to.
- **CPU** is mostly system time, in the V4L2 and DRM ioctls; the wait in SETPLANE is
  sleep, not CPU.
- **720p60** reaches the plane up to 10.5 ms late: at 60 fps on a 60 Hz display every
  frame needs its own vblank, and a blocking SETPLANE can't be issued ahead of it. None
  was dropped. Atomic commits with the plane, non-blocking with a flip event, would fix
  this; the compositor already flips that way.

**What broke, and the fixes:**

1. **No source change, ever.** Given the stream's size on its coded side (1920x1080 for
   a 1080p clip), `bcm2835-codec` copies it to the raw side and then raises
   `V4L2_EVENT_SOURCE_CHANGE` only if the stream turns out different, which the
   kernel's decoder interface doesn't allow; its source says so on purpose. The decoder
   took 84 access units and stopped. With 0x0 ("unknown") on the coded side the raw side
   stays at the driver's 32x32 default and every real stream raises the event.
2. **`VIDIOC_DQBUF: Broken pipe`** once the decoder had drained: after the buffer
   flagged LAST, further dequeues fail with EPIPE. The decoder now stops asking.

**Changes outside the spike:**

- `v4l2.rs` gains what a decoder needs: `G_FMT`, `G_CTRL`, `SUBSCRIBE_EVENT`, `DQEVENT`,
  `G_SELECTION`, `DECODER_CMD`, writable MMAP buffers, and the LAST flag. The tests
  check the new ioctl numbers, layouts and constants against `<linux/videodev2.h>`
  (printed in the aarch64 build VM).
- `Display::card` hands out the DRM device and CRTC, for planes a probe drives itself.
- `decode-probe` ships beside `share-probe` (Buildroot package, `tools/lint-device`,
  `tools/deploy-one decode-probe HOST`).

**What it found for #168 and #220:**

- **CMA is the scarce thing.** With the desktop running, 38 MB of the 512 MB CMA was
  free, and five 1080p frames (3.1 MB each) plus the decoder's own left 7 MB. Once,
  during `--list`, it read 0 MB free. A player in the session needs its frame budget
  checked against CMA, or more CMA (`cma=` on the kernel command line).
- **The planes take the decoder's output as is**: 16 overlay planes, each reading NV12
  and YU12, with `COLOR_ENCODING` (BT.601, 709, 2020) and `COLOR_RANGE` (limited, full)
  properties. They default to BT.709 limited range, the usual for HD video; a stream whose VUI
  says otherwise (BT.601 for SD, full range) needs them set.
- **Still to check by eye**: colours and placement on the monitor. A screenshot
  drawn offscreen can't see an overlay plane; `osctl screenshot` on the Pi now reads the
  picture back through the writeback connector, planes and all (#171).
- **Not measured**: the desktop drawing on the primary plane while video plays (the
  probe's primary plane is still), audio, containers, HEVC (`rpivid`, #169).

**To run on the Pi** (stop the session first for anything but `--list` and `--null`):

```sh
decode-probe --list                                  # decoder formats, overlay planes
decode-probe clip.h264 --null                        # the decoder alone
decode-probe clip.h264                               # on an overlay plane, full screen
decode-probe clip.h264 --drm-buffers                 # DRM's memory instead of the codec's
decode-probe clip.h264 --window 1280x720 --fps 24    # in a window-sized rectangle
decode-probe clip.h264 --dump f.yuv                  # the 30th frame, raw, then on the Mac:
ffmpeg -f rawvideo -pix_fmt nv12 -s 1920x1088 -i f.yuv -vf crop=1920:1080:0:0 f.png
```

### The HEVC decoder's frames (#487)

`decode-probe --hevc-formats [--null]`
([hevc.rs](https://github.com/moxonhq/moxon-os/blob/main/spikes/decode-probe/src/hevc.rs)).

**Question.** H.265 has a decoder of its own on the Pi 4 (`rpi-hevc-dec`, `/dev/video19`),
which writes only column-tiled frames. Do the display and the GPU take them, 10-bit too?

**Correction (2026-12-23, #1312): 4K wasn't shown to work on a plane.** With a 4K film
shrunk into a window, the whole monitor went black while the sound played. Three things
hid it here: nobody watched the monitor, the screen was read back through the display's
writeback, which has no monitor to keep up with, and the "underruns" came from the
kernel's `hvs_underrun`, which this kernel never adds to. So the plane results below say
only that the driver took the frames and the colours are right. The compositor now
estimates the load first (`plane_load.rs`) and draws on the GPU what's too much.

**Answer: the display's driver takes them all on its planes, though 4K is too much for
the display to shrink; the GPU can draw them, but 10-bit full screen is too slow.** The probe has the decoder allocate its own buffers, paints colour bars in
them, flips between 8 of them on an overlay plane 180 times, reads the screen back to
check the colours, and times the GPU drawing one. Nothing is decoded yet.

On the Pi (kernel 6.18.65, 2560x1440 of a 60 Hz display; a window is 1100x619):

| Frames | Buffer | Plane, flips (not what the monitor showed) | GPU, window | GPU, full screen | GPU import |
| --- | --- | --- | --- | --- | --- |
| 1080p 8-bit | 3.1 MB | 60 a second | 3.5 ms | 14.8 ms | 2.3 to 4.3 ms |
| 1080p 10-bit | 4.2 MB | 60 a second | 10.6 ms | 50.2 ms | 2.7 to 2.8 ms |
| 4K 8-bit | 12.4 MB | 60 a second | 4.2 ms | 15.7 ms | 4.1 to 8.1 ms |
| 4K 10-bit | 16.6 MB | 60 a second | 12.0 ms | 51.7 ms | 5.3 to 9.9 ms |

GPU times are medians; the 99th percentile is within 1 ms. Bars came back at most 2 of
255 off on the plane and 1 on the GPU.

**The format.** A column is 128 bytes wide and holds its luma rows, then its chroma rows
(`NC12`). 10-bit (`NC30`) packs three samples in each 32-bit word, so a column is 96 pixels.
The driver's `bytesperline` is a column's rows, not a pitch.

- **Display:** `NV12` and `P030` framebuffers with the modifier
  `DRM_FORMAT_MOD_BROADCOM_SAND128_COL_HEIGHT(rows)`. The `drm` crate doesn't know `P030`,
  so the probe calls `ADDFB2` itself.
- **GPU:** Mesa's Vulkan driver has no such modifier. Each column is imported as an ordinary
  linear texture (luma and chroma apart) and drawn as a strip. 10-bit filters by hand
  in the shader, which is what makes it slow.

**What it means for the player:**

- Video on its plane is cheapest where the display keeps up with it: 1080p, unless
  it's made very small, but not 4K in a window (#1312). Drawn (Night Shift, colour
  correction), 10-bit needs a smaller target scaled up, or a faster shader.
- 8 buffers of 4K 10-bit take 133 MB of CMA. With the desktop up about 180 to 230 MB of
  the 512 is free.
- HDR isn't covered: the planes know BT.2020's matrix but not its brightness curve.

**Decoding.** `decode-probe FILE.h265 [--null] [--crc FILE]`
([hevc_play.rs](https://github.com/moxonhq/moxon-os/blob/main/spikes/decode-probe/src/hevc_play.rs))
plays through `v4l2::hevc_decoder`. On the Pi, decoding only, with the desktop up:

| Clip | Pictures a second | CPU a picture |
| --- | --- | --- |
| 1080p 8-bit | 283 | 0.41 ms |
| 1080p 10-bit | 243 | 0.45 ms |
| 4K 8-bit | 73 | 0.89 ms |
| 4K 10-bit | 62 | 1.24 ms |

Three small clips (B-frame pyramid, 10-bit with slices, temporal layers) match ffmpeg's
decoder in every pixel. The large clips' pixels haven't been compared.

**A hang.** An earlier version closed each media request once it was queued, and the whole
Pi hung in its third clip. The likely cause, from the driver's source: its interrupt
handler then frees the request, which waits for a mutex that the thread queueing the next
picture may hold. No kernel log survived to prove it. `v4l2` now keeps its requests and
reuses them, and the same clip ran 51 times without trouble. Use
`decode-probe --guard COMMAND…` for anything that may hang: it has the hardware watchdog
reboot the Pi.

**On screen.** (Measured by logs and screenshots; nobody watched the monitor, and 4K on
its plane turns it black in a window, #1312.) Videos, playing 24 pictures a second in its window, as a share of one core
over 8 to 10 s, one run each. On its plane the decoder's picture goes straight to the
display; with Night Shift on, the GPU draws it.

| Clip | On its plane: videod | compositor | Night Shift: videod | compositor |
| --- | --- | --- | --- | --- |
| 1080p H.264 | 7% | 22% | 5% | 30% |
| 1080p H.265 | 14% | 12% | 12% | 29% |
| 1080p H.265 10-bit | 17% | 12% | 13% | 32% |
| 4K H.265 | 26% | 17% | 20% | 36% |
| 4K H.265 10-bit | 38% | 22% | 29% | 47% |

videod skipped no pictures in any of these. Maximized on the 3440x1440 display, video on
its plane flips as often (4K there hasn't been watched), but with Night Shift the compositor draws only 11 to 12 frames a
second, 8-bit or 10-bit, so about half the pictures aren't seen. (videod doesn't count
those: it had sent them.) H.264 is drawn as slowly, and falls seconds behind its sound as
well, since it has fewer buffers (#1228).

A seek lands in about 30 ms at 1080p and 100 ms at 4K.

With another window over half the video or all of it, 1080p and 4K 10-bit keep time with
the sound, none skipped by videod. At half covered the compositor drew 20 frames a second
at 1080p and 15 at 4K 10-bit, so some of the 24 pictures weren't seen. A 1080p and a 4K
video decoded at once each gave 24 pictures a second (to a test client, not on screen).
Posters work, and videod stopped by session while playing comes back with nothing logged
by the kernel.

The first 60 pictures of the 1080p and 4K clips, 8-bit and 10-bit, match ffmpeg's exactly.

**What the display keeps up with (#1312).** An estimate from vc4's own rules, not a
measurement (`crates/compositor/src/plane_load.rs`). The display reads the whole picture
for every refresh, so one shrunk to a third of its height costs three lines for each on
screen. On the 3440x1440 display, over the desktop's two planes, of a clock of 314 MHz
(a plane comes on below 90% of it, and stays up to all of it):

| Video | 491 rows high | 720 | 1080 | as tall as the screen |
| --- | --- | --- | --- | --- |
| 1920x1080 | 232 MHz | 203 | 194 | 228 |
| 3840x1714 | 538: too much | 396: too much | 319: too much | 299: only if it's on already |
| 3840x2160 | 654: too much | 475: too much | 347: too much | 313: only if it's on already |

314 MHz is what the driver asks the firmware for at least; the clock can go up to 500 or
more, but nothing asks it to for this. So 4K near full height may work in fact.
`compositor --plane-limit MHZ` moves the limit to find out, with someone watching.

**The background gives up its plane where that's enough.** Taking it off saves about 46
MHz. A 3840x1714 film in a maximized window needs about 303 MHz over the desktop's two
planes and 257 over one, so while it plays the frame draws the background, and one commit
swaps the two (`plane_load::room`). On the Pi (2026-12-25) such a film played maximized on
its plane, smooth to the eye, the monitor never black. In a small window 4K is still too
much.

**In full screen the film goes alone** (#1403). Where all else on the screen is black, no
plane of the desktop's is shown at all, about 208 MHz for that film at the screen's full
height. From the driver's source (6.18), vc4 needs no primary plane: its atomic check
asks for none, and on the Pi 4 it always has the controller fill what no plane covers
with the background colour, black (`vc4_hvs_atomic_flush`). The compositor makes a test
commit before it relies on that. On the Pi (2026-12-25, 3440x1440) it did: with only the
video's plane and the pointer's on, the GPU drew nothing and the film was smooth to the
eye. While the controls showed the GPU drew it, at 15 of its 24 pictures a second.

**So the controls go over it, on the frame's plane.** With only black round a film, a
frame is cleared to transparent and has nothing but what's drawn over the film, and its
plane goes over the video's, cropped to that area (`overlay::take_under`). No other buffer
is needed, and a commit goes between that and the film alone. In vc4 an overlay's place in
the stack can be set, and it may be any part of the screen at 1:1 (`vc4_plane_mode_set`),
with black under what's transparent. The clock is counted for the lines that cross
everything, so controls as wide as the screen need as much of it as a whole frame, 254
MHz with that film, and a narrow note less; what the crop saves is reading the rest of
the frame 60 times a second. It's one rectangle: a note further down makes it taller. A
test commit says whether the driver takes each area; if not, the GPU draws the film as
before. On the Pi (2026-12-25, the same screen and film) it took them all: nine times in
75 seconds the controls came up with the film still on its plane, no commit was refused,
and the film was smooth to the eye. A rough sample, mostly with the controls up, counted
at least 20 pictures a second.

What's too much is drawn on the GPU, which showed 15 of a 4K 10-bit film's 24 pictures a
second in a window, and later 14 maximized and 23 to 24 in a window. Cheaper ways looked
at, none built:

- **The GPU shrinks each picture once, into a buffer the plane shows.** The probe's times
  (12 ms to draw, 5 to 10 to import) would leave room for 24 a second, if redrawing the
  desktop's frame around the video is what costs the rest. That needs timing on the Pi.
- **The ISP shrinks it.** Its driver reads the decoder's 8-bit columns but not 10-bit ones.
- **Skipping every other line** by doubling the pitch can't be done with columns.

**A kernel warning.** Closing a 4K video logged this, once for each picture still queued
with the decoder:

    WARNING: CPU: 1 PID: 4219 at drivers/media/mc/mc-request.c:470 media_request_object_unbind+0x12c/0x1b0 [mc]
     v4l2_ctrl_handler_free_request / v4l2_ctrl_handler_free / hevc_d_release / v4l2_release

From the source: the driver marks each request as one it will complete itself
(`media_request_mark_manual_completion`), but when a stream stops with pictures queued,
`hevc_d_queue_cleanup` completes what's in the request and never the request. It stays
"queued" with nothing left in it, which is what line 470 warns of. By then the hardware is
idle, and nothing is written that shouldn't be. Each such request is leaked: a few hundred
bytes, until a restart. It isn't the path that hung the Pi, which needs a request freed
from the interrupt handler.

`v4l2` now has the decoder finish what it has (three pictures at most) before it stops, on
closing, seeking and errors, and videod closes its videos on SIGTERM. That got rid of the
warning in 11 closes out of 12. The last came just after a screenshot, which stops the
compositor for more than a second. Most likely it held every spare buffer by then, so the
decoder had nowhere to write and couldn't finish: a test reproduces that, though the log
doesn't prove it's what happened. Closing now reuses the pictures the compositor holds but
will never show, and a seek waits for it to give them back. On the Pi since, 10 closes in a
row logged nothing: six just after or during a screenshot, four of a video just opened or
paused. (That compositor no longer stood still for as long: see #1225.)

A videod killed outright (SIGKILL, a crash) can still cause it: only a fix in the driver
would help. Raspberry Pi's `rpi-6.18.y` branch has one (its `hevc_d_queue_cleanup` completes
the request too); `stable_20261127`, which the image uses, doesn't.

## Spike M: small language models on the Pi 4, for the PDF indexer

`tools/build-llama-bench` (llama.cpp's `llama-bench`, cross-built with the image's
toolchain at b8117, the version Buildroot's own `llama-cpp` package pins) and
`tools/pi-model-bench HOST [--threads "4 2"] [--model NAME]`. Branch
`claude/pi-model-bench`, for [the PDF indexer plan](pdf-indexer-plan.md), milestone 1.

**Question.** How much memory does a normal IdealOS session leave free on the Pi 4
(2 GB), and how big and how fast are the summarizer candidates there?

**Answer, from the Pi 4: Qwen3-0.6B fits and is usable; Qwen2.5-1.5B does not leave
enough.** A session with the desktop, Servo's `browser-host`, dbd, maild and audiod
running leaves about **1.4 GB available, with no swap**. Qwen3-0.6B at Q8_0 peaks at
820 MB, so one summary chunk (about 1,000 tokens read, 100 written) takes about
2.3 minutes. The 1.5B is half as fast and would leave almost nothing for the rest of
the system.

Each model ran in `llama-bench`: a 1,000-token prompt (`pp1000`, one summary chunk)
and 100 tokens written (`tg100`, about one chunk's summary), two repetitions. Peak
memory is the process's `VmHWM`, sampled every 0.2 s.

| Model | Threads | Peak RSS | Reading (pp1000) | Writing (tg100) | Least MemAvailable while running |
| --- | ---: | ---: | ---: | ---: | ---: |
| Qwen3-0.6B Q8_0 (604 MiB) | 4 | 820 MB | 9.1 tokens/s | 3.6 tokens/s | 557 MB |
| Qwen3-0.6B Q8_0 | 2 | 822 MB | 5.9 tokens/s | 4.0 tokens/s | 557 MB |
| Qwen3-0.6B Q4_K_M (373 MiB) | 4 | 590 MB | 7.2 tokens/s | 5.0 tokens/s | 788 MB |
| Qwen3-0.6B Q4_K_M | 2 | 590 MB | 5.2 tokens/s | 4.2 tokens/s | 440 MB |
| Qwen2.5-1.5B Q4_K_M (1.04 GiB) | 4 | not yet measured | 4.2 tokens/s | 2.6 tokens/s | not yet measured |

**The Pi throttles.** It has no heatsink or fan. The CPU reached 80–82 °C and its clock
fell from 1.5 GHz to 900–1,000 MHz during the runs, so these are throttled numbers: the
floor, not the ceiling. That is also why four threads read faster but don't write
faster than two.

What it means for the indexer:

1. **Qwen3-0.6B at Q8_0.** Reading the document is most of each job, and Q8_0 reads
   faster than Q4_K_M; Q8_0 also loses less quality. At 2.3 minutes a chunk, a
   30-chunk manual takes about 70 minutes, an invoice (about 1,500 tokens read)
   about 3 minutes, and classifying (about 400 tokens) about 45 seconds. That is
   within the plan's budget of hours for new files.
2. **Two threads by default.** Writing is as fast on two as on four, two heat the Pi
   less, and they leave two cores to the compositor and apps (speechd chose two for
   the same reason). Four threads are for the one-time backlog, while the Pi is idle.
3. **One model at a time is required, not just preferred.** With no swap, two loaded
   models, or the 1.5B with a few web pages open, would end in the OOM killer.
4. **A heatsink case** would likely speed all of this by a third or more.

## Spike N: one small LLM for sorting mail, summaries and SQL

`LLAMA=v1.2.0 tools/build-llama-bench --task-tools` and `tools/pi-llm-bench HOST
[--no-mmap] MODEL.gguf...`. Branch `claude/pi-llm-spike`. Quality was scored on the Mac
(same GGUF files, same prompts, greedy decoding) with a harness kept outside the repo
because its test sets are Josh's own mail and contacts (`~/projects/llm-spike` on
Josh's Mac: `scripts/prep.ts`, `scripts/eval.ts`, `data/`, `results/`).

**Question.** Is there a model small enough for the Pi 4 (2 GB, ~1.25 GB free with
the desktop running, no swap, no fan) that is good enough to sort email, summarize a
document and turn a question into SQL? Which one, and how would it fit IdealOS?

**Answer: nothing off the shelf is both good enough and small enough, so make our
own: fine-tune Qwen3.5-0.8B on these three tasks.** Qwen3.5-2B is the only model
tested that is good enough at all three (in its IQ4_NL build: 85% of mail sorted the
way a careful reader does, where Gmail's own categories agree 80%; right SQL for
61–67% of questions; mostly faithful summaries, 3.75 of 5). But it doesn't fit the
2 GB Pi: loaded into memory it ran the Pi down to 113 MB free before the guard
stopped it, and it only runs with part of it mapped from the SD card (reads
about 5 tokens/s, writes 2), which risks thrashing the card as soon as anything
else wants memory. Qwen3.5-0.8B (Apache-2.0) fits (~0.95 GB at its peak, fully in
memory), reads 23 tokens/s and writes 4.3, so it sorts an email in about 18 s and summarizes a
chunk in about a minute; untuned it sorts only 62% right and writes SQL 50% right. A
fine-tune with labels from a large teacher model, which the PDF indexer plan already
proposes for summaries, is the way to get 2B quality at 0.8B cost.

### The candidates

Newest small open-weight models as of December 2026 that llama.cpp runs, all
Apache-2.0 or similar unless noted. Gemma 4 E2B (3.4 GB as a GGUF) and anything at
3B and up don't fit.

| Model | Released | Params | Notes |
| --- | --- | ---: | --- |
| Qwen3-0.6B | 2025-04 | 0.6B | Spike M's pick, the baseline |
| Qwen3.5-0.8B | 2026-03 | 0.8B | hybrid Gated DeltaNet attention |
| Qwen3.5-2B | 2026-03 | 1.9B | same family |
| LFM2.5-1.2B-Instruct | 2026 | 1.2B | Liquid AI, built for CPUs; LFM Open License (has a revenue limit) |
| LFM3-1.7B | 2026-10 | 1.7B | Liquid AI's newest; same licence |
| MiniCPM5-1B | 2026-05 | 1.1B | OpenBMB |
| Gemma 3 1B | 2025-03 | 1B | Gemma licence |

### Test sets

- **Email:** 150 messages from the Mac's copy of the mail database, 30 from each of
  Gmail's five categories, cleaned (links replaced, entities decoded) and cut to
  1,500 characters, then hand-labelled with written rules (`personal`: a person
  writing to me or a few people; `social`: LinkedIn, Facebook, Nextdoor, Meetup;
  `promotions`: marketing and newsletters; `updates`: notices about my own accounts,
  orders, bills, job alerts, build failures; `forums`: lists, boards, GitHub threads).
  Gmail's own label agrees with the hand label on 120 of 150. The model's answer is
  forced to one of the five words by a grammar.
- **Summaries:** 12 texts of 1,900–4,000 characters (about one summary chunk): 8
  emails (a forwarded event notice, a long personal thread, an invoice thread, two
  newsletters, a team message, a board thread, a user-group invite) and 4 of this
  repo's docs. Asked for 2–4 sentences, at most 80 words, then each summary was graded
  1–5 by one reader for faithfulness, the main point and length.
- **SQL:** 36 questions over a SQLite database built from the same data (`emails`
  28,641 rows, `contacts` 621, `tracks` 101; dates as local-time text) — counts,
  filters, dates relative to "today", group-bys, top-N, two joins. Scored by running
  the model's SQL and the hand-written answer and comparing rows (any order; extra
  columns allowed).

### Quality (Mac, same GGUF files)

Prompts with worked examples ("few-shot": 10 synthetic emails, 4 SQL examples), which
helped or held every model but two (LFM2.5 and Gemma 3). Plain-prompt scores are in brackets.

| Model (quantization) | Email (of 150) | SQL (of 36) | Summaries (1–5) | Summary length |
| --- | ---: | ---: | ---: | ---: |
| Qwen3-0.6B (Q8_0) | 59 (36) | 19 (19) | 3.0 | 31 words |
| Qwen3.5-0.8B (Q8_0) | 90 (79) | 18 (19) | 3.1 | 56 |
| Qwen3.5-0.8B (Q4_0) | 93 (93) | 13 (15) | 2.7 | 56 |
| LFM2.5-1.2B (Q4_K_M) | 51 (55) | 17 (19) | 3.25 | 46 |
| MiniCPM5-1B (Q4_K_M) | — (28) | — (16) | 2.1 | 64 |
| Gemma 3 1B (Q4_K_M) | 43 (51) | 11 (14) | 2.9 | 48 |
| LFM3-1.7B (Q4_K_M) | 88 (69) | 22 (21) | 3.7 | 94, often over the limit |
| LFM3-1.7B (QAD Q4_0) | 101 | 23 | — | — |
| **Qwen3.5-2B (Q4_K_M)** | **132** (122) | **23–24** (15) | **4.1** | 50 |
| Qwen3.5-2B (Q4_0) | 104 | 21 | — | — |
| **Qwen3.5-2B (IQ4_NL)** | **127** | **22** | **3.75** | 47 |

What the numbers say:

- **Under 1B, mail sorting is unreliable** (at best 62%): the small models pile
  everything into two or three categories (Qwen3-0.6B calls almost everything
  personal or social; LFM2.5 never says social or forums).
- **Quantization matters more than expected for sorting.** The 2B loses 28 emails
  going from Q4_K_M to plain Q4_0, and gets most of them back with IQ4_NL (the same
  size as Q4_0). The decisions are close calls, so a little noise flips them; a
  fine-tuned model would be far less fragile.
- **SQL tops out around two thirds** for every model here. Most misses are about
  the data, not SQL: counting mail "I received" without leaving out sent mail,
  matching a person by name instead of address, birthdays as dates in 2026. A
  schema written for the model (views like `received_mail`, one sentence per
  column) would fix several; one extra line of notes added one right answer.
- **Summaries from the 0.6–1B models** often swap who did what (the person who wrote
  versus the person quoted) and invent small facts. The 2B rarely does.
- MiniCPM5-1B's few-shot run failed (not looked into); it was last on everything
  else, so it wasn't retried.

### Speed and memory on the Pi 4

`llama-bench`, 4 threads, prompts of 256 and 1,024 tokens, 64 tokens written, two
repetitions, after cooling below 55 °C. The Pi has no heatsink: every run reached
76–85 °C and dropped to 600–1,100 MHz, so these are throttled numbers.

| Model (quantization, file) | Reads (pp256 / pp1024) | Writes (tg64) | Memory it really holds |
| --- | ---: | ---: | ---: |
| Qwen3-0.6B (Q8_0, 604 MiB) | 26.6 / 20.1 | 4.7 | ~780 MB |
| Qwen3.5-0.8B (Q8_0, 785 MiB) | 19.1 / 18.6 | 3.2 | ~930 MB |
| Qwen3.5-0.8B (Q4_0, 527 MiB) | 24.7 / 22.8 | 4.1 | ~940 MB; in memory (`--no-mmap`): 24.4 / 22.7, 4.25, peak 956 MB |
| LFM2.5-1.2B (Q4_K_M, 695 MiB) | 6.8 / 6.6 | 4.0 | ~700 MB (file pages) |
| Qwen3.5-2B (Q4_0, 1.12 GiB) | 7.4 / 8.5 | 1.5 | ~870 MB + file pages |
| Qwen3.5-2B (Q4_K_M, 1.18 GiB) | 4.25 / 4.2 | stopped: thrashing | none (file pages) |
| Qwen3.5-2B (IQ4_NL, 1.12 GiB) | 5.1 / 4.8 | 2.1 | file pages only; in memory: ran out (113 MB free, stopped) |

- **Use Q4_0 or Q8_0 on the Pi.** llama.cpp v1.2.0 repacks those two into layouts
  its Arm kernels read 3–4x faster on the A72. Q4_K_M and IQ4_NL weren't repacked
  here (they stay mapped from the file), which is why LFM2.5 and the 2B Q4_K_M and
  IQ4_NL read at 4–7 tokens/s. That makes quantization a trade on the Pi: for the 2B,
  Q4_0 reads 50–80% faster than IQ4_NL but sorts 23 fewer emails right.
- **Upgrading llama.cpp doubled reading speed.** Spike M measured Qwen3-0.6B Q8_0 at
  9.1 tokens/s on b8117 (Buildroot's pin); v1.2.0 reads 20.1 with the same file.
  The image should move to v1.2.0 before any of this ships.
- **Never map a model the Pi can't keep in its page cache.** K-quants aren't
  repacked, so llama.cpp reads them straight from the mapped file. The 2B Q4_K_M is
  1.18 GiB: while writing, the kernel kept dropping its pages, and the Pi read 37–40
  MB/s from the SD card with 60–70% of its time waiting on I/O, until the run was
  stopped after 15 minutes. Load models into memory (`--no-mmap`, or modeld reading
  the file into its own buffers) so they either fit or fail at once.
- **"Peak RSS" over-counts.** With the file mapped, the repacked copy and the mapped
  file pages it was read from both count (1.2–1.3 GB for every model), but the kernel
  can drop the file pages. "Memory it really holds" is the drop in MemAvailable, or
  peak RSS with `--no-mmap`.
- Writing is 4–6x slower than reading, so prompts should ask for short answers: one
  word for a category, one SQL line, 80 words for a summary.

What that means per job, with the model loaded and its fixed prompt already read:

| Job | Read | Written | Qwen3.5-0.8B Q4_0 | Qwen3.5-2B IQ4_NL |
| --- | ---: | ---: | ---: | ---: |
| Sort one email (cut to 1,500 characters) | ~420 tokens | 1 | ~18 s | ~85 s |
| Summarize one chunk | ~900 | ~70 | ~56 s | ~3.7 min |
| One SQL question | ~20 (schema cached) | ~25 | ~7 s | ~16 s |

New mail (about 35 a day here) is a few minutes a day for the 0.8B. The ~28,000 messages
already on the Pi would take about 6 days of continuous work, so sort the backlog
newest first and stop at a cutoff (say 90 days); simple sender rules (GitHub,
LinkedIn, Nextdoor) and the user's corrections can cover older mail.

### Recommendation

1. **Make our own model: Qwen3.5-0.8B fine-tuned for the three tasks.** On the V100
   server (`docs/pdf-indexer-plan.md`), have a large teacher label a few thousand
   emails with these five categories (and whatever labels the user adds), write
   summaries of mail and documents, and write SQL for questions over IdealOS's own
   schema; train one 0.8B on all three, with each task's prompt, as the plan's "one
   shared model". Gate it on these same test sets: at least the untuned 2B's scores
   (email 85%, SQL 61%, summaries 3.75). Ship it as Q4_0 (or Q8_0 if Q4_0
   costs too much quality), which the Pi reads fastest; check the quantized file on
   the test sets, since sorting proved sensitive to quantization. A narrow fine-tune
   like this usually lifts a small model past a larger untuned one on a fixed label
   set, but that has to be measured.
2. **Until then, if wanted:** Qwen3.5-2B IQ4_NL can sort new mail and summarize in the
   background while the desktop is idle (no browser open), with modeld stopping it
   when memory runs short. It is not a safe default on a 2 GB Pi.
3. **SQL is the weakest task; never run it raw.** Give the model views written for
   it (`received_mail`, `sent_mail`, one comment per column), run what it writes on
   a read-only connection with an authorizer that allows only SELECT on those views
   and a time limit, and show the user the query beside the answer. Expect 1 in 3
   wrong before a fine-tune.
4. **Move the image's llama.cpp to v1.2.0** (reading doubled), and only ship Q4_0 or
   Q8_0 files.
5. **A heatsink or fan case.** Every run reached 76–85 °C and throttled to 600–1,100 MHz.
6. **An 8 GB Pi** (the feature list's target) would run the 2B fully in memory beside
   the desktop, and the 0.8B at Q8_0.

### How it plugs into IdealOS

- **modeld** gets an `llm` engine beside OCR: llama.cpp (v1.2.0, the library, not a
  CLI per job) in a sandboxed worker with its own uid, an address-space cap and a
  time limit per request, like `ocr-worker` and `speechd --engine`. It loads the
  model into memory (not mapped) when there is work and lets it go after 5 idle
  minutes, so the ~1 GB is only taken while it works, and it refuses to load when
  MemAvailable is too low (one model at a time, as Spike M found). A smaller batch
  (`n_ubatch` 128) trims the compute buffers. 2 threads in the background, 4 when a
  person is waiting.
- **Fixed prompt prefixes are read once.** Each task's instructions and examples
  (~700 tokens for sorting, ~400 of schema for SQL) are kept as a saved KV state and
  reused, so each email costs only its own tokens (a fine-tuned model needs no
  examples at all).
- **Bus methods:** `classify {text, labels}` (grammar-constrained, returns a label
  and the label's probability), `summarize {text}` and `sql {question}`, plus the
  background watchers: `Email` with no `Classification`, `Document` with no
  `DocumentSummary`.
- **The assistant (#820)** is the natural caller for SQL: a typed question becomes a
  query over the user's documents, shown with its results.
- **Models in `/data/models`,** installed by a button the way Voice Lab installs
  voices (a reflash keeps /data), checked by SHA-256.

### Not measured yet

- The fine-tuned 0.8B, which is the real candidate.
- LFM3-1.7B's QAD Q4_0 build on the Pi (on the Mac it sorted 67% and wrote SQL 64%
  right, but writes long answers, so it would be slow there).
- End-to-end time with prefix caching in a resident process (estimated above from
  llama-bench rates, not run).
- Two threads, and running beside a busy desktop (these ran with the session up but
  idle).
- Quality on the Pi itself: the same files and grammar give the same answers up to
  floating-point differences, but that wasn't checked one by one.

## Spike O: WebAssembly apps on the Pi 4

Can `app-host` run apps compiled to WebAssembly beside QuickJS, and what does it
cost on a Pi 4? Step 1 of the epic moxonhq/moxon-os#839 (issue #840). **Recommendation: go**,
compiling at install, never at launch, and with the compiler outside `app-host`.

`spikes/wasm-app` is a stand-in for `app-host` with Wasmtime 48 (a long-term support
release) next to QuickJS, a test app in Rust (`guest/`, built to a component as
`app.wasm`) and the same app in JavaScript on the raw bus API (`js/app.js`). Both open
a window with a label and a button by sending `open_window` and `commit` JSON. The
host interface is `wit/app.wit`: `log`, timers, `request`, `stream`, `cancel`, `exit`
and a clock. It's a crate of its own, outside the workspace, so nothing else gets
Wasmtime's crates.

    tools/spike-wasm build                  # three builds, in the build VM
    tools/spike-wasm measure 192.168.86.51  # needs the exclusive lease
    tools/spike-wasm sandbox 192.168.86.51  # as an installed app; then: restore

![The Rust app's window on the Pi](screenshots/wasm-spike.png)

Measured 2026-12-22 on a Pi 4 (2 GB, idle desktop running, `ondemand` governor, 1500 MHz
at most), one session, release builds from the build VM (Rust 1.100.1).

### Launch and memory

From starting the process to the compositor's answer to the first commit. Medians of 9
runs (5 for "compiled at launch"); cold means after dropping the page cache.

| | Warm | Cold | PSS | Anonymous memory |
|---|--:|--:|--:|--:|
| WebAssembly, compiled ahead (479 KB) | 12.8 ms | 72.6 ms | 4.9 MB | 2.4 MB |
| WebAssembly, compiled at launch (133 KB) | 292.5 ms | 511.1 ms | 32.8 MB | 24.8 MB |
| QuickJS | 14.4 ms | 91.9 ms | 3.2 MB | 0.5 MB |
| QuickJS, in the build with Wasmtime | 15.1 ms | 89.3 ms | 3.1 MB | 0.5 MB |

- Loading compiled code takes 1.5 ms warm and instantiating it 0.8 ms.
- A WebAssembly app used 1.9 MB more of its own memory than the JavaScript one. On an x86
  Linux machine it used slightly less (0.4 against 0.6 MB), so it may be a 2 MB huge
  page behind the app's linear memory. That's a guess; look at it in #842.
- The JavaScript app is a small bundle without the SDK. Real apps load the SDK's
  sources too, 69 ms on average on the Pi ([app-loading.md](app-loading.md)), and a
  Rust app will carry its own SDK, so this compares the engines, not finished apps.

### Compute

The same code in each (`src/compute.rs`, `js/compute.js`), middle of three runs, one core:

| | QuickJS | WebAssembly | Native Rust | WebAssembly against QuickJS |
|---|--:|--:|--:|--:|
| 5x5 box blur, 512x512, 4 passes | 7,270 ms | 41.4 ms | 5.9 ms | 176x faster |
| Mandelbrot, 350x200, 200 iterations | 1,832 ms | 47.5 ms | 30.6 ms | 39x faster |

Native is 7 times faster at the blur, probably because the compiler vectorizes it: the
guest was built without WebAssembly's SIMD instructions, which wasn't tried.

### Compiling on the Pi (Cranelift)

The three larger modules are dprint plugins, real programs written in Rust.

| Module | Size | Compiled | All four cores | One core |
|---|--:|--:|--:|--:|
| The test app | 0.13 MB | 0.48 MB | 0.28 s | 0.60 s |
| dprint-markdown | 0.85 MB | 2.2 MB | 1.7 s | 3.7 s |
| dprint-typescript | 3.7 MB | 8.3 MB | 6.5 s | 15.7 s |
| dprint-biome | 10.7 MB | 22.4 MB | 16.2 s | 41.4 s |

So about 2 s for a 1 MB app and, reading between the rows, 8 to 9 s for a 5 MB one:
fine once, at install, and far too slow at launch.

### Binary size (aarch64, stripped)

| `app-host` | Size | Added |
|---|--:|--:|
| Without Wasmtime | 17.4 MB | |
| Running compiled apps only | 18.5 MB | 1.0 MB |
| Compiling them too | 27.2 MB | 9.8 MB |

Both Wasmtime builds also compile and link with Buildroot 2026.08's Rust (1.97.1) and
cross GCC, at the same sizes. That was run by hand with crates downloaded, not vendored
through the package, and those binaries weren't run on the Pi.

### In the sandbox

Installed as an app and launched by session, it opened its window under its own user, with
seccomp and no-new-privileges on. Its compiled code was mapped executable straight from
its blob in `/data/db/blobs`, so the sandbox needs no change and nothing is copied.

### What it means for the next steps

- **Compile in a separate helper** (#843). `app-host` then grows by 1 MB instead of 10,
  and an app never holds a compiler.
- **Map components from a descriptor.** An app gets its blob as a descriptor, but
  Wasmtime 48 opens a component's compiled file only by path (modules can use an open
  file). The spike maps it itself and passes `Component::deserialize_raw` the memory,
  with a small `CustomCodeMemory` to make it executable (`src/engine.rs`).
- **Compiled code must be trusted.** Loading it is `unsafe`: a crafted file could run any
  native code in the app's process. Only the install helper's output may be loaded, never
  a compiled file that came in a package, which the spike doesn't check.
- **Guest target.** The test app was built for `wasm32-unknown-unknown` and made a
  component with `wasm-tools`, so it imports no WASI. #842 and #846 plan `wasm32-wasip2`,
  whose standard library imports WASI interfaces; which ones the host must supply is
  still to be checked.

### Not measured

The button on the Pi (clicks were tested only against a pretend compositor), many apps
at once, SIMD, a guest stopped for looping forever or for using too much memory (both
limits are set, neither was triggered), and whether the CPU throttled (54 °C afterwards;
the image has no `vcgencmd`).

## What these spikes don't tell us yet

- Spike I's glass-to-glass latency, which needs a camera.
- Pi 4 numbers for both spikes. Build both binaries for the image (or deploy them with
  `tools/deploy-to-pi`) and rerun them.
- SD card versus USB SSD fsync behaviour on the Pi, which sets the write p99.
- Live-query re-run cost under a realistic mix of subscribers. That's part of M3.
- QuickJS with ES modules, timers and a real bus socket in the event loop. That's
  `app-host` in M4.
