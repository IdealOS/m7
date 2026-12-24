# A big canvas on its own display plane (research note, #97)

**Status:** research, plus the probe bench (step 1 of the plan) run on the Pi 4 on
2026-12-20, then a run watched by eye: **go for panning and scaling up, not for
scaling down** (results below). Nothing is built in the compositor yet. This
follows the shelved
canvas pixel cache (#1091), which didn't help on the Pi 4 because its GPU is
limited by fill: copying a cached picture into the frame costs about as much as
drawing the canvas.

## Idea

Draw the canvas once into a buffer larger than its viewport, and put that buffer
on a plane the display controller (vc4's HVS) scans out. A pan then changes only
the plane's source rectangle (`SRC_X`/`SRC_Y`) in the frame's atomic commit. The
GPU draws nothing and the frame isn't redrawn. This is the window plane's trick
(#167: a dragged window costs ~0.06 ms of CPU and no GPU), applied to what's
inside a window rather than to the window.

## What the hardware allows (measured in earlier docs)

- **Planes:** vc4 has 60. The compositor uses up to five: the primary (`zpos` 0,
  fixed, the background since #108), the frame on an ARGB overlay at `zpos` 1,
  then video, the window plane and the cursor. In TEST_ONLY commits the HVS took
  16 extra 1280x800 planes unscaled and 12 scaled (pi4-gpu-measurements.md, B4),
  so one more has room.
- **Formats:** ARGB8888 or XRGB8888 dumb buffers. The GPU can render into them
  (window and background planes already do), but v3dv won't import them as a copy
  source, so filling one has to be a draw.
- **Scaling:** free during scanout, with `SCALING_FILTER` `Default` or
  `Nearest Neighbor`. Non-integer scales look poor for text
  (pi4-plane-scaling-test.md), which is fine during a pinch but not at rest.
- **Buffer size and bandwidth:** measured by the probe below. A buffer up to
  6624 px wide and 7680 tall was taken, and three full-screen layers at 3440x1440
  and 60 Hz (about 1.2 GB/s each) ran with no missed frames.
- **Memory:** a viewport plus a half-screen margin on each side at 1080p is about
  4,000x2,200 px, or 33 MB per buffer. Two buffers fit in the 512 MB CMA pool,
  of which ~430 MB is reclaimable.

## How it fits with the rest

- **As an underlay, not an overlay.** The canvas plane goes between the
  background and the frame (frame at `zpos` 2). The frame clears to transparent
  over the canvas, as it already does over the background (#715). Everything
  drawn over the canvas then works unchanged: windows, menus, the window's border
  and rounded corners, the cursor.
- **The hole.** It is the canvas's area inside the window body's plain fill,
  clear of border and corners. #1091's round 2 already computes this
  (`under`/`filled` in `canvas_cache.rs`). It only changes when the window or its
  layout does, so a pan damages nothing in the frame.
- **Input** is unchanged: hit tests use the scene, not pixels. #1096's input fix
  stays useful.
- **Canvas changes** (an item edited or animated) redraw only the changed rects
  into the buffer not on screen, then swap. #1091's `order_diff` damage and strip
  drawing carry over.
- **Panning past the margin** redraws the buffer around the new view. That is
  submitted and not waited for, as the background's draws are (#716); until it
  is done the plane stops at the old buffer's edge. A fast fling could show that
  edge for a frame or two.
- **Zoom** scales the plane while pinching and redraws the buffer sharp once
  the zoom settles (the cache's 150 ms settle, moved to the plane). Only scaling
  *up* is safe: the watched run showed black flashes when the plane scaled down
  (below). So zooming out must never show the plane scaled below 1x. When a
  zoom-out starts, the GPU draws a smaller copy once (a half-size mip of what's
  in view and around it), and the plane shows that at 1x or scaled up until the
  zoom settles. If a copy isn't ready, or the zoom-out goes past what it covers,
  the canvas falls back to the GPU path for those frames.
- **Fallbacks** go back to drawing on the GPU, as #1091 did: the window moving,
  fading or transformed (the window plane may take it instead); a canvas
  without an opaque plain fill under it; a driver refusal of a test commit; or
  more than one big canvas (one plane, for the frontmost).
- **Screenshots** (`pi-shot`, app-shot) read the frame, so they would have to
  composite the canvas plane in, as they must the background plane.

## Probe results (Pi 4, 3440x1440 at 60 Hz, 2026-12-20)

`tools/pi-draw-bench 192.168.86.51 --only canvas-plane` (`kms-probe --bench`,
section `canvas-plane`), compositor stopped, two runs that agree to within noise;
the second is below. Report:
`image/output/reports/draw-bench-192.168.86.51-20261220-091254.md`.

Three layers on every frame: the background (the 20-window demo desktop, on the
primary plane), a 6624x2720 XRGB canvas buffer (72 MB) on an overlay at `zpos` 1,
shown 3312x1280 in a big window's body, and a full-screen premultiplied ARGB frame
at `zpos` 2, clear over the canvas. One non-blocking atomic commit a vblank for 600
frames, nothing drawn by the GPU.

| Case | Commit p50 | p90 | max | Flip p50 | Missed vblanks | Kernel lines |
|---|---:|---:|---:|---:|---:|---:|
| still (baseline) | 0.073 ms | 0.094 | 0.214 | 16.67 ms | 0 | 0 |
| pan 10 px a frame | 0.073 | 0.098 | 0.211 | 16.67 | 0 | 0 |
| pan 40 px a frame | 0.073 | 0.099 | 0.206 | 16.67 | 0 | 0 |
| pan 10 px, canvas full screen (3 full-screen layers) | 0.073 | 0.091 | 0.173 | 16.67 | 0 | 0 |
| pinch in to 2x (scaled up) | 0.078 | 0.105 | 0.178 | 16.67 | 0 | 0 |
| pinch out to 0.5x (scaled down, reads 2x the pixels) | 0.076 | 0.100 | 0.191 | 16.67 | 0 | 0 |
| pan + a window moving on a 4th plane | 0.083 | 0.107 | 0.266 | 16.67 | 0 | 0 |

- **Every case holds 60 fps.** A pan costs about 0.07 ms of CPU and no GPU,
  against about 25 ms of GPU per pan frame today (#1091's slug-bench rows). No
  vblank was missed and the kernel logged nothing, even with three full-screen
  layers at 3440x1440, a 2x downscale, or a fourth plane moving.
- The longest gap between flip events was 22.6 ms, in the pinch-out case. That
  is event delivery, not the display: the vblank counter shows no frame missed.
- **Buffer size.** Framebuffers 6624 px wide were taken and 8280 were refused
  (EINVAL), so the width limit lies between them (probably 7680). Heights up to
  7680, the most tried, were taken. At 3440x1440 that allows about 1.6 views of
  margin across and much more down; at 1080p, a full screen of margin on every
  side.
- **Watched run (Josh, 2026-12-20, same binary, report
  `…-20261220-121329.md`):** the numbers matched the runs above. Cases 1 to 5
  and 7 looked clean. **Case 6, pinch out to 0.5x, showed black flashes** on
  screen. That is an HVS underflow: when
  scaling down, the HVS reads up to twice the rows and columns for each line it
  shows, and falls behind. Neither the kernel log nor the missed-vblank count
  caught it; the only trace in the numbers is the longest gap between flip
  events, 22.59 ms in that case against about 16.7 ms in every other case, in all
  three runs. **So the bench's numbers can't rule out an
  underflow: any future plane bench needs a run someone watches.**

**Go for panning and scaling up; no-go for scaling down.** The display controller
pans a big canvas at vblank rate with no GPU work at the Pi's real resolution, and
scales it up for a pinch-in. Scaling the canvas plane down by half at this size
underflows, so zooming out has to use a pre-drawn smaller copy or the GPU (see
Zoom above). Where between 1x and 0.5x downscaling becomes unsafe hasn't been
measured. The remaining work and risk is in the compositor (steps 2 to 4).

## Rough plan

1. **Probe** (done, above: kms-probe's `canvas-plane` section): a
   viewport-plus-margin XRGB buffer at `zpos` 1, panned 10 px a frame under a
   still ARGB frame with a hole and the background under it. Record commit
   times, missed vblanks, underruns at 3440x1440, and the largest buffer a
   TEST_ONLY commit accepts. This decides whether to go on.
   (The kernel never logs these on the Pi 4: `decode-probe --watch-display` reads the
   display's own flag instead, and someone should watch the monitor. #1312.)
2. **Scene side:** `canvas_plane::take(list)`, modelled on
   `overlay::take_window`. It picks the canvas and its hole, and leaves the hole
   transparent in the frame.
3. **Backend:** a `CanvasPlane` modelled on `WindowPlane` (two dumb buffers, a
   TEST_ONLY `fits`), added to `flip_with_planes`, with the frame moved up one
   `zpos`.
4. **Damage, recentering and zoom settle,** reusing #1091's pieces, kept on the
   `claude/canvas-pixel-cache` branch. Zooming out shows a half-size copy drawn
   once by the GPU, never the plane scaled below 1x, and falls back to the GPU
   path when no copy covers the view.
5. **Pi runs** with `tools/pi-slug-bench`. The aim is pans at vblank (16.7 ms)
   with GPU near zero, and settle or recenter frames off the pan's path.

## Risks

- HVS underflow: seen when scaling the plane down, so the plane is never scaled
  below 1x. Bench numbers don't show underflows, so every plane change needs a
  watched run on the Pi.
- Zooming out quickly could outrun the half-size copy, falling back to the GPU
  (and its slower frames) for a moment.
- Showing the old buffer's edge during fast pans until a redraw lands.
- One more plane path in `flip_with_planes`, whose refusals and fallbacks are
  already intricate.
- Screenshots and app-shot have to learn about the canvas plane.
- Only canvases that sit on a plain opaque window body qualify.

## Scroll views on the same plane (#1240)

Scrolling a window that fills a 3440x1440 screen redrew all of it each step: about
33 ms on a Pi 4, whatever was in it. Now the scroll view or list scrolled last gets the
canvas plane (`compositor::scroll_plane`; `--scroll-plane off` goes back to drawing it
on the GPU, to compare). On a Pi 4 at 3440x1440, from a wheel step to the screen, the
mean fell from 58 to 43 ms in Web Lite and from 55 to 35 in Mail's list (2026-12-23):

- **The frame's draw list doesn't change.** The scroll view is drawn into it as
  before, and once more, apart, from its content's own corner: the *picture*. So an
  item compares the same however far it's scrolled, and only the strip that comes
  into view is drawn. A canvas's items are taken out of the frame instead; a list's
  can't be, as it draws its stripes, header and scrollbar in the same layer.
- **What's under the plane isn't drawn.** The damage tracker is told what an opaque
  plane covers. Changes there aren't damage, and once the plane goes or moves, what
  it uncovers is. So falling back to the GPU needs nothing undone.
- **What stays in the frame:** the scrollbar's column, a table's header, and the
  window's border and rounded corners.
- **The picture is as wide as the view and 1.6 times as tall**, three buffers of
  about 30 MB at 3440x1440, not a canvas's twice each way.
- **The next picture is drawn a piece a step** (`compositor::pictures`). It begins
  where the one on screen ends: there the view is at the bottom of one and the top
  of the other. So all it first shows comes into view on the way, and is drawn after
  a step's commit, into a buffer nothing shows. The picture just left stays, for
  scrolling back, and is free to draw into as soon as its own flip is done, whatever
  other flip is pending. A jump past both still draws a view's worth at once.
- **A small change in sight is drawn into the buffer on screen** (up to half of the
  view: a hovered row, a selection). The Pi's GPU stores finished tiles, so at worst
  a row changes one refresh early. Otherwise another buffer would need the whole view.
- **The buffers are made after the first step**, which the GPU draws, as making them
  takes about 50 ms. The second step draws the first picture. After a minute with
  nothing scrolled the view goes back into the frame and they're freed.
- **It's never scaled**, and its text is drawn as the frame's is. A canvas's goes
  through a transform, which draws text from its curves.

The GPU draws the view as before when something is over it (a menu, a dialog,
another window), when it isn't over a plain opaque fill, when it holds a turned
group, a canvas, a live picture or an effect, while its window animates, and when
it's under 200,000 px. The log says which: `kms: scrolling is drawn on the GPU: ...`.

`make scroll-bench` times both ways without a display.
