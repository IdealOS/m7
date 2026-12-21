# Pi 4: where the curve shader's time goes

Follows [pi4-curve-text-bench.md](pi4-curve-text-bench.md). That bench showed
large text drawn from curves costing 10 to 14 times the glyph atlas on the Pi 4
when still. This note profiles the shader (`slug-bench --probe`), records what
changed because of it, and times paths and strokes for the first time.

Every run: Raspberry Pi 4, V3D 4.2 (Vulkan), 1920x1080, 60 frames a row, two
runs each within about 2% of each other, 43-53 C, no under-voltage. Numbers
are mean ms a frame, from the second run.

## How to run

    tools/pi-slug-bench 192.168.86.51 --probe   # the shader variants below
    tools/pi-slug-bench 192.168.86.51           # the full bench, now with shapes

`--probe` draws each scene from curves with parts of the shader left out
(`PROBE` in `curves.wgsl`, set when the pipeline is built) and with glyphs cut
into more or fewer bands:

| Variant | What it draws |
|---|---|
| normal | as drawn |
| boxes only | each glyph's box filled, no curves: what rasterizing the quads costs |
| both rays | both rays at every pixel (as before this change) |
| one ray | only the horizontal ray: what the second ray costs |
| bands ×N | N times the usual bands each way |

## Profile, before any change

Commit be4795a (bands: one per square root of a glyph's curves, at most 16).

| Scene | normal | boxes only | one ray | bands ×0.5 | bands ×2 | bands ×4 | one ray, ×4 |
|---|---:|---:|---:|---:|---:|---:|---:|
| title 300 px | 16.41 | 3.78 | 10.06 | 20.62 | 14.61 | 13.59 | 8.45 |
| fill 48 px | 107.81 | 8.03 | 59.88 | 130.87 | 93.44 | 86.24 | 48.86 |
| fill 96 px | 83.24 | 5.67 | 45.68 | 102.31 | 72.37 | 67.00 | 37.35 |
| fill 300 px | 58.32 | 4.86 | 31.79 | 72.58 | 50.23 | 45.98 | 25.53 |

What it says:

- **The curve maths is nearly all of it.** Filling the boxes alone is 5-10% of
  a frame.
- **The second ray is about half.** One ray costs 55-60% of two.
- **More bands help a little.** ×4 is 15-20% quicker (fewer curves a pixel
  tests: 7.3 to 4.4 on average); ×0.5 is 25% slower.
- V3D's compiler (`V3D_DEBUG=shaderdb`) puts the curve shader at about 440
  instructions, 4 threads, no spills: it isn't short of registers, so the cost
  is the work itself, not latency it can't hide.

## What changed

1. **The threshold went from 48 to 256 physical px.** The atlas is cheaper at
   every size measured, even 300 px still (5.8 against 52 ms for a screenful)
   and zooming (27 against 50 ms). Past 256 px each glyph's bitmap gets big and
   every new size is a slow first frame, so curves take over there. Transformed
   and outlined text still draw from curves at any size.
2. **The second ray is cast only near an edge.** Away from every curve the
   upward ray counts the same whole winding number as the first, and the first
   ray's band holds every curve that could be within half a pixel. So the first
   loop notes whether one is, and the second runs only then. Bands take in
   curves 1/128 em past their edges so that holds near a band's edge from 64 px
   up. A test (`skipping_the_second_ray_away_from_edges_changes_no_pixel`)
   checks it changes no pixel.
3. **Four times the bands** for glyphs and paths (at most 64 each way).
4. One reciprocal per root solve instead of two divides.

## After 2 and 4 (commit 2123be4, bands still at ×1)

| Scene | normal | both rays | one ray | bands ×2 | bands ×4 |
|---|---:|---:|---:|---:|---:|
| title 300 px | 15.05 | 17.81 | 10.20 | 13.63 | 12.83 |
| fill 48 px | 113.92 | 118.56 | 60.85 | 99.62 | 95.70 |
| fill 96 px | 82.37 | 92.29 | 46.95 | 72.08 | 68.33 |
| fill 300 px | 51.51 | 64.85 | 32.73 | 45.41 | 42.58 |
| shapes 96 px, filled | 106.58 | 117.93 | 58.39 | (paths: no change) | |
| shapes 96 px, stroked | 210.95 | 228.70 | 112.72 | | |

The skip saves 16-21% on large text but only 4-10% on small text and on
shapes: there, most groups of pixels the GPU shades together have one near an
edge, and the whole group then casts both rays. With bands ×4 on top (change 3,
now the default) a screen of 300 px text is about 42 ms, down from 58.

Shapes are new to the bench: the screen tiled with a star, a ring and a leaf,
filled or stroked (6 path units, round joins). The probe's band variants only
reach glyphs, so the shape rows above don't change with them.

| Shapes, full bench | still | zooming |
|---|---:|---:|
| 96 px filled | 106.51 | 107.70 |
| 96 px stroked | 211.00 | 217.38 |
| 300 px filled | 92.73 | 91.85 |
| 300 px stroked | 177.78 | 176.18 |

## What's left

A full screen of curves is still far over a 60 fps frame on the Pi. Making the
per-pixel work cheaper has run out of big steps; the big one left is not doing
it every frame:

- **Draw still curves once, then reuse the pixels** (done: see "Still curves kept as
  pixels" in pi4-curve-text-bench.md). While a title or a shape
  isn't zooming or turning, keep what the curve shader drew (in the glyph atlas
  for text, or a cached texture for a path) and draw that, so still frames cost
  what the atlas does. Curves then run only on frames where the scale changes.
- Strokes cost twice fills because a stroke's outline has twice the curves and
  most of its box is empty. Cutting each path's box into tiles that skip empty
  ones would help both.
- Half-precision curve textures (as Slug's own code uses) would halve what each
  curve read moves; it needs checking against large sizes, where f16's
  precision runs out.
