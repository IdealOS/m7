# Pi 4 test plan: checking the GPU recommendations

**Status:** written 2026-12-07. Nothing here has run yet. Part A uses tools that
already exist (two small changes to the wrapper scripts). Part B needs new bench
sections, specified below, before it can run.

## Question

A research pass on the Pi 4's GPU (V3D 4.2, the HVS display planes, and Mesa
v3dv) ranked ten ways to get more out of it for 2D:
[Pi 4 GPU: getting the most out of V3D for 2D](https://claude.ai/artifact/TDm3waCN5WMWiGyHeZ5TdK).
Two of its numbers were measured earlier: overlapping the CPU and GPU saves about
40% ([pi4-draw-bench.md](pi4-draw-bench.md)), and exact 2x scaling helps
([pi4-plane-scaling-test.md](pi4-plane-scaling-test.md)). The rest are estimates
worked out from hardware figures. This plan measures each estimate on the Pi, so
the list can be re-ranked on real numbers.

| # | Recommendation | Estimate to check | Where |
|---|---|---|---|
| R2 | Repaint only the damaged part of a window's buffer | A small change in a large buffered window costs 5 to 6 ms, because the pass loads and stores the whole buffer | B1 |
| R3 | A texture pool for animations and buffers | Making a texture can stall for up to 200 ms, which lands on an animation's first frame | A2, B2 |
| R4 | Rewrite the blur | The 64-tap disk blur costs tens of ms on a window-sized node | A1, B3 |
| R5 | A per-pixel budget for shaders | About 54 instructions per screen pixel at 3440x1440, 60 fps | A1, B3 |
| R6 | HVS overlay planes for moving windows | Dragging or fading a window on a plane costs almost no GPU time, within the HVS's budget | A4, B4 |
| R7 | Import uploads as dma-bufs | `write_texture` at 265 MB/s is the bottleneck for images and shm surfaces | B5 |
| R8 | Fewer submits and passes | Each extra pass or submit costs 0.2 to 1 ms | B1 |
| R9 | A higher GPU clock | Up to 1.5x on shader-bound work, nothing on load and store | A3 |
| - | Double-buffered tiles (`V3D_DEBUG=db`) | Unknown: Mesa's own results were mixed | A3 |

R1 (overlap the CPU and GPU) and R10 (exact 2x) already have Pi numbers. They
need no new run until they're built.

The curve-text items in the research were handled by
[pi4-curve-shader-profile.md](pi4-curve-shader-profile.md) (#354): shaderdb,
casting the second ray only near an edge, and one reciprocal per solve. They
aren't repeated here.

## Ground rules for every run

- Claim the Pi **exclusively** (`tools/pi-claim 192.168.86.51 "<what>"`) and
  release it afterwards. Everything here times the GPU or restarts `session`.
- Run each bench twice (`--runs 2`, the wrappers' default). Runs that disagree
  by more than about 3% get a third.
- The wrappers record clocks (from debugfs: the image has no `vcgencmd`),
  temperature and throttling before and after each run. A run that throttled,
  or went above 70 °C, doesn't count.
- 3440x1440 at 60 Hz throughout (the test monitor), unless a step says otherwise.
- Copy each report's tables into "Results" below, with the commit and report
  file name, as the other Pi notes do.
- Files go under `/data/<branch>/`, and the notes say what was left on the Pi.

## Part A: runs with what exists today

### Two small changes first

1. **Pass environment variables through the wrappers.** `tools/pi-draw-bench`
   and `tools/pi-slug-bench` hand only arguments to the bench. Add
   `--env NAME=VALUE` (repeatable) to both, exported by
   `pi-draw-bench.remote.sh` before it starts the bench. Steps A1 and A3 need it
   for `V3D_DEBUG` and `MESA_SHADER_CACHE_DISABLE`.
2. **A wrapper for drag-bench.** `drag-bench` (`--animate`, `--buffered`) runs
   headless like slug-bench, but it has no Pi wrapper. Generalize
   `tools/pi-slug-bench` to `tools/pi-bench BIN [args]`, which builds
   `compositor --bin BIN` and runs it the same way, keeping `pi-slug-bench` as a
   thin alias.

### A1. Shader sizes (R4, R5)

Get each pipeline's instruction count, threads and spills from V3D's compiler:

```
tools/pi-bench drag-bench --runs 1 --env V3D_DEBUG=shaderdb --env MESA_SHADER_CACHE_DISABLE=true \
    --size 3440x1440 --desktop real --background snow --frames 30
tools/pi-bench slug-bench --runs 1 --env V3D_DEBUG=shaderdb --env MESA_SHADER_CACHE_DISABLE=true --frames 5
```

The first covers the quad, gradient, border, image, composite, backdrop,
particle and glyphon pipelines. The second covers curves. The built-in effects
build their pipelines only when used, so B3 collects those.

Record one row per shader: stage, instructions, threads, spills and fills, and
TMU (texture) reads. Use the shader's entry point and the `.wgsl` file to tell
them apart.

### A2. Window animations, frame by frame (R3)

Window animations haven't been timed on the Pi yet:

```
tools/pi-bench drag-bench --size 3440x1440 --desktop real --animate --cycles 5
tools/pi-bench drag-bench --size 3440x1440 --desktop real --animate --cycles 5 --buffered
tools/pi-bench drag-bench --size 3440x1440 --windows 20 --animate --cycles 5
```

Record each animation's (minimize, restore, close, open) p50, p95 and worst
frame, plus the peak temporary-texture size drag-bench reports. **Also record the
worst frame of the first cycle on its own**: a texture-creation stall shows up
there and not in later cycles, if wgpu or v3dv reuses the memory.

### A3. GPU clock and double-buffered tiles (R9)

Runs the existing benches at different V3D clocks. It changes the boot
configuration, so it needs the lease for the whole step and a reboot between
clocks.

1. Record the current `v3d` and `core` rates from
   `/sys/kernel/debug/clk/*/clk_rate`, idle and under load (the wrapper does
   this).
2. For `v3d_freq` = 500 (the default), 600 and 750, add the line to
   `config.txt` on the boot partition, reboot, and check the debugfs rate shows
   it under load. Then run:

   ```
   tools/pi-draw-bench 192.168.86.51 --only floor,scene,complexity
   tools/pi-slug-bench 192.168.86.51
   tools/pi-bench drag-bench --size 3440x1440 --desktop real --animate --cycles 3
   ```

3. At 500 MHz only, repeat the draw bench with
   `--env V3D_DEBUG=db` (double-buffered tiles).
4. **Put `config.txt` back as it was** and reboot. Say in the notes that it was
   put back.

750 MHz may need `over_voltage` and cooling to stay stable. If the Pi
throttles or crashes at 750, record that and stop at 600.

### A4. What the planes offer (R6)

`tools/pi-report` already runs `kms-probe --planes` (it lists every plane and
property), so the plane list comes with A1 and A2's lease, without a separate
run:

```
tools/pi-report 192.168.86.51     # needs the exclusive lease: it stops the compositor
```

Record, for the overlay planes this CRTC can use: their count, formats, and
whether they have `alpha`, `pixel blend mode` (and its choices), `zpos` (and its
range) and `rotation`. If `alpha` or premultiplied blending is missing, fading a
window on a plane is out, and B4 only tests dragging.

## Part B: new bench sections, then runs

Each section below goes into `kms-probe --bench` (`spikes/kms-probe/src/bench.rs`),
next to `floor` and `rect`, so `tools/pi-draw-bench --only NAME` runs it with the
compositor stopped and one scanout buffer on screen. Each prints a Markdown table
and writes JSON rows, like the existing sections.

### B1. `layer`: partial redraws in window buffers (R2, R8)

The question is whether a small change in a buffered window costs the window's
whole buffer, as the floor section found for the screen.

For layer buffers of 512x512, 1280x800, 1920x1280 and 2560x1408 (sizes rounded
to `STEP`, as `buffered.rs` makes them), time on the GPU:

| Case | What it does |
|---|---|
| load + 16x24 draw | Today's partial redraw: `LoadOp::Load` on the whole buffer, a caret-sized scissored draw |
| scratch + copy | Draw the caret into a 16x24 (or rounded) scratch texture, then `copy_texture_to_texture` into the buffer |
| alias | The buffer allocated as a dumb buffer and imported, the caret's rectangle (x rounded to 16) as an alias, cleared and drawn whole |
| N passes | 1, 2, 4 and 8 load passes in one submit, to price an extra pass |
| N submits | The same 8 draws as 1, 2, 4 and 8 submits, to price an extra submit |

Then the same in the real renderer: `drag-bench --buffered` gains a `--edit`
scenario that types one character a frame into the front window's text (a large
window, `--desktop real`), and reports the layer-update and composite GPU times
separately.

### B2. `alloc`: what making a texture costs (R3)

For textures of 512x512, 1920x1080 and 3440x1440 in the render format, time
on the CPU: `create_texture` alone; `create_texture` plus the first pass that
clears it; and the same after dropping a texture of the same size (does v3dv
reuse it?). Take 10 of each, and report every sample, not just the median, as
the stall may be rare. Repeat with 20 textures already alive, as when 20 windows
are buffered.

### B3. `effects`: each built-in effect on a window (R4, R5)

Run every effect in `shader::EFFECTS` once on a node of 1000x700 and once at
1920x1080, with their default parameters, over a photo-sized picture. Time GPU
ms for each. Run blur and frosted at radii 6, 20 and 40 too. Print the
`V3D_DEBUG=shaderdb` line for each, when it's set.

So the result points to a fix, add two variants for blur only, written in the
bench and not in `effects/`:

- the same 64-tap disk with its offsets and weights in a constant array;
- a 2-pass downsample/upsample (dual Kawase) blur at half resolution.

### B4. `planes`: a window on an overlay plane (R6)

Using the plane properties from A4:

1. Fill the primary plane with a still desktop frame. Put a 1280x800 ARGB
   buffer (a window with a shadow) on an overlay plane, premultiplied.
2. Move it 10 px a frame for 600 frames (10 s) with one atomic commit per
   vblank, drawing nothing on the GPU. Record commit time, missed vblanks, and
   any `vc4`/HVS underrun lines in `dmesg`.
3. Repeat with plane `alpha` going from 0 to 1 and back, if it exists.
4. Repeat with 2, 4 and 6 such planes, and with one scaled 0.95x (as a window
   opening). Use `TEST_ONLY` commits to find the most planes the driver accepts
   at 3440x1440, unscaled and scaled.
5. **Watch the screen** for flicker or tearing during each, and note it: an HVS
   underflow shows on screen before it shows in logs.

### B5. `upload`: getting pixels to the GPU (R7)

For a 1280x800 window and a 4032x3024 photo: `write_texture` into a tiled
texture; `write_texture` from a worker thread while a frame draws; and a dumb
buffer filled by the CPU, then imported as a dma-buf (time the fill and the
import apart). MB/s for each. The `memory` section already has
`write_texture` for a whole screen, which these compare against.

## Order of work

1. The two wrapper changes, then A1, A2 and A4 in one exclusive lease (about
   15 minutes together).
2. A3 (exclusive, about 45 minutes with reboots).
3. B1 and B2: they decide R2 and R3, the two highest-ranked estimates.
4. B3, B5, then B4 (the largest change, and it needs someone watching the screen).

## Reading the results

| If… | Then… |
|---|---|
| B1: load + caret draw follows the buffer's area (about 5 ms at 2560x1408) | R2 is real. Choose alias or scratch + copy by which is cheaper at the caret's size |
| B1: load + caret draw is under 1 ms at every size | The floor doesn't apply to layer buffers (v3dv or wgpu clips the render area). Drop R2 |
| B1: an extra submit costs more than an extra pass | Merging submits (R8) comes before reordering passes |
| A2 or B2: first-cycle or first-use worst frame over 50 ms | R3 is real: pool textures and pre-warm one screen-sized texture |
| B2: a re-made texture of the same size is fast | wgpu or v3dv already reuses memory; a pool only needs to cover the first use |
| A1 or B3: any shader with spills, or fewer than 4 threads | Cut its live values before its instruction count |
| B3: the constant-table blur is much faster than today's | Ship that first: same look, no special functions per tap |
| B3: dual Kawase is several times faster again | Replace the disk for radii over about 8 px |
| A3: slug-bench scales with the clock but the floor doesn't | The shader work is arithmetic, and the floor is memory, as expected. Weigh 600 MHz against heat |
| A3: `V3D_DEBUG=db` helps the floor | Set it in the session's environment and re-check the scene section |
| B4: 2 or more planes move without underruns at 3440x1440 | Prototype the dragged window on a plane in the compositor |
| B4: underruns with one plane, or `TEST_ONLY` refuses | R6 is out on this monitor. Try it at 1920x1080 before dropping it |
| B5: import is several times faster than `write_texture` | Move shm surfaces and decoded photos to dma-bufs |

## Results

Not run yet.
