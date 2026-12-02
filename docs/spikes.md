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
| H | Screen sharing through the Pi 4's hardware ISP and H.264 encoder, zero-copy from the scanout buffers | **Written, builds and unit-tested**; needs a Pi run |

Unless a section says otherwise, numbers are from an Apple M3 on macOS, release build. Expect the Pi 4
(Cortex-A72 at 1.8 GHz, SD card or USB SSD) to be roughly 5–10× slower on CPU-bound rows
and much slower on fsync-bound ones. **The Pi numbers are the ones that decide things;
these only show the design is sound and the benchmark works.**

## Spike A: wgpu to KMS inside QEMU

`tools/spike-kms [--buffers 2|3] [--frames N] [--windows N]` (or `make spike-kms`).

**Setup.** The spike runs in a small Lima VM ([idealos-spike.yaml](https://github.com/IdealOS/m7/blob/main/tools/lima/idealos-spike.yaml)),
not in a Buildroot image:

- QEMU 11.1 from Homebrew with HVF acceleration, 4 vCPUs and 4 GiB of RAM;
- stock Ubuntu 26.04 arm64 (kernel 7.0) with a `virtio-gpu-pci` display;
- Mesa 26.0 lavapipe (llvmpipe Vulkan 1.4) from apt.

The guest sees the same `virtio_gpu` DRM device the idealos QEMU image will see. That
answers the spike without the Buildroot build (see "Disk space" below).

**What [kms-probe](https://github.com/IdealOS/m7/blob/main/spikes/kms-probe/src/main.rs) does:**

1. Opens `/dev/dri/card0`, finds the connected connector, its preferred mode and a CRTC.
2. Renders the Phase 0 demo (20 windows, 407 nodes) with the real compositor renderer
   into a `Bgra8UnormSrgb` offscreen texture, then reads it back.
3. Copies the rows into an `XRGB8888` dumb buffer (the same bytes on little-endian).
4. Page-flips on vblank, animating a window and the HUD text on every frame.
5. Captures the guest's scanout from the host through QEMU's QMP `screendump`
   ([qmp-screendump.ts](https://github.com/IdealOS/m7/blob/main/tools/qmp-screendump.ts)). That proves the pixels reached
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
   - The [`Offscreen`](https://github.com/IdealOS/m7/blob/main/crates/compositor/src/headless.rs) target used here is the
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

What it does: it follows M3's write path ([store.rs](https://github.com/IdealOS/m7/blob/main/spikes/db-bench/src/store.rs)).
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
  runs [app.js](https://github.com/IdealOS/m7/blob/main/spikes/js-bench/src/app.js), a stand-in for an app plus the SDK:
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

[`spikes/servo-offscreen`](https://github.com/IdealOS/m7/blob/main/spikes/servo-offscreen/src/main.rs)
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

## Spike H: screen sharing with the Pi's video hardware

`share-probe [--frames N] [--fps N] [--bitrate MBPS] [--stream WxH] [--isp] [--out FILE.h264] [--serve PORT]`,
and `share-probe --list` for what the board offers. Branch `spike/screen-share`.

**Question.** Can the Pi 4 stream its own screen while the desktop keeps its frame rate?
The CPU (four A72 cores) and the GPU (V3D, already at 57 ms a frame at 3440x1440)
have nothing to spare, so the encoding has to happen somewhere else. The Pi 4's
VideoCore has a hardware H.264 encoder and an ISP that scales and converts colour. Linux
exposes both through `bcm2835-codec` as V4L2 memory-to-memory devices (on a stock kernel,
`/dev/video11` encode and `/dev/video12` ISP). The Pi 5 has no H.264 encoder, so this
only works on the Pi 4.

**Pipeline** ([pipeline.rs](https://github.com/IdealOS/m7/blob/spike/screen-share/spikes/share-probe/src/pipeline.rs)):

```text
compositor --(direct scanout, Spike B)--> KMS dumb buffer (XRGB8888, e.g. 3440x1440)
                                             | same dma-buf, no copy
                                             v
                       ISP: scale to fit 1920x1080, XRGB -> YUV420 (BT.709)
                                             | ISP buffers exported as dma-bufs
                                             v
                       H.264 encoder: High profile, level 4.2, VBR, SPS/PPS on every keyframe
                                             | Annex B
                                             v
                       file, and/or one viewer over TCP (ffplay, VLC, GStreamer)
```

- **Zero-copy.** Each scanout buffer is queued on the ISP as the same dma-buf that the
  display shows. The ISP's own buffers are exported (`VIDIOC_EXPBUF`) and queued on the
  encoder. The CPU only touches the coded bytes.
- **No ISP when it isn't needed.** If the screen already fits the encoder (1920x1080 or
  smaller) and the encoder reads XRGB, the scanout buffers go straight to the encoder.
  `--isp` forces the ISP step, for comparison.
- **Pacing.** A frame is handed over right after its flip, at most `--fps` times a second.
  The compositor doesn't draw into a buffer the hardware still holds. The time it waits
  for one is the stall row in the report, and it should be zero. If the encoder falls
  behind, the frame is dropped, not queued.
- **Late joiners.** SPS and PPS go out with every keyframe, and a keyframe every 2 s
  (`H264_I_PERIOD`). When a viewer connects, the encoder is asked for a keyframe at once
  (`FORCE_KEY_FRAME`). A viewer that falls 512 KB behind loses its backlog and waits for
  the next keyframe, so a slow network costs frames, not latency.
- **V4L2 without a crate** ([v4l2.rs](https://github.com/IdealOS/m7/blob/spike/screen-share/spikes/share-probe/src/v4l2.rs)).
  About 15 ioctls through libc, single-planar (what `bcm2835-codec` speaks). The tests
  check every structure size, field offset, ioctl number and control ID against
  `<linux/videodev2.h>`. `v4l2r` and `v4l` would have brought bindgen into the
  Buildroot build.

**Changes outside the spike:**

- **Scanout buffers are padded to 16 rows**
  ([display.rs](https://github.com/IdealOS/m7/blob/spike/screen-share/crates/compositor/src/backend/kms/display.rs)).
  The codec works in 16-row macroblocks and computes a frame's size from rows rounded up
  to 16. On a 1080-row screen it would refuse a 1080-row dma-buf as too small. The
  framebuffer still covers only the shown rows. The cost is 8 rows a buffer at 1080p.
- **The Pi 4 kernel fragment** (`image/board/rpi4/linux.fragment`) names the codec
  modules (`VIDEO_CODEC_BCM2835`, `BCM2835_VCHIQ_MMAL`, `BCM_VC_SM_CMA`).
  `bcm2711_defconfig` already builds them. The fragment keeps a kernel update from
  dropping them unnoticed.
- `share-probe` ships in the image beside `kms-probe`, and `tools/lint-device` checks it.

**To run on the Pi** (stop the session first, as for kms-probe):

```sh
share-probe --list                         # is bcm2835-codec there, and which formats?
share-probe --frames 600                   # the numbers
share-probe --frames 600 --isp             # on a screen that fits: ISP vs straight in
share-probe --frames 100000 --serve 5901   # then, on the Mac:
ffplay -fflags nobuffer -flags low_delay -framedrop -f h264 tcp://PI:5901
```

**What it should answer, with its pass bars:**

| Question | Report row | Pass |
| --- | --- | --- |
| Does the encoder accept the scanout dma-bufs (format, pitch, size)? | Pipeline line, or the error | Starts at all |
| Does sharing slow the desktop? | Render p50 vs `kms-probe --direct --damage`; stall row | Within 1 ms; stall p99 under 1 ms |
| ISP cost at 3440x1440 to 1920x800 | ISP p50 / p99 | Under 10 ms |
| Latency, handover to coded bytes | Handover-to-packet p50 / p99 | Under 33 ms at 30 fps |
| Bitrate for desktop text | Packet sizes, Mbit/s | Text readable at 8 Mbit/s |
| CPU cost | CPU per frame vs kms-probe | Under 1 ms more |
| CMA headroom | CMA line | Enough left for 3 ISP and 4 packet buffers |

**Known gaps and risks to check on the board:**

- **The pointer isn't in the stream.** The pointer is on the hardware cursor plane, not in
  the scanout buffers. The viewer will need the cursor position and image sent alongside,
  or the compositor will need to draw it into a copy.
- **Format names.** Depending on the kernel, `bcm2835-codec` may list XRGB as `BGR4` or
  as `XR24`, and may not list `RGBX`-style formats for the encoder at all. The probe
  accepts any of `XR24`, `BGR4` and `AR24`, and otherwise uses the ISP. `--list` shows
  what this kernel offers.
- **vc-sm-cma import.** Importing a dma-buf needs contiguous memory. vc4's dumb buffers are
  CMA, so this should hold. If `VIDIOC_QBUF` fails with `EINVAL`/`EFAULT`, this is the
  first suspect.
- **Damage.** Each shared frame is a full frame for the encoder to look at. H.264's
  inter-frame coding keeps an unchanged desktop to a few hundred bytes a frame, but the ISP
  still reads the whole screen. A later step could skip the handover when nothing was
  damaged.
- **Colour.** The ISP is asked for BT.709 limited range. If text looks washed out or too
  dark in ffplay, the VUI or the ISP's range is wrong.

## What these spikes don't tell us yet

- Spike H's numbers, and whether `bcm2835-codec` takes the scanout dma-bufs at all.
  `share-probe` needs a Pi 4 with a display.
- Pi 4 numbers for both spikes. Build both binaries for the image (or deploy them with
  `tools/deploy-to-pi`) and rerun them.
- SD card versus USB SSD fsync behaviour on the Pi, which sets the write p99.
- Live-query re-run cost under a realistic mix of subscribers. That's part of M3.
- QuickJS with ES modules, timers and a real bus socket in the event loop. That's
  `app-host` in M4.
