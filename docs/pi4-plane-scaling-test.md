# Pi 4 test plan: render small, let the display plane scale up

**Status:** steps 1, 2 and part of 4 ran on the Pi 4 on 2026-11-30 (results
below), and again after rebasing onto PR #5. Not done: the 4K runs, a watched
side-by-side drag, and the real desktop at 2×.

## Results so far (Pi 4, 3440x1440 @ 60 Hz)

`kms-probe --direct --buffers 3 --frames 300`, with the build on
`worktree-kms-probe-plane-scaling` rebased onto 689408a (which has PR #5's banded
gradient desktop). "Drag" adds `--damage`: the 20-window drag, redrawing only what
changed. "Full" redraws the whole frame every time. Native was run at the start
and end of the session; both are given.

| Run | Render size | Pixels | GPU draws p50 | Frame p50 | fps |
|---|---|---|---|---|---|
| A, drag, native | 3440x1440 | 100% | 20.2, 19.9 ms | 30.2, 28.6 ms | 32.3, 34.1 |
| B, drag, 1200 rows | 2867x1200 | 69% | 16.5 ms | 25.1 ms | 38.9 |
| C, drag, 1080 rows | 2580x1080 | 56% | 14.6 ms | 22.8 ms | 42.2 |
| C, drag, 1080 nearest | 2580x1080 | 56% | 14.7 ms | 23.0 ms | 42.3 |
| D, drag, 720 rows | 1720x720 | 25% | 11.3 ms | 20.1 ms | 48.2 |
| D, drag, 720 nearest (exact 2×) | 1720x720 | 25% | 11.3 ms | 20.1 ms | 48.0 |
| Full, native | 3440x1440 | 100% | 37.6 ms | 47.8 ms | 20.5 |
| Full, 720 nearest (exact 2×) | 1720x720 | 25% | 27.5 ms | 37.1 ms | 26.4 |

- **Planes:** vc4 has 60 planes (2 primary, overlays, cursors), and every one has
  `SCALING_FILTER` with `Default` and `Nearest Neighbor`. Setting it works.
- **PR #5 didn't change the drag.** Before rebasing, the same runs gave 32–33,
  42 and 48–51 fps; a drag redraws ~3% of the screen, so the desktop's cost was
  never much of it. It did cut a full frame: 73.7 ms before (hw-report, direct
  scanout) against 47.8 ms now.
- **Scaling saves the render target's size, not the drawing.** On the drag, 25%
  of the pixels takes 66% of the time: about 8 ms per frame (CPU encoding and
  submission) doesn't depend on size, and the GPU part shrinks (20 → 15 → 11 ms)
  mostly because the tiled GPU loads and stores fewer tiles. On a full frame
  it saves even less: 25% of the pixels still takes 73% of the GPU time
  (37.6 → 27.5 ms), so drawing the scene's 407 nodes is bound by per-draw work,
  not by filling pixels.
- **The filter costs nothing:** nearest and default are the same within noise.
  (Before rebasing, 720 nearest read 50.9 fps against 48.0 default; this
  session's 48.0 against 48.2 says that gap was noise.)
- **720 rows on this monitor is already an exact 2×** (1720x720 → 3440x1440), so
  the integer-scaling case can be judged without a 4K screen.
- **Memory for scanout buffers:** `CmaFree` reads near zero with the desktop
  up, but that is page cache borrowing the reusable 512 MB pool. Dropping the
  cache freed 434 MB. Drivers held ~86 MB: the three scanout buffers (59.4 MB),
  the idle text console's framebuffer (9.9 MB), the cursor, and ~17 MB else.
  So allocating a second set of buffers (for a live mode switch) has room.
- The probe's scene keeps its 20 windows at the smaller size, so they cover more
  of the screen and more of it is redrawn per frame (3% native, 9% at 720 rows).

**How it looks** (the probe's scene held on the monitor, judged by eye on
2026-11-30): 1080 rows with the default filter (×1.33) looked horrible; 720 rows
with nearest (exact 2×) looked decent. So non-integer scaling is out, whatever it
saves. Exact 2× with nearest is usable, at the cost of a desktop only 1720x720
points big on this monitor: everything twice the size, as on a 2× HiDPI screen,
but drawn at 1×. Not yet tried: the real desktop and apps (rather than the
probe's scene) at 2×, which needs the compositor to set the filter too.

The 2× hold didn't look any faster, but the holds only animated for 60 frames
before freezing, so they couldn't show speed. Still to do: a 10-second drag at
native size and at 2× nearest back to back, watched, with the fps printed, to
see whether 33 → 51 fps is noticeable when neither reaches 60.

## Question

Does rendering fewer pixels and letting the display hardware scale the frame up
make the Pi 4 noticeably faster, and does the result look good enough to turn on?

The compositor can already do this (`--render-height ROWS`,
`Display::scale_from` in `crates/compositor/src/backend/kms/display.rs`). It
moves the CRTC's primary plane to a smaller buffer scaled to the whole screen,
and vc4's HVS does the scaling during scanout, so it costs no GPU time. It is off
by default because on the Pi 3 (CPU rendering, 720 rows for 1080p) text came out
fuzzy and nothing got faster. It has never been measured on the Pi 4.

Why the Pi 4 might differ: at 3440x1440 a drag among 20 windows runs at 35 fps
(`kms-probe --direct --damage`, after f047c84), and most of a frame is a ~13 ms
fixed tile load/store cost that grows with the pixel count. 1080 rows at that
aspect (2580x1080) is 56% of the pixels.

## What to find out

1. Frame rate while dragging, at native size and scaled, on the 3440x1440
   monitor.
2. The same on a 4K monitor at 3840x2160, where 1920x1080 is an exact 2× scale.
3. Whether our kernel's vc4 primary plane has a `SCALING_FILTER` property, and
   whether `Nearest Neighbor` gives sharp text at 2×.
4. How text looks in each case (screenshots of the screen itself, not of the
   framebuffer).

## Prep on the Mac (done)

The 35 fps baseline came from `kms-probe`, which couldn't scale. Results compare
best when kms-probe makes them all, so it gained:

- **`kms-probe --render-height ROWS`:** render at most that many rows, with the
  mode's shape (the compositor's `RenderHeight` sizing), and scale the primary
  plane up with `Display::scale_from`. The report's third line gives the render
  and mode sizes, or why it didn't scale (a display no taller than ROWS, or a
  driver that refuses) and renders at the mode's size instead.
- **`kms-probe --planes`:** list each plane with its type (primary, overlay,
  cursor), whether it can be used with this display, its formats, and every
  property with its value and, for enums, the choices. This shows
  `SCALING_FILTER` (or that it isn't there) without adding libdrm's `modetest`
  to the image.
- **`--filter default|nearest`** (with `--render-height`): set the primary
  plane's `SCALING_FILTER` after scaling. Failing is reported on the scaling
  line, not fatal.

`hw-report` (so `make pi-report`) now also runs the damage probe at 1080 and 720
rows (runs C and D below) and lists the planes. On QEMU's 1280x800 virtio-gpu
the 1080-row run doesn't scale, the 720-row run reports that the driver can't,
and the smoke test's report check expects one of those lines and a primary plane.

kms-probe goes to the Pi with `make deploy`, so this needs no reflash.

**4K mode:** `hdmi_enable_4kp60=1` (3f965d4) is in `image/board/rpi4/config.txt`
but not on the card. Either flash a new image (`make image-rpi4`, then
`tools/flash-sd`) or add the line to `config.txt` on the boot partition by hand.
It only matters for 4K at 60 Hz; 3440x1440 is unaffected.

## On the Pi

Start with `make deploy HOST=…` and `make pi-report HOST=…`: the report covers
steps 1 and runs A, C and D of step 2. Run the rest with the compositor stopped
(it holds DRM master): write a `/data/session.conf` without it, the way
`hw-report` does, and run the probes over SSH. Put the session config back
afterwards.

### 1. Planes

```
kms-probe --planes
```

Record: the primary plane's properties, whether `SCALING_FILTER` is present, and
its values.

### 2. Drag frame rate, 3440x1440 monitor

Same settings as the baseline each time (`--direct --damage --buffers 3 --frames
300`), varying only the render height:

| Run | Flags | Render size | Expect |
|---|---|---|---|
| A | (none) | 3440x1440 | ~35 fps (baseline; re-measure, don't trust the old number) |
| B | `--render-height 1200` | 2867x1200 | |
| C | `--render-height 1080` | 2580x1080 | |
| D | `--render-height 720` | 1720x720 | upper bound on the speed-up |

Record fps, average and worst frame time, and whether the frame rate is locked
to vsync (60 fps means the scaler isn't the limit; stop going smaller).

### 3. Drag frame rate, 4K monitor (if one is on hand)

| Run | Flags | Render size |
|---|---|---|
| E | (none) | 3840x2160 |
| F | `--render-height 1080` | 1920x1080 (exact 2×) |
| G | `--render-height 1080 --filter nearest` | 1920x1080, nearest |

Skip G if step 1 found no `SCALING_FILTER`.

### 4. How it looks

Run the compositor itself, scaled, with real apps open (Editor, Mail, Files):

```
compositor --backend kms --render-height 1080
```

(set in `/data/session.conf`, then restart the session). Check the session log for
`scaled up to …` in the `kms:` line. `make pi-shot` captures the framebuffer
before scaling, so it can't show the blur: photograph the screen with a phone, the
same text at native and scaled size, close up. Check the pointer too: it's on its
own plane at the mode's size, so it should stay sharp and line up with what's
under it.

Also try `compositor --continuous` at native size and at 1080 for a minute each,
and record the frame-time line it logs each second. That shows full-frame cost
with the real desktop, not just the probe's scene.

## Deciding

- **Turn it on by default for the Pi 4** only if a scaled drag is clearly faster
  (say 45+ fps at 3440x1440) and text is readable in the photos. Then
  `RenderHeight::Auto` would choose a size for large GPU modes, not only CPU
  rendering, and Settings could offer it as a "performance" choice.
- **Offer it for 4K only** if the exact 2× (with nearest, if there is one) looks
  like a native 1080p screen but non-integer scales look blurry. Then `Auto`
  would scale only when the mode is exactly twice a size we can draw.
- **Leave it off** if the speed-up is small: then the tile cost isn't driven by
  pixel count as expected, and that is itself worth writing down in the plan's
  M1 notes.

**Where the results point (not decided yet):** the second choice, widened from
4K to any mode: scale only by an exact integer, always with `Nearest Neighbor`,
and as a choice (a 2× "large and fast" mode) rather than the default, since it
halves the desktop's size in points. The compositor would need to set the filter
after `scale_from` and pick a render size that divides the mode exactly. The
gain is real but modest (drag 33 → 48 fps, full frame 20 → 26 fps), and the full
frame numbers say per-draw work, not pixel fill, is now the larger cost: fewer,
bigger draws may pay off more than scaling does.

Write the numbers and the decision into `docs/implementation-plan.md` (M1's
"Done when" asks for the gap to be measured and written down) and the README's
Pi 4 row.

## Not covered

- Overlay planes (e.g. sharp text on an unscaled plane over a scaled
  background) are a bigger change; consider them only if scaling helps but text
  is the problem.
- The Pi 3: it is CPU bound elsewhere, and its GLES renderer is a separate future
  project.
