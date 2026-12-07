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

