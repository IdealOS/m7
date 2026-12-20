# Pi 4 test plan: large text drawn from its curves

**Status:** run on the Pi 4 on 2026-12-07 (see
[Results on the Pi 4](#results-on-the-pi-4)). On the Pi's V3D, text drawn from
its curves costs 4 to 15 times what the atlas does, and a screen of it is far
over a 60 fps frame at every size; a single 300 px title takes about a whole
frame. A canvas of 3,000 children pans at about 18 fps. The software-GPU numbers
further down are kept for comparison.

## Questions

Issue #98 draws text from 48 physical px up from its glyphs' outlines (curves),
on the GPU, instead of from glyphon's atlas; #96 draws all transformed text that
way; #97 zooms a canvas by changing only its transform. On the Pi 4's V3D:

1. **What does a screen of large text cost?** #98 asks for the frame time with
   large text filling the screen, against the 16.7 ms a frame 60 fps allows.
2. **Is 48 px the right threshold?** The curves cost more per pixel than the
   atlas; the atlas costs more per new size (it rasterizes every glyph again).
   The threshold should sit where a still frame costs about the same both ways.
3. **Does zooming add nothing?** A title zoomed from 25% to 800% shouldn't add
   glyphs to the curve cache (it holds outlines, which don't depend on size),
   and a canvas zooming it through a transform shouldn't either.
4. **Does a canvas of a few thousand children pan and zoom smoothly?** #97's
   done-when: the input, the draw list (with culling) and the drawing each
   frame, and how many items survive culling.

## The bench

`make slug-bench` (`crates/compositor/src/bin/slug-bench.rs`) draws each scene
for `--frames` frames (default 60) at `--size` (default 1920x1080) after one
warm-up frame, waiting for each, and prints the mean and worst frame:

| Scene | What it draws | Answers |
|---|---|---|
| title, zooming | A 300 px title from 25% to 800% of its size and back, a new size each frame, by curves and by the atlas (to 200%: the atlas can't hold bigger glyphs); and the glyphs the curve cache holds before and after | 3 |
| title, still | The same at 300 px | 2 |
| fill N px, still / zooming | The screen full of lines of text at 48, 96 and 300 px, still and zooming between 90% and 110% every frame, both ways | 1, 2 |
| canvas title | The 300 px title drawn through a transform zooming 25% to 800% (its size stays put), and turned 0°, 30° and 90°, by curves; with the cache before and after | 3 |
| canvas | A window-filling canvas of 3,000 children (rounded rects, every tenth a label) through the desktop, scrolled or pinched each frame: input, draw list and drawing apart, the worst whole frame, and the fewest and most layer items drawn | 4 |

The pixel checks are unit tests that run on lavapipe in CI:
`curves::gpu_tests::text_crossing_the_threshold_keeps_its_weight_and_place`
(47.9 px by curves against 48 px by glyphon: the same box and ink) and
`transform::gpu_tests::a_turned_title_matches_a_4x_reference_with_no_dropouts`
(a title turned 30° against the same drawn at 4x and scaled down: no gaps or
spills, mean coverage within 2%).

## Running it on the Pi

Needs the Pi's exclusive lease (it stops the compositor). From this checkout:

```
tools/pi-claim 192.168.86.51 "slug-bench, compositor stopped ~3 min"
tools/pi-slug-bench 192.168.86.51
tools/pi-release 192.168.86.51
```

`tools/pi-slug-bench` builds slug-bench in the build VM (headless, no window
system or KMS), pushes it to `/data/<branch>/bin/slug-bench` (leaving
`/opt/idealos/bin` alone), restarts session without the compositor, runs the
bench twice (`--runs N`), puts the session back, and saves
`image/output/reports/slug-bench-<host>-<time>.md` with the clocks, temperature
and load before and after each run. `--size 1280x720` and `--frames N` pass
through. It leaves `/data/<branch>/bin/slug-bench` and `/data/<branch>/slug-bench/`
on the Pi.

Copy the report's tables into "Results on the Pi 4" below.

## Reading the results

| If… | Then… |
|---|---|
| fill 48 px, still: curves well over the atlas | Raise the threshold (`curves::THRESHOLD`) until the two meet; check the threshold pixel test still passes |
| fill 48 px, still: curves under the atlas | Lower it: curves are cheaper and sharper |
| fill N px over 16.7 ms by curves at any size | The fragment shader is the cost: profile its bands (fewer curves per band, a band count that follows the glyph's size) before anything else |
| title, zooming: atlas worst ≫ its mean | The atlas re-rasterizing each new size is what curves save; that's the case for curves under zoom |
| either "glyphs cached" pair differs | Zooming adds to the cache, which it shouldn't: a bug in the cache key |
| canvas: list grows with children, not items drawn | Culling walks every child; a spatial index for canvases is next |
| canvas: draw ≫ list and input | The GPU side dominates, as it should; compare with fill to see what the rects cost |
| canvas: worst ≫ mean | Look for frames that relayout or reshape (they shouldn't: only the view changes) |

## Software GPU, for reference (not the Pi)

llvmpipe (LLVM 20.1.2, 256 bits), Vulkan, 1920x1080, 60 frames a row, in a
4-core container. llvmpipe rasterizes on the CPU, so the curves (a heavy
fragment shader) look far worse against the atlas here than they should on a
GPU: read these for which scenes run and what the cache does, not for costs.

| Scene | Way | Mean ms | Worst ms | Note |
|---|---|---:|---:|---|
| title, zooming 25%-800% | curves | 18.13 | 51.05 | 6 glyphs cached at 25%, 6 after the sweep (384 KB of textures) |
| title, zooming 25%-200% | atlas | 2.56 | 11.22 | |
| title 300 px, still | curves | 8.09 | 9.51 | |
| title 300 px, still | atlas | 1.76 | 2.71 | |
| fill 48 px, still | curves | 45.46 | 55.69 | |
| fill 48 px, still | atlas | 5.46 | 9.04 | |
| fill 48 px, zooming | curves | 46.92 | 58.80 | |
| fill 48 px, zooming | atlas | 8.85 | 12.53 | |
| fill 96 px, still | curves | 36.44 | 42.97 | |
| fill 96 px, still | atlas | 3.84 | 4.49 | |
| fill 96 px, zooming | curves | 38.91 | 48.35 | |
| fill 96 px, zooming | atlas | 8.33 | 12.46 | |
| fill 300 px, still | curves | 24.87 | 33.99 | |
| fill 300 px, still | atlas | 3.21 | 6.51 | |
| fill 300 px, zooming | curves | 24.50 | 47.30 | |
| fill 300 px, zooming | atlas | 5.01 | 6.30 | |
| canvas title, 25%-800% | curves | 16.85 | 59.79 | 22 glyphs cached at 25%, 22 after the sweep |
| canvas title, turned 0° | curves | 6.90 | 10.22 | |
| canvas title, turned 30° | curves | 7.53 | 9.70 | |
| canvas title, turned 90° | curves | 5.95 | 7.95 | |

| Canvas, 3,000 children | Input ms | List ms | Draw ms | Worst ms | Items drawn |
|---|---:|---:|---:|---:|---|
| panning | 3.90 | 1.35 | 10.97 | 43.42 | 646-699 |
| zooming | 1.90 | 1.07 | 9.42 | 14.86 | 290-646 |

What these already show:

- Zooming adds nothing to the curve cache, by size or through a transform.
- Culling keeps a frame to the few hundred items in view out of 3,000.
- The CPU side of a canvas frame (input and draw list) is 3 to 5 ms here. The
  input's share is mostly walking the window to find what's under the pointer;
  the Pi's slower cores will show whether that needs a spatial index.

## Results on the Pi 4

Pi 4 (V3D 4.2.14.0, Vulkan), 1920x1080, 60 frames a row, compositor stopped,
ondemand governor up to 1500 MHz, 47 to 49 °C, no under-voltage. slug-bench at
4d4370afddfc (main after #328), kernel 6.12.47-v8, run with
`tools/pi-slug-bench 192.168.86.51` (170 s with the build). Run 1 of 2 below;
run 2 agreed within about 2% everywhere.

| Scene | Way | Mean ms | Worst ms | Note |
|---|---|---:|---:|---|
| title, zooming 25%-800% | curves | 38.68 | 96.46 | 6 glyphs cached at 25%, 6 after the sweep (384 KB of textures) |
| title, zooming 25%-200% | atlas | 8.99 | 36.77 | |
| title 300 px, still | curves | 15.87 | 16.04 | |
| title 300 px, still | atlas | 3.47 | 3.61 | |
| fill 48 px, still | curves | 107.15 | 117.63 | |
| fill 48 px, still | atlas | 7.43 | 7.73 | |
| fill 48 px, zooming | curves | 118.88 | 132.23 | |
| fill 48 px, zooming | atlas | 57.77 | 78.42 | |
| fill 96 px, still | curves | 83.99 | 139.67 | |
| fill 96 px, still | atlas | 6.10 | 6.49 | |
| fill 96 px, zooming | curves | 87.04 | 100.86 | |
| fill 96 px, zooming | atlas | 49.87 | 67.17 | |
| fill 300 px, still | curves | 58.66 | 92.03 | |
| fill 300 px, still | atlas | 5.62 | 5.88 | |
| fill 300 px, zooming | curves | 56.68 | 62.56 | |
| fill 300 px, zooming | atlas | 28.64 | 37.23 | |
| canvas title, 25%-800% | curves | 39.81 | 98.52 | 22 glyphs cached at 25%, 22 after the sweep |
| canvas title, turned 0° | curves | 16.65 | 35.98 | |
| canvas title, turned 30° | curves | 16.52 | 16.67 | |
| canvas title, turned 90° | curves | 15.13 | 15.26 | |

| Canvas, 3,000 children | Input ms | List ms | Draw ms | Worst ms | Items drawn |
|---|---:|---:|---:|---:|---|
| panning | 20.70 | 7.55 | 25.22 | 57.81 | 646-699 |
| zooming | 10.48 | 6.55 | 24.57 | 43.21 | 290-646 |

The full report is `image/output/reports/slug-bench-192.168.86.51-20261207-131741.md`
on the machine that ran it.

Answers to the questions:

1. **A screen of large text costs 57 to 119 ms by curves**: 3.5 to 7 times a
   60 fps frame, at every size. The atlas draws the same still screens in 5.6
   to 7.4 ms. Even one still 300 px title by curves (15.9 ms) uses up nearly a
   whole frame, against 3.5 ms by the atlas.
2. **48 px is far too low a threshold, and no size balances.** Still, curves
   cost 14 times the atlas at 48 px, 14 times at 96 px and 10 times at 300 px:
   the two never meet. Only while text zooms do they come closer (2 times at
   300 px), because the atlas rasterizes every new size again. On this GPU,
   curves pay for themselves only where the atlas can't go: turned text, text
   zoomed past what the atlas holds, and text changing size every frame.
3. **Zooming adds nothing to the cache**, by size (6 and 6) or through a
   canvas's transform (22 and 22), as on llvmpipe.
4. **A canvas of 3,000 children doesn't pan smoothly yet**: about 54 ms a frame
   (18 fps), worst 58 ms. Drawing the 650 or so items left after culling is
   25 ms; the CPU side is the rest. Finding what's under the pointer (input,
   21 ms panning) walks every node in the window, and building the draw list
   (7.5 ms) walks every child before culling; both grow with children, not
   with what's drawn.

What to do next, by the table in [Reading the results](#reading-the-results):

- **The curve fragment shader is the cost.** A single title costing 12 ms more
  than the atlas points at per-pixel work, not at glyph counts. Profile it on
  the V3D first: how many curves each band makes a pixel test, whether the band
  count should follow the glyph's size on screen, and whether the texel fetches
  (two textures, dependent reads) are what the V3D is slow at.
- **Until then, raise `curves::THRESHOLD`** well above 48 px for upright, still
  text (or draw upright text by the atlas at any size it can hold), keeping
  curves for turned and zoomed text. Change Type Lab's copy of the threshold
  with it (its test checks they match).
- **Canvases need a spatial index** for hit testing and culling, so input and
  the draw list cost what's on screen rather than what's in the window.


## Canvas split, 2026-12-20 (#97)

Where the ~25 ms of drawing a panning canvas goes. The canvas scene gained
variants with the same 60-wide grid and 3,000 children: all rects, all labels,
mixed with labels that draw, and mixed at zoom 1 instead of 0.5. Each row also
gives the quads, text items and curve glyphs a frame drew (from `FrameStats`,
which now counts curve instances), and the pixels the quad and backdrop shaders
ran on over the screen's ("shaded").

**The scene's labels never drew.** A canvas doesn't lay its children out, and
the labels have a `w` but no `h`, so each is 0 px tall and draws nothing. The
"3,000 children" rows here, in #353 and above were all rects and window: 7 texts
(the window's chrome) and 0 curve glyphs. That scene is kept as it was so the
numbers compare; the "text" rows give the same labels `h: 24`. The same is
true of any app's canvas: a label in one needs a height or it shows nothing.

Pi 4 (V3D 4.2.14.0, Vulkan), 1920x1080, 60 frames a row, compositor stopped,
ondemand up to 1500 MHz, v3d 550 MHz, 52 to 55 °C, no under-voltage, kernel
6.18.65-v8. slug-bench at 90cfa6f6 (this branch before the encode/GPU split
columns), run with `tools/pi-slug-bench 192.168.86.51`. Run 2 of 2 below; run 1
agreed within 1%. Times in ms.

| Canvas, 3,000 children | Input | List | Draw | Worst | Items drawn | Quads | Texts | Curve glyphs | Shaded |
|---|---:|---:|---:|---:|---|---:|---:|---:|---:|
| as before (labels empty), panning | 15.08 | 2.75 | 23.17 | 46.54 | 647-700 | 564 | 7 | 0 | 1.65x |
| as before (labels empty), zooming | 3.10 | 3.41 | 23.33 | 33.18 | 291-647 | 389 | 7 | 0 | 3.06x |
| rects, panning | 15.46 | 2.74 | 24.57 | 45.39 | 647-700 | 625 | 7 | 0 | 1.71x |
| rects, zooming | 3.18 | 3.35 | 24.57 | 36.21 | 293-647 | 430 | 7 | 0 | 3.25x |
| labels, panning | 14.54 | 2.89 | 58.22 | 80.71 | 647-700 | 27 | 538 | 4,011 | 1.06x |
| labels, zooming | 2.85 | 3.85 | 50.36 | 69.97 | 272-647 | 27 | 362 | 2,470 | 1.06x |
| text (mixed, labels drawn), panning | 15.74 | 2.85 | 28.71 | 50.39 | 647-700 | 564 | 61 | 411 | 1.65x |
| text, zooming | 3.07 | 3.37 | 27.69 | 41.12 | 291-647 | 389 | 42 | 246 | 3.06x |
| zoom 1 (labels empty), panning | 5.55 | 1.51 | 22.46 | 30.96 | 190-218 | 184 | 7 | 0 | 2.35x |
| zoom 1 (labels empty), zooming | 0.99 | 1.23 | 22.31 | 25.98 | 103-190 | 131 | 7 | 0 | 2.92x |
| text, zoom 1, panning | 5.53 | 1.51 | 24.81 | 33.46 | 190-218 | 184 | 18 | 82 | 2.35x |
| text, zoom 1, zooming | 1.02 | 1.26 | 24.71 | 29.53 | 104-190 | 131 | 16 | 64 | 2.92x |

The first run (before the labels were fixed, same build otherwise) also had
the window with the empty labels and no rects: **9.83 ms** to draw, 27 quads,
1.06x shaded. The full reports are
`image/output/reports/slug-bench-192.168.86.51-20261219-234302.md` (first) and
`…-20261220-005555.md` (second) on the machine that ran them.

What it shows:

1. **The 23 ms measured so far is rects and the window, not text.** Rects only
   draw in 24.6 ms; the window with nothing in its canvas, 9.8 ms. So ~600
   rounded rects cost ~15 ms, and the window alone already takes ~60% of a
   60 fps frame.
2. **Rect cost follows neither count nor covered pixels alone.** At zoom 1
   there are 3.4 times fewer rects covering more of the screen (2.35x shaded
   against 1.71x), and drawing takes 22.5 ms against 24.6. Zooming rows shade
   nearly twice the pixels of panning rows in the same time. A per-frame floor
   (the window, at ~10 ms) plus a per-rect cost (~15 µs each at zoom 0.5) fits
   panning; this run can't say how much of either is the renderer's CPU
   encoding and how much the GPU: the draw column holds both. slug-bench now
   prints that split (encode and gpu columns) for the next run.
3. **Labels that draw cost ~12 µs a curve glyph.** Inside a canvas, text goes
   through its transform and so is drawn from its curves at any size. The
   real mixed scene's 411 glyphs add 5.5 ms (28.7 against 23.2); all labels,
   4,011 glyphs, take 58 ms. At this scene's 10% labels, curves are a fifth of
   the drawing; a canvas of mostly text would be curve-bound.
4. **Input is 15 ms of a pan frame** in every variant at zoom 0.5 and 5.5 ms at
   zoom 1 (fewer children on screen): hit testing still costs about what's in
   view. With list (2.8 ms) and draw, a real pan frame is ~47 ms (21 fps).

What it points to, for #97: drawing ~650 items again each pan frame can't fit
16.7 ms on this GPU even without text (window floor ~10 ms, rects ~15 ms).
Keeping the canvas's pixels and moving them while it pans (step 3 of the plan
in #97) avoids all three costs during the gesture; drawing transformed-but-
upright canvas text from the atlas would cut the text share, but not the rest.
Next, the encode/gpu split says whether the per-rect cost is the CPU or the GPU.

## Canvas pixel cache, 2026-12-20 (#97 step 3)

A canvas with 64 or more children can now be shown from a picture of its
children kept between frames (`crates/compositor/src/canvas_cache.rs`): a pan
draws only the strips it brings into view, a pinch shows the picture scaled
until the zoom settles (150 ms) or drifts past 2x, and changes are found by
comparing the canvas's items with those the picture was drawn from. slug-bench
draws the old rows with it off and adds rows marked "kept" with it on;
"redrawn" is the items drawn into the picture a frame, "settle" the one frame
that draws it sharp after a pinch. The "before" run is main at 0c594b92,
which gives the CPU/GPU split (encode, gpu) of the old path that the last
section asked for.

Pi 4, 1920x1080, 60 frames a row, compositor stopped, ondemand up to 1500 MHz,
v3d 550 MHz, 51 to 54 °C, no under-voltage, 6.18.65-v8. Run 2 of 2 each; run 1
agreed within 1%. Times in ms; 60 fps is 16.67 ms.

| Canvas, 3,000 children | Input | List | Draw | Encode | GPU | Worst | Quads | Shaded | Redrawn |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| main, rects, panning | 15.34 | 2.81 | 24.49 | 1.75 | 22.74 | 44.90 | 625 | 1.71x | |
| main, rects, zooming | 3.16 | 3.42 | 24.43 | 2.29 | 22.14 | 35.71 | 430 | 3.25x | |
| main, text, panning | 15.85 | 2.89 | 28.72 | 2.52 | 26.19 | 49.89 | 564 | 1.65x | |
| main, text, zooming | 3.18 | 3.57 | 27.60 | 3.00 | 24.60 | 40.84 | 389 | 3.06x | |
| branch, rects, panning, cache off | 6.88 | 4.27 | 24.86 | 2.09 | 22.77 | 38.12 | 625 | 1.71x | |
| branch, text, panning, cache off | 6.65 | 4.36 | 29.06 | 2.81 | 26.25 | 42.37 | 564 | 1.65x | |
| **kept, rects, panning** | 6.71 | 3.97 | 29.22 | 5.22 | 23.99 | 64.81 | 83 | 1.06x | 56 |
| **kept, rects, zooming** | 3.11 | 3.78 | 26.11 | 4.29 | 21.81 | 45.98 | 58 | 1.06x | 31 |
| kept, rects, settle (one frame) | | | 52.33 | | | | | | 286 |
| **kept, text, panning** | 6.70 | 4.09 | 29.50 | 5.20 | 24.29 | 50.84 | 78 | 1.06x | 84 |
| **kept, text, zooming** | 3.10 | 3.72 | 26.43 | 4.52 | 21.91 | 47.08 | 54 | 1.06x | 49 |
| kept, text, settle (one frame) | | | 56.12 | | | | | | 261 |
| kept, labels, panning | 5.31 | 4.29 | 31.36 | 6.97 | 24.38 | 50.15 | 27 | 1.06x | 355 |
| main, labels, panning | 14.39 | 2.85 | 58.33 | 7.27 | 51.06 | 82.62 | 27 | 1.06x | |
| kept, text, zoom 1, panning | 3.58 | 1.83 | 30.02 | 5.89 | 24.13 | 46.29 | 52 | 1.12x | 41 |
| main, text, zoom 1, panning | 5.50 | 1.51 | 24.71 | 2.28 | 22.42 | 34.00 | 184 | 2.35x | |

Reports: `image/output/reports/slug-bench-192.168.86.51-20261220-053120.md`
(main) and `…-20261220-052511.md` (branch) on the machine that ran them.

What it shows:

1. **The old path is GPU-bound, and not by geometry.** Of main's 24.5 ms for
   rects, 22.7 ms is waiting for the GPU; encoding is 1.75 ms. At zoom 1, a
   third of the rects take the same GPU time (22.4 ms). The GPU time follows
   the pixels filled, about 10 ms per screenful at 1080p (the window alone,
   1.06x shaded, drew in 9.8 ms in the last section).
2. **The cache removes the geometry but not the fill, so it doesn't help on
   the Pi.** Kept frames draw 7x fewer quads and shade 1.06x of the screen
   instead of 1.71x, yet the GPU still takes ~22 to 24 ms: putting a
   screen-sized picture on screen over the canvas's own background costs about
   what the rects did. Panning with the cache is 29.2 ms against 24.9 without:
   encoding goes up ~3 ms (each strip is its own pass and submit). It wins
   only where the old path was curve-bound: all labels pan in 31.4 ms against
   58.3.
3. **Input is fixed: 15.3 → 6.7 ms a pan frame.** A wheel event hit-tested
   every child for a surface under the pointer (with no surfaces open) and
   again for a table row to hover, each walking all 3,000 children. Both are
   skipped when they can't find anything. The rest (6.7 ms) is the wheel's own
   walk of the paint order to find what scrolls; zooming, which has only that
   walk, takes 3.1 ms.
4. **The list costs ~1.2 ms more on the branch** (4.0 against 2.8): canvas
   layers carry their mark, and the window's layers split there.
5. **A settle costs one frame of 52 to 84 ms** (the picture, ~1.7 screens,
   drawn whole), and the worst pan frame rose to 65 ms: the picture's second
   texture is made the first time the view reaches the picture's edge.

So #97's done-when isn't met on the Pi: a frame where only the view changed
now builds no new geometry, but it still fills the screen about twice, and
that is what costs. Ways on, cheapest first: draw the canvas's background into
the picture and skip the quad under it (≈ one screenful less, ~10 ms); show
the picture without the image shader's rounded-corner and filtering work when
it's unscaled (a straight copy); or put the canvas on a KMS plane and move it
with no GPU work at all (as the desktop background plane does, #108).

Mid-zoom shots (Mac, same renderer): [drawn whole](images/canvas-cache/before-mid-zoom.png),
[picture scaled](images/canvas-cache/after-mid-zoom.png),
[settled](images/canvas-cache/after-settled.png).
