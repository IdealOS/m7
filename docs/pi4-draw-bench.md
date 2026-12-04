# Pi 4 test plan: where a repaint's time goes

**Status:** written 2026-12-03. The bench runs on the Mac (`--no-display`), its
Linux code passes clippy in the build VM, and `tools/pi-draw-bench` ran end to end
against a QEMU guest (the scanout sections skipped there, as lavapipe can't import
dma-bufs). Not yet run on the Pi.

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

Not run yet.
