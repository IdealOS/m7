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

## Groups with effects, 2026-12-20 (#101)

`tools/pi-slug-bench 192.168.86.51 --groups`: a white 1920x1080 page with four
480x270 groups of overlapping curves, each group drawn into a texture
(`compositor::groups`). "Still" draws the same scene again, "changing" changes
something in every group every frame, so each texture is drawn again. The second of
two runs, which agreed within 0.2 ms:

| | mean ms | worst ms | each group adds, ms | textures |
|---|---|---|---|---|
| no effect, still or changing | 14.2 | 14.7 | | 0 |
| opacity, still or fading | 4.7 | 5.3 | -2.4 | 2.5 MB |
| opacity, changing | 17.5 | 18.3 | 0.8 | 2.5 MB |
| clip path, still | 4.7 | 4.8 | -2.4 | 3.1 MB |
| clip path, changing | 51.5 | 53.3 | 9.3 | 3.1 MB |
| mask by luminance, still | 4.7 | 4.8 | -2.4 | 3.1 MB |
| mask by luminance, changing | 35.2 | 35.7 | 5.3 | 3.1 MB |
| blend (multiply), still | 8.7 | 9.1 | -1.4 | 18.4 MB |
| blend (multiply), changing | 55.9 | 56.3 | 10.4 | 18.4 MB |

- A group that stays the same, or only fades, costs less than no effect at all: its
  curves are drawn once, and each frame after only copies the texture. That's what
  #1128 wants for every still path.
- A clip, mask or blend whose contents change every frame isn't for animating at
  this size: one such group takes 5 to 10 ms of a 16.7 ms frame.

## Still curves kept as pixels, 2026-12-21 (#1128)

A path or glyph drawn the same way twice is now drawn once into a cell of an atlas,
by the same shader, and copied from there (`compositor::stills`). The "kept" rows
are that; "curves" draws them again every frame, as before. slug-bench at
31026dd9, run with `tools/pi-slug-bench 192.168.86.51`; run 2 of 2, 1920x1080, 60
frames a row, kernel 6.18.65-v8, 51 °C. Run 1 agreed within 3%. Means in ms:

| Still | curves | atlas | kept | kept, worst | worst while keeping |
|---|---:|---:|---:|---:|---:|
| title 300 px | 13.5 | 4.0 | 3.6 | 3.8 | 34 |
| title in a canvas, turned 30° | 14.0 | | 3.9 | 4.0 | 17 |
| fill 48 px | 101.2 | 8.5 | 7.7 | 8.0 | 105 |
| fill 96 px | 71.6 | 7.3 | 5.7 | 6.3 | 73 |
| fill 300 px | 45.5 | 6.6 | 4.9 | 5.5 | 54 |
| shapes 26 px, filled (3,108) | 170.4 | | 12.9 | 15.9 | 182 |
| shapes 26 px, stroked (3,108) | 360.3 | | 16.7 | 18.3 | 363 |
| shapes 96 px, filled | 101.9 | | 6.8 | 7.3 | 129 |
| shapes 96 px, stroked | 188.0 | | 7.4 | 8.0 | 218 |
| shapes 300 px, filled | 86.9 | | 6.1 | 6.9 | 117 |
| shapes 300 px, stroked | 147.2 | | 6.6 | 7.3 | 193 |

- **Still curves now cost about what the glyph atlas does.** 3,000 small filled
  shapes fit in a 60 fps frame. 3,000 stroked ones just miss: 16.7 ms on average and
  18.3 at worst.
- **The frame that keeps them is dearer than one by curves**, by up to 46 ms here:
  they're drawn into the atlas, which is made or grown then, besides the frame.
  Large canvases do it 256 at a time, over a few frames.
- **The shapes repeat.** Each has a place of its own within a pixel, from a pattern
  500 long, so the 3,108 shapes are about 1,500 different cells.
- **Zooming is no faster**: every size is new, so everything is drawn by curves (171
  to 175 ms for the filled 26 px shapes). Nor is panning by parts of a pixel (labels:
  58.3 ms, as before). A first version still used the few cells that matched by
  chance there, and switching between the two ways made panning labels 6 ms slower.
- The atlas takes 4 MB, or 16 MB once that's too small, and goes after 600 frames
  without use.

## Zooming from kept curves, 2026-12-21 (#1128)

A canvas being zoomed is now drawn from the cells kept before, scaled with
bilinear filtering, so its shapes and text are a little soft while it moves. A cell
scaled past twice or half its size is drawn again on the way, up to a twelfth of a
frame's area at a time. Once the view has stopped for 40 ms, each frame draws up to
96 more outlines sharp, and the zoom settles when none is soft. An atlas that fills
on the way is drawn from until the next one has everything: 32 MB while there are
two, for half a second or so.

The "pinched" rows zoom from half to twice the size and back in 60 frames, starting
from a canvas at rest. `tools/pi-slug-bench 192.168.86.51 --runs 1`, slug-bench
719775717769; in the two runs before it (with 128 outlines a frame) the zooming
columns agree to 0.4 ms on average and 3 ms at worst. Times in ms:

| Zooming | curves, mean | worst | scaled, mean | worst | frames to sharpen | worst | then |
|---|---:|---:|---:|---:|---:|---:|---:|
| 300 px title | 17.7 | 35.0 | 4.5 | 17.9 | 1 | 9.9 | 7.1 |
| shapes 26 px, filled (3,108) | 120.6 | 166.5 | 12.3 | 21.3 | 34 | 28.0 | 13.4 |
| shapes 26 px, stroked (3,108) | 234.7 | 330.9 | 14.2 | 25.0 | 34 | 32.3 | 16.1 |
| shapes 96 px, filled | 76.4 | 102.5 | 7.1 | 13.7 | 7 | 23.0 | 5.4 |
| shapes 96 px, stroked | 136.4 | 186.5 | 7.8 | 15.7 | 8 | 28.4 | 5.7 |

- **No frame of a zoom is over 33 ms, nor any after it stops.** Drawn sharp all at
  once, as before, the frame it settled in took 42 to 147 ms.
- **3,000 small shapes take about a second to be all sharp.** Small ones are drawn
  sharp in no particular order.
- **Zooming 3,000 labels draws in 18 ms, from 50.** Rects gain nothing, being
  drawn no differently.
- An outline bigger than the frame is never kept, so a title zoomed to 800% is
  still drawn by curves: up to 88 ms a frame ("canvas title, 25%-800%").
- A canvas zoomed before anything of it was kept draws its first frame by curves,
  keeping them as it goes, and is quick from the second. The first frame a big
  drawing shows at all is as slow as ever: up to 360 ms with 3,000 stroked shapes.
- On a display plane of its own ([canvas_plane.rs](../crates/compositor/src/canvas_plane.rs))
  a pinch in scales the plane instead, and the picture is then drawn sharp all at once.
- Panning by parts of a pixel still draws by curves every frame.
