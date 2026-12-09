# Pi 4 test plan: where a repaint's time goes

**Status:** written 2026-12-03. The bench runs on the Mac (`--no-display`), its
Linux code passes clippy in the build VM, and `tools/pi-draw-bench` ran end to end
against a QEMU guest (the scanout sections skipped there, as lavapipe can't import
dma-bufs). Run on the Pi 4 2026-12-04; results at the end.

## Question

A repaint takes at least ~13 ms on the Pi 4 at 3440x1440, however little changed.
Why, and what would bring it down?

The suspects, from reading the code:

1. **Every pass touches every tile.** V3D is a tiled GPU: for each tile in a render
   pass it loads the target's pixels into on-chip memory, draws, and stores them
   back. Partial frames load (`LoadOp::Load`, `render.rs`) and limit drawing with
   scissors, but a scissor doesn't stop a tile being loaded and stored. Which tiles
   a pass covers is its Vulkan `renderArea`, and wgpu always makes that the whole
   attachment (`wgpu-hal` 30, `vulkan/command.rs`). So a one-character repaint
   moves ~20 MB in and ~20 MB out.
2. **The CPU and GPU take turns.** `Offscreen::render_to` submits and then waits
   for the GPU; a frame costs encode plus GPU, never the larger of the two.
3. **Encoding costs ~8 ms whatever the size** (docs/pi4-plane-scaling-test.md).
4. **The scanout buffers are linear**, which V3D writes less efficiently than its
   own tiled layout.

## The bench

`kms-probe --bench` (spikes/kms-probe/src/bench.rs) answers all of these in one run
of a few minutes, with the compositor stopped and one scanout buffer on screen
throughout (so the display's reads compete for memory as they do in use):

| Section | What it times | The question |
|---|---|---|
| floor | Whole-screen passes with nothing or almost nothing drawn: clear, load, load + a 64x64 draw, full-screen draws; into the linear scanout buffer and a GPU-owned tiled texture; and an empty submit | Is there a fixed cost per pass, how big, and is it memory traffic (GB/s near the bus's limit)? Does linear cost more than tiled? |
| rect | One rectangle (64² to the whole screen) repainted by today's method (whole-screen pass, scissor), by an **alias** (the rectangle of the scanout buffer imported as its own render target, so the pass covers only its tiles), and by a **scratch texture + copy** | Does the cost follow the rectangle with an alias or a copy, where today's doesn't? Which is cheaper? |
| alias-check | The CPU fills a buffer, the GPU paints a rectangle red by alias and by copy, the CPU reads the corners and the pixels just outside; aligned, 16-aligned and unaligned positions | Does v3dv accept an import that starts partway into a buffer, and draw exactly where it should? |
| scene | The real renderer and demo desktop (0 and 20 windows) with one damage rectangle of each size, split into draw list, encode and GPU | The same floor in the real renderer, and how much of a frame is CPU |
| complexity | Full frames with 0–40 windows; 20 windows animated (text reshaped every frame), full and with region damage | What a window costs the CPU and the GPU |
| pipeline | The animated desktop into two buffers, serial (as today) and overlapped (encode the next frame while the GPU draws) | How much overlapping would save |
| memory | CPU copy, CPU fill of a scanout buffer, GPU upload, in MB/s | The bus's limits, to read the GPU numbers against |

Every case runs 5 warm-up frames, then 60 timed (`--frames N` to change). The
report is Markdown; `--json PATH` writes every number too.

## Running it

Needs the Pi's exclusive lease. From this branch's worktree:

```
tools/pi-claim 192.168.86.51 "draw bench, compositor stopped ~5 min"
tools/pi-draw-bench 192.168.86.51
tools/pi-release 192.168.86.51
```

`tools/pi-draw-bench` builds kms-probe in the build VM, pushes it to
`/data/<branch>/bin/kms-probe` (leaving `/opt/idealos/bin` alone), stops the
compositor, runs the bench twice (`--runs N`), restores the session config and
restarts session, and saves `image/output/reports/draw-bench-<host>-<time>.md`
plus each run's JSON beside it. It records the clocks, temperature, throttling
and load before and after each run. `--only floor,rect` runs some sections; a
QEMU guest (`localhost 2223`) checks the script itself but gives no Pi numbers
(lavapipe can't import dma-bufs, so the scanout sections are skipped).

It leaves `/data/<branch>/bin/kms-probe` and `/data/<branch>/draw-bench/` on the Pi.

## Reading the results

| If… | Then… |
|---|---|
| floor: load ≈ 13 ms, clear ≈ 7–8 ms, and the 64x64 draw adds nothing | Suspect 1 is confirmed: the floor is tile load/store of the whole screen |
| floor: GB/s for clear/load is near memory's CPU-fill MB/s | The floor is memory bandwidth; only touching fewer tiles helps |
| floor: tiled texture much faster than linear | Rendering tiled and copying (or tiled scanout, if vc4 allows it) would help every frame |
| rect: alias time follows the rectangle (64² ≪ 1 ms) and alias-check says ok at the positions damage produces | Render damage through aliases: smallest change, no copy. Check which alignments pass and round damage out to them |
| rect: alias fails to import, or alias-check fails unaligned | Use scratch + copy if its time follows the rectangle; or round damage out to the alignment that passes |
| rect: neither follows the rectangle | v3dv covers every tile regardless; next step is a raw-Vulkan pass with our own `renderArea`, or a wgpu-hal patch |
| scene: encode is most of a small repaint | CPU work comes first: profile `draw_list` and the text preparation |
| pipeline: overlapped ≪ serial | Overlap in the compositor too: submit, flip on the fence, encode the next frame meanwhile |
| complexity: GPU grows with windows on full frames, not pixels | Per-draw cost (pipeline/bind group changes per layer) is worth cutting |

## Results

Run 2026-12-04 on the Pi 4 at 192.168.86.51 (3440x1440 @ 60 Hz, V3DV Mesa 26.1.8,
kms-probe 8ce1aa879fc3), two runs of 60 frames a case; the runs agree within ~2%.
40–44 °C, no under-voltage. Report:
`image/output/reports/draw-bench-192.168.86.51-20261204-012033.md` (not in git; also
on the Pi in `/data/claude-drawing-performance-032882/draw-bench/`). p50s below.

**The floor is whole-screen tile load/store, and it is memory bandwidth.** Suspect
1 is confirmed.

| Whole-screen pass | GPU | GB/s |
|---|---|---|
| empty submit + wait | 0.15 ms | |
| clear | 5.5 ms | 3.6 |
| load | 11.5 ms | 3.4 |
| load + one 64x64 draw | 11.5 ms | 3.4 |
| clear + one full-screen draw | 10.5 ms | |
| load + one full-screen draw | 16.4 ms | |

A load costs exactly twice a clear (read + write vs write), both at ~3.5 GB/s, and
the 64x64 draw adds nothing. The GPU writes ~3.5 GB/s, faster than the CPU fills a
scanout buffer (1.3 GB/s); a plain CPU copy does 2.4 GB/s. A full-screen draw costs
~5 ms on top, the same again as the store. **Linear vs tiled makes no difference**
(within 2%), so suspect 4 is cleared.

**Aliases fix it.** Repainting one rectangle (GPU, p50):

| Rectangle | Today | Alias: clear | Alias: load + draw | Scratch + copy |
|---|---|---|---|---|
| 64x64 | 11.7 ms | 0.49 ms | 0.53 ms | 1.0 ms |
| 256x256 | 11.8 ms | 0.56 ms | 0.75 ms | 1.2 ms |
| 512x512 | 12.0 ms | 0.78 ms | 1.4 ms | 1.9 ms |
| 1024x768 | 12.4 ms | 1.3 ms | 3.0 ms | 4.0 ms |
| half screen | 14.1 ms | 3.1 ms | 8.5 ms | 14.0 ms |
| whole screen | 16.5 ms | 5.6 ms | 16.5 ms | 21.6 ms |

An alias's cost follows its area, with ~0.5 ms fixed: a small repaint is **~20x
cheaper**. Scratch + copy also follows the area but costs about twice as much, and
more than today's method from half the screen up.

**Alignment.** v3dv accepts an alias whose start is 64-byte aligned and refuses one
that isn't ("Unexpected error variant" at import), whatever its size:

| Rectangle | Offset | Alias | Copy |
|---|---|---|---|
| 128x64 at (0,0) | 0 | ok | ok |
| 128x64 at (64,64) | 880896 | ok | ok |
| 100x50 at (16,8) | 110144 (64-aligned) | ok | ok |
| 100x50 at (13,7) | 96372 | import refused | ok |
| 61x33 at (1,1) | 13764 | import refused | ok |

With the 13760-byte pitch (itself a multiple of 64), any rectangle whose x is a
multiple of 16 imports. Every accepted alias drew exactly into its rectangle,
corners in and neighbours untouched. Whether x divisible by 4 (16-byte aligned)
also works isn't covered.

**The real renderer has the same floor, and CPU on top.** With 0 windows a 64x64
damage frame is 0.7 ms encode + 11.6 ms GPU. With 20 windows:

| Damage | Draw list | Encode | GPU | Whole | Quads |
|---|---|---|---|---|---|
| 64x64 | 1.7 ms | 3.4 ms | 12.3 ms | 17.4 ms | 189 |
| 256x256 | 1.7 ms | 6.2 ms | 13.7 ms | 21.7 ms | 409 |
| 512x512 | 1.6 ms | 9.4 ms | 16.0 ms | 27.0 ms | 729 |
| whole screen (load) | 1.3 ms | 8.4 ms | 25.7 ms | 35.5 ms | 771 |
| none (full frame, clear) | 1.3 ms | 8.4 ms | 19.5 ms | 29.2 ms | 771 |

- Encoding grows with what is drawn: a 64x64 damage still draws 189 quads and 35
  texts, so the damage culling lets through far more than overlaps the rectangle.
  Encode is ~0.5 ms a window on full frames (complexity: 0.8 ms at 0 windows, 10.3
  at 20, 22.4 at 40).
- Full-screen damage loads and is 6 ms slower than a full frame that clears: whole-
  screen damage should be drawn as a full frame.
- GPU cost per window on full frames is ~0.3 ms (13.5 ms at 0 windows, 19.8 at 20,
  26.3 at 40).

**Overlapping CPU and GPU saves ~40%.** Animated 20-window desktop: region damage
24.7 → 14.9 ms a frame (40 → 67 fps), full frames 34.1 → 18.4 ms (29 → 54 fps).

**Uploads are slow.** `write_texture` into a tiled texture runs at 265 MB/s, 75 ms
for one screen. Worth knowing for shm client surfaces.

### What to do, in order

1. **Render damage through aliases of the scanout buffer**, with each damage
   rectangle's x rounded down to a multiple of 16 (and its width out to match).
   A small repaint's GPU time goes from ~11.7 ms to ~0.5 ms. Whole-screen damage
   becomes a clear-based full frame.
2. **Cull the draw list to the damage** so encode follows the rectangle, not the
   scene (189 quads for a 64x64 damage today).
3. **Overlap encode with the GPU**: submit, flip on the fence, encode the next
   frame meanwhile (~40% off animated frames).
4. Later: per-window encode and GPU cost, and the upload path.

## After: the compositor draws damage through aliases

Step 1 above, done on branch `kms-alias-damage` (2026-12-04). With direct scanout the
KMS backend now draws a partial frame through aliases of the back buffer
(`crates/compositor/src/alias.rs`, `backend/kms/aliases.rs`): each damage rectangle's
x rounded down to a multiple of 16, rectangles that then overlap merged, each alias
cleared and drawn whole, the viewport moved to its corner, and `Globals.origin`
telling the shaders that shade from a pixel's position (corners, gradients, dither)
where the alias sits on the frame. Buffered windows composite into each alias the
same way. More than 60% of the screen after rounding is a whole frame (clear).
An alias that fails to import draws that frame with scissors on the whole
buffer; after 8 refusals aliases go off, logged once. (Tall rectangles reaching
the bottom of the screen were refused until the scanout buffers got 64 rows
past the frame: `ALIAS_SLACK_ROWS`.) `--damage-alias off` does that from the
start, to compare.

Scene section, same run, today's path against aliases (GPU p50; report
`image/output/reports/draw-bench-192.168.86.51-20261204-015204.md`):

| Windows | Damage | Today: GPU | Alias: GPU | Today: whole | Alias: whole |
|---|---|---|---|---|---|
| 0 | 64x64 | 11.62 ms | 0.52 ms | 12.33 ms | 1.32 ms |
| 0 | 256x256 | 11.70 ms | 0.70 ms | 12.39 ms | 1.51 ms |
| 0 | 512x512 | 12.11 ms | 1.32 ms | 12.79 ms | 2.14 ms |
| 0 | 1024x768 | 13.20 ms | 2.95 ms | 13.90 ms | 3.77 ms |
| 0 | half screen | 17.15 ms | 8.71 ms | 18.26 ms | 10.00 ms |
| 20 | 64x64 | 12.41 ms | 1.40 ms | 17.53 ms | 6.72 ms |
| 20 | 256x256 | 13.70 ms | 2.69 ms | 20.83 ms | 9.99 ms |
| 20 | 512x512 | 16.29 ms | 5.49 ms | 27.29 ms | 16.73 ms |

Importing an alias takes 0.06–0.11 ms. The compositor keeps the 32 last used, by
buffer and rectangle anyway: the clock and the frame-time readout damage the same
rectangles each second (18 imported and 26 reused in its first 30 s). With 20
windows an alias still draws every quad the damage culling lets through (step 2).

The live session (buffered windows, as the Pi is set up), the frame-time readout
for the once-a-second clock and readout repaint: 5.8–8.3 ms a frame with aliases,
17.8–19.4 ms with `--damage-alias off`. A dump of the scanout buffer after aliased
frames matched `tools/pi-shot` everywhere but the readout's own text, to within
±1 per channel (the screenshot renders RGBA offscreen, the display BGRA).

## After: culling to the damage

Step 2, on branch `damage-culling` (2026-12-04). A partial frame used to cull whole
layers: a layer touching the damage prepared all its quads, images and texts. Now
`Renderer::draw_to` culls each item against the frame's damage rectangles (each
alias's, through aliases). A quad outside them is neither drawn nor an occluder (what
it would hide is outside them too). Quad pieces are cut to them. Texts and images
are skipped when outside them or wholly under opaque quads of layers in front; a
skipped text keeps its shaping cached. A drawn text's glyphon bounds are cut to the
damage, so glyphon lays out only the lines in it. Full frames skip hidden text too.

Scene section, 20 windows, through aliases (report
`image/output/reports/draw-bench-192.168.86.51-20261204-023812.md`, against the
alias-only run above):

| Damage | Quads | Texts | Encode | GPU | Whole |
|---|---|---|---|---|---|
| 64x64 | 189 → 7 | 35 → 3 | 3.50 → 1.87 ms | 1.40 → 0.77 ms | 6.72 → 4.39 ms |
| 256x256 | 409 → 108 | 77 → 15 | 5.71 → 3.76 ms | 2.69 → 1.81 ms | 9.99 → 7.46 ms |
| 512x512 | 729 → 388 | 133 → 63 | 9.64 → 8.10 ms | 5.49 → 4.35 ms | 16.73 → 14.22 ms |
| full frame | 771 | 142 → 106 | 10.11 → 9.59 ms | 22.96 → 22.36 ms | 34.67 → 33.36 ms |

What's left of a small repaint: building the draw list (1.7 ms with 20 windows,
not culled: the scene builds it whole) and encode's floor (0.65 ms with nothing
drawn). Overlapping encode with the GPU (step 3) is next.
