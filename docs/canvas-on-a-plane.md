# A big canvas on its own display plane (research note, #97)

**Status:** research only, 2026-12-20. Nothing is built. This follows the shelved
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
- **Not measured:** the largest source buffer the HVS accepts, and its scanout
  bandwidth with three full-screen layers (background, canvas, frame) at
  3440x1440 and 60 Hz, about 1.2 GB/s each. A bandwidth underflow would show as
  flicker before it shows in `dmesg`.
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
- **Zoom** scales the plane while pinching (free in the HVS) and redraws the
  buffer sharp once the zoom settles. This is the cache's 150 ms settle, moved
  to the plane.
- **Fallbacks** go back to drawing on the GPU, as #1091 did: the window moving,
  fading or transformed (the window plane may take it instead); a canvas
  without an opaque plain fill under it; a driver refusal of a test commit; or
  more than one big canvas (one plane, for the frontmost).
- **Screenshots** (`pi-shot`, app-shot) read the frame, so they would have to
  composite the canvas plane in, as they must the background plane.

## Rough plan

1. **Probe** (kms-probe bench section, no compositor change): a
   viewport-plus-margin XRGB buffer at `zpos` 1, panned 10 px a frame under a
   still ARGB frame with a hole and the background under it. Record commit
   times, missed vblanks, underruns at 3440x1440, and the largest buffer a
   TEST_ONLY commit accepts. This decides whether to go on.
2. **Scene side:** `canvas_plane::take(list)`, modelled on
   `overlay::take_window`. It picks the canvas and its hole, and leaves the hole
   transparent in the frame.
3. **Backend:** a `CanvasPlane` modelled on `WindowPlane` (two dumb buffers, a
   TEST_ONLY `fits`), added to `flip_with_planes`, with the frame moved up one
   `zpos`.
4. **Damage, recentering and zoom settle,** reusing #1091's pieces, kept on the
   `claude/canvas-pixel-cache` branch.
5. **Pi runs** with `tools/pi-slug-bench`. The aim is pans at vblank (16.7 ms)
   with GPU near zero, and settle or recenter frames off the pan's path.

## Risks

- HVS bandwidth with three full-screen layers on an ultra-wide display (step 1
  answers this).
- Showing the old buffer's edge during fast pans until a redraw lands.
- One more plane path in `flip_with_planes`, whose refusals and fallbacks are
  already intricate.
- Screenshots and app-shot have to learn about the canvas plane.
- Only canvases that sit on a plain opaque window body qualify.
