# Pi 4 test plan: checking the GPU recommendations

**Status:** run on 2026-12-07 and 8. Part A ran (A3 only partly), and Part B's new
bench sections (`spikes/kms-probe/src/bench/`, `drag-bench --edit`) ran on the Pi
except the blur variants, which hang v3dv. Results, a re-ranking of the
recommendations and what was left on the Pi are under "Results".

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

## Other tools for GPU performance

Beyond the benches and `V3D_DEBUG=shaderdb`:

- **Per-pipeline compiler output from Vulkan.** v3dv implements
  `VK_KHR_pipeline_executable_properties` (Mesa 22.2 and later; the image has
  26.1). A tool that asks for it gets each compiled pipeline's NIR and QPU
  assembly, plus statistics: instruction count, threads, spills and fills.
  RenderDoc shows these in its pipeline view, which beats reading shaderdb lines
  when one pipeline needs a closer look. wgpu doesn't expose the extension, so
  from our own code shaderdb is still the quick way. A RenderDoc capture, or a
  small `ash` probe that builds the same pipeline, gets the full output.
- **GPU super pages A/B** (kernel 6.18 and later, with THP built in). v3d maps
  large buffers as 64 KB and 1 MB GPU pages. Add `v3d.super_pages=0` to
  `cmdline.txt` to turn that off and compare. `dmesg | grep v3d` says "Using
  Transparent Hugepages" when it's on.
- **Memory bus traffic.** `modprobe raspberrypi_axi_monitor` exposes the
  firmware's AXI bus watchers (system bus and VPU bus) under
  `/sys/kernel/debug/`. They count traffic from V3D, the HVS and the ISP, which
  tells you whether a scene is limited by memory bandwidth rather than shader
  time.
- **GPU idle (runtime PM).** Since 6.18, v3d powers the GPU off after 50 ms of
  idle, and turning it on takes 13 to 23 ms (median 16): about six messages to
  the firmware about its clock, at 2 to 2.5 ms each, sometimes queued behind a
  CPU speed change. The compositor keeps it on while the display is on
  (`backend/kms/gpu_power.rs`, #1238). A bench run without the compositor, or on
  an older one, still pays it in the first frame after a pause, so time those
  apart. `cat /sys/bus/platform/drivers/v3d/*/power/runtime_status` says whether
  it's on, and the `rpm` trace events time each wake.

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
   (The kernel never logs these on the Pi 4: `decode-probe --watch-display` reads the
   display's own flag instead, and someone should watch the monitor. #1312.)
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

All on the Pi 4 (2 GB) at 192.168.86.51, 3440x1440 at 60 Hz, kernel 6.12.47-v8,
Mesa's v3dv (`V3D 4.2.14.0`), 47 to 54 °C throughout, no under-voltage or
throttling. Reports are under `image/output/reports/` in the checkout that ran
them, and on the Pi under `/data/pi-gpu-measurements/`. Binaries: drag-bench and
slug-bench from 3509f71 for A1 and A2, drag-bench with the first-cycle line for A3.

**The clocks weren't what the plan assumed.** `config.txt` has
`hdmi_enable_4kp60=1` (needed for 3440x1440), which raises the core clock to 550
MHz, and V3D with it: debugfs (`fw-clk-v3d`, not `v3d` as the wrappers read
before this change) shows V3D at **550 MHz** under load, not 500. The driver drops
it to 250 MHz when idle. So "the default" below is 550.

### A1. Shader sizes

`V3D_DEBUG=shaderdb MESA_SHADER_CACHE_DISABLE=true`, reports
`drag-bench-192.168.86.51-20261207-153815.md` and
`slug-bench-192.168.86.51-20261207-153846.md` (the same pipelines in both: the
renderer makes them all at start-up). The shaderdb lines name shaders by hash; the
pipelines are matched by the order `Renderer::new` makes them, and the lazily made
ones by when they appear. This Mesa's shaderdb line gives no TMU count.

| Pipeline (file, entry) | Stage | Instructions | Threads | Spills:fills | Max temps | Uniforms |
|---|---|---|---|---|---|---|
| quad gradient (`quad.wgsl` `fs_main`) | fragment | 635 | **2** | **19:26** | 68 | 149 |
| | vertex | 194 | 2 | 0:0 | 65 | 142 |
| quad border (`quad.wgsl` `fs_border`) | fragment | **2114** | **2** | **38:198** | 69 | 832 |
| | vertex | 184 | 2 | 0:0 | 60 | 132 |
| plain quad (`quad.wgsl` `fs_plain`) | fragment | 157 | 4 | 0:0 | 24 | 17 |
| | vertex | 113 | 4 | 0:0 | 24 | 60 |
| backdrop (`backdrop.wgsl`) | fragment | 37 | 4 | 0:0 | 12 | 6 |
| particles (`particles.wgsl`) | fragment | 29 | 4 | 0:0 | 6 | 5 |
| | vertex | 125 | 4 | 0:0 | 24 | 60 |
| image (`image.wgsl`) | fragment | 78 | 4 | 0:0 | 23 | 7 |
| curves (`curves.wgsl`) | fragment | 701 (4 loops) | **2** | 0:0 | 54 | 90 |
| glyphon text (made at the first text) | fragment | 86 | 4 | 0:0 | 12 | 9 |
| v3dv's texel-buffer copy (`write_texture`) | fragment | 19 | 4 | 0:0 | 4 | 7 |

The two big ones, gradient and border, don't run on the stock desktop: its
quads all take the plain shader (see "Quad draws by pipeline" in Part B). The
border pipeline draws only quads with both a border and a gradient.

Also two wgpu compute shaders (75 and 201 instructions) and v3dv's own event and
query shaders, all small, 4 threads. The composite pipeline (`composite.wgsl`, made
only when buffered) and the effects aren't in this run: B3 prints the effects'.

#### After slimming the gradient shaders (#377)

#377 made the gradient and border shaders blend only the segment of the
gradient a pixel is in (one mix and one division, not seven), and sample the
border's gradient once. It also made them read their colours and stops from
the instance buffer, bound as storage, instead of from varyings. V3D loads every
varying at the start of the fragment shader and keeps it in a register, so 15
vec4s of them left too few registers for four threads. Renders are byte for byte
the same. Reports `drag-bench-192.168.86.51-20261207-232335.md` (before, at
472932f) and `-232306.md` (after, 2aa7b4f):

| Shader | Stage | Before | After |
|---|---|---|---|
| `fs_main` (gradient) | fragment | 635, 2 threads, 19:26, 68 temps, 149 uniforms | **481, 4 threads, 0:0**, 37 temps, 93 uniforms |
| | vertex | 194, 2 threads, 65 temps | 112, 4 threads, 22 temps |
| `fs_border` | fragment | 2114, 2 threads, 38:198, 69 temps, 832 uniforms | **733, 2 threads, 0:0**, 49 temps, 111 uniforms |
| | vertex | 184, 2 threads, 60 temps | 104, 4 threads, 19 temps |

`fs_border` is still at 2 threads. Working out both gradient positions before
sampling either brought it to 44 temps, at the cost of 21 instructions, and it
still ran 2 threads, so that change wasn't kept. It runs only for gradient
borders, and for gradients inside a solid border.

GPU time per frame dragging a window at 3440x1440 (`--desktop real`, run 2 of 2):
with candy-cane title bars (`drag-bench --candy-cane`, gradient pipeline), move
24.92 → 22.17 ms (−11%) and resize 25.89 → 22.73 ms (−12%). With bordered
candy-cane bars (`--candy-border`, border pipeline), move 27.14 → 22.53 ms (−17%)
and resize 28.23 → 23.23 ms (−18%). Window animations with bordered bars: frame
p50 −6% to −17% (minimize 47.3 → 44.2, restore 55.7 → 46.3, close 48.4 → 45.3,
open 60.0 → 52.7 ms; three runs each). Throughout, clocks were at 550 MHz,
temperatures 48.6–52.5 °C, and there was no throttling.

### A2. Window animations

`drag-bench --animate --cycles 5`, two runs each; reports
`drag-bench-192.168.86.51-20261207-153931.md` (real desktop),
`…-154007.md` (real, `--buffered`) and `…-154045.md` (20 demo windows). Whole-frame
ms (desktop + draw list + damage + encode + GPU), run 2 (run 1 was within 3% on
p50s, 10% on worsts); temporary textures peaked at 5.9 MB (real) and 3.1 MB (20
windows).

| Desktop | Animation | p50 | p99 | worst |
|---|---|---|---|---|
| real, drawn on | minimize | 41.2 | 71.0 | 71.0 |
| | restore | 43.0 | 66.5 | 66.5 |
| | close | 42.5 | 56.8 | 56.8 |
| | open | 47.6 | 70.4 | 70.4 |
| real, buffered | minimize | 15.7 | 29.2 | 29.2 |
| | restore | 18.7 | 42.1 | 42.1 |
| | close | 21.5 | 21.9 | 21.9 |
| | open | 19.6 | 45.3 | 45.3 |
| 20 windows, drawn on | minimize | 37.5 | 123.7 | 123.7 |
| | restore | 39.3 | 71.3 | 71.3 |
| | close | 37.6 | 64.9 | 64.9 |
| | open | 40.9 | 86.9 | 86.9 |

The first cycle's worst frame on its own (added to drag-bench for this; real
desktop, drawn on, 3 cycles, from A3's 550 MHz runs,
`drag-bench-192.168.86.51-20261207-155618.md`), against the later cycles' worst:

| Animation | p50 | p95 | first cycle worst | later cycles worst |
|---|---|---|---|---|
| minimize | 41.6 | 59.3 | **78.5** | 59.3 |
| restore | 43.6 | 68.8 | 76.3 | 68.8 |
| close | 43.1 | 60.2 | 60.2 | 57.6 |
| open | 48.0 | 79.8 | 79.8 | 73.2 |

Drawn onto the screen, every animation runs at about 21 to 25 fps on the GPU alone
(37 to 41 ms GPU p50, `encode` 3 to 7 ms); buffered, 50 to 60 fps at the median.
The first minimize costs about 16 to 19 ms more than later ones: a first-use cost,
but nowhere near the 200 ms the estimate feared, and smaller than the frame itself.

#### Genie against Scale (#162)

On 2026-12-20, main b3b543bc, `tools/pi-bench drag-bench 192.168.86.51 --runs 2
--size 3440x1440 --desktop real --animate --cycles 5`, with and without `--genie`
and `--buffered`. Reports `drag-bench-192.168.86.51-20261220-035729.md` (Scale,
drawn on), `…-035815.md` (Genie, drawn on), `…-035905.md` (Scale, buffered) and
`…-035950.md` (Genie, buffered). Whole-frame ms, run 2 (run 1 was within 2% on
p50s), with the share of the screen redrawn:

| Drawn | Animation | Scale p50 | Scale p95 | Genie p50 | Genie p95 | Redrawn, Scale / Genie |
|---|---|---|---|---|---|---|
| on the screen | minimize | 40.26 | 59.39 | 41.14 | 59.63 | 23% / 28% |
| | restore | 41.62 | 59.78 | 41.86 | 60.97 | 20% / 28% |
| buffered | minimize | 15.23 | 21.00 | **17.48** | 21.36 | 15% / 22% |
| | restore | 17.63 | 32.34 | 18.05 | **19.82** | 15% / 23% |

Genie costs about as much as Scale. Drawn onto the screen, both are bound by
drawing the desktop under the window (34 to 37 ms GPU), and the bent window adds
under 1 ms. Buffered, Genie's median frame is 2.3 ms more on minimize (GPU p50
15.8 against 13.6 ms). Its redrawn area is one box around the window and its
entry, a third bigger than Scale's. Genie runs 400 ms against Scale's 250, so it
draws more frames, at the same 50 to 60 fps. Narrowing its damage to the funnel
(bands that follow its sides) would win back most of the 2 ms. It isn't worth
doing at these numbers.

### A4. The planes

From `tools/pi-report` (`192.168.86.51-20261207-154105.md`): vc4 offers **16
overlay planes** to this CRTC (plus its primary and one cursor plane). Every one
takes every format the primary does (`AR24`, `XR24`, `NV12`, 10-bit and more), and
has `alpha` (0..=65535), `pixel blend mode` (None, **Pre-multiplied**, Coverage),
a settable `zpos` (1..=17; the primary's is fixed at 0), `SCALING_FILTER` and
`rotation` (only 0 is set; the choices aren't listed). So fading a window on a
plane is possible, and B4 covers both moving and fading.

### A3. GPU clock and double-buffered tiles

Default is 550 MHz (above). Same benches at each setting; run 2 of each (run 1 within
2%). Reports: 550 `draw-bench-…-154956.md`, `slug-bench-…-155209.md`,
`drag-bench-…-155618.md`; `v3d_freq=500` `draw-bench-…-155811.md`,
`slug-bench-…-160021.md`, `drag-bench-…-160425.md`, with `V3D_DEBUG=db`
`draw-bench-…-160456.md`; `v3d_freq=600` `slug-bench-…-161310.md`,
`drag-bench-…-161812.md`.

- **`v3d_freq=500` changed nothing:** with `hdmi_enable_4kp60` the firmware pins
  V3D's minimum and maximum at 550 (`clk_min_rate` = `clk_max_rate` = 550 MHz). Its
  runs are a second 550 MHz sample.
- **`v3d_freq=600` worked:** V3D ran 250 to 600 MHz, 600 under load. The draw bench
  at 600 didn't run: it started before the compositor had finished starting after
  the reboot, so kms-probe couldn't take the display (both runs failed with "set
  CRTC: Permission denied"). Only slug-bench and drag-bench have 600 MHz numbers.
  It wasn't run again: curve text gained only 7 to 8% at 600, and the floor is
  load and store bound, so another two reboots of the shared Pi weren't worth it.
- **`v3d_freq=750` didn't boot.** With no `over_voltage`, the Pi didn't come back
  from the reboot, nor from a power-cycle; the line had to be taken off the card by
  hand. 750 is out without more voltage and cooling, and wasn't tried again.

| Bench (ms) | 550 MHz | 550 (`v3d_freq=500`) | 600 MHz | 600 vs 550 |
|---|---|---|---|---|
| floor: clear, linear scanout | 5.64 | 5.65 | not run | |
| floor: load, linear scanout | 11.59 | 11.57 | not run | |
| scene: 20 windows, full frame, GPU | 26.69 | 26.57 | not run | |
| complexity: 20 windows animated, region damage, GPU | 13.83 | 13.92 | not run | |
| slug: fill 48 px still, curves | 95.89 | 95.90 | 89.38 | −6.8% |
| slug: fill 48 px still, atlas | 7.97 | 7.61 | 7.27 | (noise) |
| slug: shapes 96 px stroked, still | 174.35 | 174.28 | 160.22 | −8.1% |
| slug: shapes 300 px stroked, still | 141.32 | 141.36 | 129.85 | −8.1% |
| slug: 3000 children panning, draw | 25.55 | 26.06 | 24.22 | −5% |
| animate: minimize p50 (frame) | 41.56 | 41.90 | 43.42 | +4% |
| animate: open p50 (frame) | 47.97 | 48.12 | 48.58 | +1% |

600 is 9% more clock. The curve shader, which is arithmetic, gets 7 to 8% of it.
The window animations get nothing, slightly worse even: they are load and store
bound, as the floor predicts (the 600 MHz runs also start with V3D at its idle
250 MHz and wait for the driver to raise it).

**`V3D_DEBUG=db` at 550:** the floor didn't move (clear 5.63, load 11.62 against
5.64 and 11.59), the 20-window full frame didn't (26.46 to 26.70 against 26.69), and
neither did region damage (13.93). The one change: a full frame of the empty
desktop (one big gradient) went from **17.05 to 14.70 ms GPU**, 14% less. Double
buffering helps a pass of few large draws, and does nothing for the load and store
floor.

`config.txt` is back as it was: 750 was taken off the card by hand, and after
the power-cycle the file matched the backup byte for byte (see "What was left on
the Pi").

### Part B

Binaries from 79c1ceb plus the fixes in this branch: kms-probe `1e396a2a14e5` for
B1 and B2, `ebf5afdadf89` (blur variants split off) for B3 to B5; drag-bench
`de873b09b856` for the edit runs, `c8bccba22159` (pipeline counts) for the count.
Nobody watched the screen during B4: the plane runs report commit times, missed
vblanks, failed commits and kernel log lines, not how it looked.

#### B1. `layer`: one caret-sized change in a window's buffer (R2, R8)

`draw-bench-192.168.86.51-20261207-193956.md`, two runs (run 2, which was within
5% of run 1). GPU p50, a 16x24 change:

| Buffer | MB | Load + draw (today) | Scratch + copy | Alias: clear + draw |
|---|---|---|---|---|
| 512x512 | 1.0 | 1.00 | 0.72 | 0.42 |
| 1280x896 | 4.6 | 2.96 | 0.77 | 0.44 |
| 1920x1280 | 9.8 | 5.81 | 0.60 | 0.35 |
| 2560x1408 | 14.4 | 8.44 | 0.94 | 0.57 |

Today's partial redraw costs about **0.6 ms per MB of buffer**, whatever the change:
the pass loads and stores the whole buffer. Drawing into a scratch texture and
copying it in costs under 1 ms at every size; an alias, under 0.6 ms.

Passes and submits (the same draw, 1280x896, GPU p50): 1 pass 2.99 ms, 2 passes
5.45, 4 passes 10.64, 8 passes 21.19; 8 draws in 1, 2, 4 or 8 submits 2.87, 5.48,
10.86, 21.44. **Every pass costs a whole load and store, and a submit costs the
same as a pass**: on this tiler a pass is the unit of cost, not a draw.

**Typing** (`drag-bench --edit`, the real desktop, one character a frame into a text
area, 240 frames; `…-194146.md` buffered, two runs, `…-194228.md` drawn on):

| | Frame p50 | p99 | GPU |
|---|---|---|---|
| buffered | 36.0 ms | 38.4 | layer updates 7.5 + composite 13.2 |
| drawn onto the screen | 21.7 ms | 23.4 | 14.8 |

Buffered is the slower way to type: the window's buffer is loaded and stored (7.5
ms), then the frame composited (13.2 ms). The buffered `encode` column (11.8 ms)
includes the bench waiting for each layer to be timed apart, so the frame is a
little worse than it will be in use. Each keystroke also redraws **12.5% of the
screen**, far more than a caret and a glyph: the damage is the text area's, not the
change's. Both are R2's.

**The composite pipeline** (`…-194259.md`, shaderdb): 14 and 36 instructions, 4
threads, no spills. Compositing costs its loads and stores, not its shader.

#### B2. `alloc`: making a texture (R3)

Same report. CPU ms, 10 samples each (run 2):

| Alive | Size | create | create + clear | re-made + clear |
|---|---|---|---|---|
| 0 | 512x512 | 0.01 to 30.4 | 0.9 to 32.4 | 0.9 to 1.0 |
| 0 | 1920x1080 | 0.01 to 58.1 | 2.9 to 61.9 | 17.5 to 18.4 |
| 0 | 3440x1440 | 34 to 37 | 40 to 44 | 41 to 48 |
| 20 | 512x512 | 0.01 to 0.04 | 0.9 to 1.2 | 0.9 |
| 20 | 1920x1080 | 0.01 to 59.6 | 2.8 to 63.0 | 2.9 to 3.9 |
| 20 | 3440x1440 | 0.03 to 65.5 | 6.2 to 72.4 | 5.5 to 6.3 |

Making a texture usually costs nothing, then every few makes **30 to 65 ms**
(more memory from the kernel, in steps), and a screen-sized one costs 35 to 65 ms
nearly every time. Re-made just after one of the same size was dropped, with
windows alive, it costs what clearing it does (3 to 6 ms): the memory is reused.
So a pool would turn the 60 ms stalls into a clear. A2's first-cycle cost (16 to
19 ms on the first minimize) is this, smaller than feared.

#### B3. `effects`: each built-in effect (R4, R5)

`draw-bench-…-212936.md`: 3 frames a case (with `V3D_DEBUG=shaderdb`, which
changes compiling, not running). The bench's default 60 frames a case takes about
11 minutes on the Pi, past the run's timeout, so these are p50s of 3; the spread
within each was under 1%. GPU ms:

| Effect | 1000x700 | 1920x1080 | first frame | fragment shader |
|---|---|---|---|---|
| liquid_glass | **517** | **1525** | 605 | 580 instructions, 3 loops |
| blur (any radius: 6, 20, 40) | **224** | **659** | 225 to 267 | 194, a 64-tap loop |
| bloom | **223** | **657** | 294 | 250, a loop |
| frosted (any blur) | **187** | **547** | 188 to 251 | 328, a loop |
| edge_neon | 32 | 87 | 141 | 660 |
| dissolve | 23 | 62 | 196 | 221, a loop |
| the other 20 | 5 to 10 | 12 to 26 | 31 to 56 | 71 to 169 |

Every effect's shader runs 4 threads with no spills: the cost is texture fetches,
not instructions. The blurs fetch 64 taps a pixel whatever the radius (so radius 6
costs what 40 does), about 320 ns a pixel: **a blurred 1000x700 window is 4 fps**,
and liquid glass is under 2. The 20 simple effects cost 7 to 10 ms on a window,
which is about a whole pass's load and store plus a little.

**The blur variants hung the GPU.** The bench's own disk, table and dual Kawase
pipelines (B3's second table) compiled (shaderdb: disk and table small, down 2,
up 112 instructions, 4 threads) but the first pass never finished, three times:
once with a kernel MMU fault (`v3d: MMU error from client L2T ... write violation,
pte invalid`), twice with nothing logged, each until the run's timeout. They work
on the Mac (Kawase 5 to 7x faster than the disk there). Why v3dv hangs on them is
not known; until it is, R4's speed-up on the Pi is an estimate from the fetch
counts (8 + 5 taps at half size against 64: about 10x).

#### B4. `planes`: a window on an overlay plane (R6)

`draw-bench-…-213128.md`: a 1280x800 premultiplied window with its shadow on
overlay planes over a still 20-window frame, 600 frames a case, one non-blocking
atomic commit a vblank, nothing drawn by the GPU.

| Case | Commit p50 | p90 | max | Missed vblanks | Failed commits | Kernel log lines |
|---|---|---|---|---|---|---|
| move 1 plane | 0.055 ms | 0.065 | 0.18 | 0 | 0 | 0 |
| move 2 | 0.074 | 0.091 | 0.70 | 0 | 0 | 0 |
| move 4 | 0.094 | 0.108 | 0.34 | 0 | 0 | 0 |
| move 6 | 0.113 | 0.128 | 1.20 | 0 | 0 | 0 |
| fade 1 (alpha 0 to 1 and back) | 0.064 | 0.076 | 0.83 | 0 | 0 | 0 |
| move 1, scaled 0.95x | 0.065 | 0.075 | 0.86 | 0 | 0 | 0 |

TEST_ONLY: the HVS takes **16 window planes at once** unscaled, **12** scaled
0.95x (the 13th is refused, ENOSPC). Moving or fading a window on a plane costs
**a tenth of a millisecond of CPU and no GPU**, against 17 to 24 ms of GPU to
composite a buffered move today (A2, and the B1 shaderdb run's `move`). No frame
was missed and the kernel logged nothing.

#### B5. `upload`: getting pixels to the GPU (R7)

`draw-bench-…-212906.md` (and `…-204959.md`, two runs, the same within 2%):

| Picture | write_texture | from a thread | frame meanwhile (alone 39.7 ms) |
|---|---|---|---|
| window, 1280x800 (4 MB) | 4.85 ms, 844 MB/s | 5.34 ms | 50.5 ms |
| photo, 4032x3024 (49 MB) | 236 ms, 206 MB/s | 220 ms | **234 ms** |

A window uploads at 844 MB/s in under 5 ms: not the bottleneck the plan thought
(it guessed 265 MB/s). A photo is 4x slower a byte (it doesn't fit the caches) and,
**uploaded from another thread, still holds every frame for its whole 236 ms**:
the GPU queue is one, so the upload and the frame queue behind each other.

The dumb buffer import failed for both: v3dv refuses a linear dma-buf imported
with `COPY_SRC` usage ("Unexpected error variant"). The same buffers import as
render targets (B1's alias, B4's planes), so the copy has to be a draw, not
`copy_texture_to_texture`; the bench doesn't do that yet.

#### Quad draws by pipeline

The first full frame of the real desktop (drag-bench's new line; the Pi's
`…-213255.md` and the Mac agree, the draw list being the same): **184 plain, 0
gradient, 0 border** drawn onto the screen, 217 plain buffered (each layer drawn
whole into its buffer); 95 plain on the 20-window demo. So the 2114-instruction
`fs_border` and the 635-instruction gradient shader of A1 never run on the stock
desktop: a quad goes to the border pipeline only when it has a border and a
gradient (a gradient border, `border-image`, or a gradient fill inside a solid
border), and to the gradient pipeline only with a gradient. Window frames are a
1px solid border on a solid fill, title bars a solid fill (or the candy-cane
gradient, with no border, which takes the gradient pipeline), the desktop's
gradient is the backdrop shader's. The spills in A1 cost only the apps that use
those styles.

#### What didn't run, and what went wrong

- The 600 MHz draw bench (A3), on purpose: see A3.
- 60-frame effects, and the blur variants: see B3.
- The upload import: see B5.
- The run counting pipelines on the Pi then failed an unrelated drag-bench check
  (the resize scenario's reflow assertion, which assumes many more than the 10
  frames given); the count was printed first.
- **The Pi was left without its desktop for about an hour.** The first effects
  run was cut off when this machine's process restarted; the bench's restore step
  only ran when its ssh connection ended cleanly, so the Pi stayed on the bench's
  shell-only `session.conf` with the bench stuck on the hung blur. Found at 04:48
  UTC and put back by hand. `tools/pi-draw-bench.remote.sh` (which `tools/pi-bench`
  runs too) now runs detached from ssh (`setsid nohup`) and streams its log back,
  so it gives the display back whenever it ends; each run is capped by
  `BENCH_TIMEOUT` (default 1800 s). Tested by killing the ssh mid-run: the bench
  finished and the desktop came back. It then did the same on its own for the
  three hung blur runs.

### What it says

The ranking, on the numbers (it replaces the order in the table at the top):

1. **R6, overlay planes for moving windows.** The biggest win: a move or fade on a
   plane costs 0.1 ms of CPU and no GPU against 17 to 24 ms of composite today, no
   missed vblanks, 16 planes (12 scaled) to spend. Start with dragging: put the
   dragged window's buffer on a plane, and back into the composite when it lands.
2. **R2, repaint only the changed part of a window's buffer.** A caret blink or a
   keystroke costs 0.6 ms per MB of buffer (3 ms in a 1280x896 window, 8.5 ms in a
   big one) and makes buffered typing 36 ms a frame against 21.7 drawn on; a scratch
   texture and a copy costs under 1 ms at any size. With it, fix the damage of a
   keystroke (12.5% of the screen).
3. **R4, rewrite the blurs** (blur, frosted, bloom, liquid glass). 190 to 520 ms on
   a window, the same at every radius: unusable live. Fewer fetches is the whole
   fix (dual Kawase, or a separable blur at reduced size). First find why v3dv hangs
   on the bench's variants, since the rewrite will look like them.
4. **R8, fewer passes and submits.** Every pass and every submit costs a whole load
   and store: 3 ms each on a window-sized buffer. Anything that draws several
   layers or effects in separate passes pays it each time. Cheap to look for:
   merge passes that draw into the same target.
5. **R3, a texture pool.** Making a texture stalls 30 to 65 ms every few makes, and
   every time at screen size; one re-made at a size just freed costs a clear (3 to
   6 ms). It lands on first frames (A2's first minimize, +16 to 19 ms) and on
   resizes. Keep freed buffers by size for a while.
6. **R7, uploads.** Window-sized uploads are fine (5 ms, 844 MB/s). Large images
   aren't: a photo holds every frame for 236 ms, from any thread. Upload big images
   in strips between frames, or import them as dma-bufs and copy with a draw (v3dv
   won't import them for `COPY_SRC`).
7. **R5, a per-pixel budget for shaders.** The stock desktop runs only the plain
   quad shader; the budget matters for effects and app styles. The effects table
   is the data for it: about 7 to 10 ms a window is a pass, more than that is
   fetches.
8. **R9, a higher clock.** Last: 600 MHz gives 7 to 8% on arithmetic shaders and
   nothing on the animations, 750 doesn't boot without more voltage, and
   `hdmi_enable_4kp60` already sets 550.

And the border shader: it never runs on the stock desktop (see "Quad draws by
pipeline"), so its spills are a cost only for gradient borders, which no longer
makes it worth a change now.

### What was left on the Pi

- `config.txt` on the boot partition is byte for byte the one from before the
  sweep (sha256 `154b0e40…`, checked after the power-cycle). It differs from
  `image/board/rpi4/config.txt` only in a comment the repo has since extended
  (the headphone jack), which was so before this work.
- `/data/session.conf` is the Pi's own (3591 bytes); the compositor runs main's
  `/opt/idealos/bin/compositor`. Nothing under `/opt/idealos` was touched.
- Under `/data/pi-gpu-measurements/`: `bin/` (kms-probe, drag-bench,
  slug-bench), the reports in `draw-bench/`, `slug-bench/` and `drag-bench/`, and
  `config.txt.orig`, the backup of `config.txt`. All safe to delete.
- `/data/reports/hw-report-20261207-234105.md` from `tools/pi-report` (A4).
- No lease is held.

### R6 on the real desktop: windows on an overlay plane (#167)

`compositor --overlay-windows on` (off by default until #563 turned it on) takes the dragged window, or one
opening, closing, minimizing or restoring (the last two until #380), out of the frame, draws it once into a
scannable ARGB buffer (premultiplied, shadow included) and shows it on overlay
plane 290 (zpos 16, above video's), with its place and alpha set in the atomic
commit. Each new size and place is asked with a TEST_ONLY commit first; a
refusal, anything drawn over the window, a transform, video on a plane or sharing
puts it back on the GPU. A frame where only the plane moves is a plane-only commit
with nothing drawn.

Measured live on the Pi's own session, 3440x1440, buffered windows and the snow
background on, with the same build run off then on. 20 app windows; the front
one (Mail, 1180x796) dragged 1400x600 px and back three times by
`osctl inspect drag --steps 120 --pace 16` (compositor started with `--inject`);
then three apps closed and opened again, and all 18 closed. Each drag and each
run of window animations is one `drag (…):` line (`stats.rs`), now also for
injected input and animations, with `on a plane ×N (drawn into it ×M)`.

| 6 drags, 20 windows | plane off | plane on |
|---|---|---|
| frames | 677 | 724 |
| draw p50 (median of 6) | 32.2 ms | **5.0 ms** |
| draw p99 (median of 6) | 63.1 ms | 56.1 ms |
| frames 1 refresh apart | 8% | **66%** |
| 2 apart | 57% | 22% |
| 3 or more apart | 35% | 12% |
| input to screen p50 | 49.0 ms | **21.2 ms** |

A second plane-on run gave the same (5.1 ms, 66%, 20.9 ms), and showed the window
on the plane in every frame of every drag, drawn into it once per drag. The p99
stays high: the drag's first frame (drawing the window into the plane, and the
desktop where it was) and frames where an app or the snow redraws. "Cursor off
by" is meaningless for injected drags (they don't move the hardware cursor).

| window animations | plane off | plane on |
|---|---|---|
| runs (frames) | 33 (108) | 32 (114) |
| draw p50 (median) | 49.5 ms | 50.5 ms |
| frames 1 refresh apart | 1% | 6% |

Animations don't gain yet. The window was on the plane in 22 of 32, but an
animation is 3 or 4 frames here, and its first frame pays for everything: the
window drawn into the plane, the desktop around it redrawn, and a new window's
first content. The rest stayed on the GPU, mostly closes where several windows
animate at once (one plane) or one is covered. #380 timed them again, below.

### Which window animations go on the plane (#380)

`--overlay-windows` on and off again, with every animation on the plane when it's on.
The Pi's own session, 3440x1440 at 60 Hz, kernel 6.18.65, the globe background on its
own plane, on 2026-12-22 (UTC). Clock, Calendar and Contacts opened, minimized,
restored and closed one at a time; then those with Files and Tasks opened at once and
closed at once. On, off, on, off, two rounds each: 12 runs of each single-window case
and 4 of each five-window one. "Later" is every frame from the third on; "total" is
the median sum of one animation's frames; "on time" is one refresh after the frame
before.

**`display.buffered_windows` off, `display.gpu_overlap` off.** Frames wait for the
GPU, so their times include it.

| Case | Plane | First, median | Second, median | Later, p50 / p99 | Total | On time | Frames on the plane |
|---|---|---|---|---|---|---|---|
| open | off | 52.9 ms | 15.4 ms | 10.0 / 45.3 ms | 137 ms | 85% | 0% |
| open | on | 54.1 ms | 16.4 ms | 0.6 / 41.9 ms | **77 ms** | 89% | 88% |
| close | off | 49.8 ms | 13.4 ms | 10.4 / 17.3 ms | 95 ms | 93% | 0% |
| close | on | 32.1 ms | 0.8 ms | 0.7 / 9.9 ms | **38 ms** | 100% | 100% |
| minimize | off | 20.1 ms | 37.3 ms | 10.5 / 43.6 ms | 156 ms | 77% | 0% |
| minimize | on | 21.3 ms | 18.8 ms | 21.5 / 89.4 ms | 170 ms | **44%** | 43% |
| restore | off | 44.0 ms | 10.4 ms | 11.0 / 19.5 ms | 153 ms | 96% | 0% |
| restore | on | 44.1 ms | 10.8 ms | 8.3 / 35.4 ms | 120 ms | 90% | 36% |
| open 5 | off | 66.9 ms | 43.4 ms | 52.1 / 105.7 ms | 538 ms | 11% | 0% |
| open 5 | on | 62.0 ms | 67.3 ms | 46.1 / 140.8 ms | 526 ms | 11% | 46% |

**`display.buffered_windows` on, `display.gpu_overlap` on.** Frames flip once
submitted, so their times leave out the GPU: don't compare them with the table above.

| Case | Plane | First, median | Second, median | Later, p50 / p99 | Total | On time | Frames on the plane |
|---|---|---|---|---|---|---|---|
| open | off | 18.8 ms | 4.3 ms | 2.6 / 5.3 ms | 48 ms | 97% | 0% |
| open | on | 21.8 ms | 13.4 ms | 0.6 / 21.4 ms | 42 ms | 96% | 90% |
| close | off | 4.8 ms | 5.3 ms | 3.1 / 6.4 ms | 29 ms | 98% | 0% |
| close | on | 28.4 ms | 0.7 ms | 0.7 / 6.6 ms | 34 ms | 100% | 100% |
| minimize | off | 17.7 ms | 3.5 ms | 3.3 / 5.7 ms | 64 ms | 100% | 0% |
| minimize | on | 18.4 ms | 15.2 ms | 3.2 / 37.4 ms | 76 ms | **88%** | 29% |
| restore | off | 25.6 ms | 4.7 ms | 3.0 / 7.0 ms | 66 ms | 100% | 0% |
| restore | on | 23.8 ms | 4.5 ms | 2.7 / 27.2 ms | 62 ms | 96% | 37% |
| open 5 | off | 35.9 ms | 16.1 ms | 5.7 / 52.2 ms | 223 ms | 65% | 0% |
| open 5 | on | 24.6 ms | 35.3 ms | 7.8 / 50.0 ms | 285 ms | 55% | 59% |
| close 5 | off | 6.2 ms | 6.6 ms | 4.3 / 8.8 ms | 42 ms | 65% | 0% |
| close 5 | on | 6.3 ms | 31.4 ms | 6.3 / 10.3 ms | 69 ms | 68% | 85% |

A frame that only moves the plane costs under 1 ms, against about 10 ms to draw the
window again without buffers, or 3 ms to composite its buffer. Drawing it into the
plane's buffer comes first, and costs 7 to 30 ms of the first or second frame. So with
both settings off the plane saves an opening or closing window about half its frame
time; with both on, it's about even. A minimizing window ends in the top bar, which is drawn
over it, so it leaves the plane partway and is drawn again on the GPU: that one frame
took 40 to 89 ms in all 12 runs with both settings off. So **opening and closing go on the plane;
minimizing and restoring stay on the GPU**. Zooming wasn't timed, and stays on the
GPU too: it draws two pictures of the window, one over the other, and a plane could
take only the top one (`winanim.rs`).

**The change, timed: `display.buffered_windows` off, `display.gpu_overlap` on.** The
same build, merged with main e0a40590, with every animation on the plane (before)
against only opening and closing (after). Before, after, after, before, two rounds
each: 12 runs of each case. These times leave out the GPU too.

| Case | | First, median | Second, median | Later, p50 / p99 | Total | On time | Frames on the plane |
|---|---|---|---|---|---|---|---|
| minimize | before | 3.7 ms | 20.9 ms | 5.9 / 48.3 ms | 102 ms | 70% | 48% |
| minimize | after | 4.0 ms | 19.9 ms | 7.0 / 14.7 ms | 105 ms | **85%** | 0% |
| restore | before | 31.7 ms | 7.7 ms | 4.5 / 25.5 ms | 94 ms | 97% | 45% |
| restore | after | 31.8 ms | 9.9 ms | 6.1 / 11.3 ms | 112 ms | 97% | 0% |
| open | before | 37.1 ms | 14.8 ms | 0.6 / 7.8 ms | 60 ms | 97% | 89% |
| open | after | 38.2 ms | 13.8 ms | 0.6 / 4.6 ms | 58 ms | 99% | 90% |
| close | before | 30.6 ms | 0.8 ms | 0.8 / 7.3 ms | 36 ms | 100% | 100% |
| close | after | 32.9 ms | 0.9 ms | 0.8 / 9.4 ms | 43 ms | 100% | 100% |

Minimizing shows 12 frames instead of 10, and its slowest is 24 ms instead of 48.
Restoring keeps its pace: it costs more in all, but loses the frame of up to 27 ms
where it changed over. Opening and closing draw as before.

**Drawing an opening window ahead: `display.buffered_windows` off,
`display.gpu_overlap` on.** An opening window's first frame is invisible, so that's
when it's drawn into the plane's buffer (`overlay::take_ahead`). Its animation goes on
from there, starting one refresh late at most and running that much faster, so it ends
when it would have (`Animator::drawn_ahead`). One test build, with this off (before),
on (after), and on without running faster. Six batches in one lease, in the order
before, not faster, after, after, not faster, before: 18 openings of each, 6 each of
Clock, Calendar and Contacts. Times are from the window's first content being ready to
the page flip that showed the frame, so they include the GPU.

| Median (worst) | Before | After | Not faster |
|---|---|---|---|
| First visible frame | 70 ms (96) | **52 ms** (94) | 55 ms (103) |
| Its opacity | 42% (71%) | **25%** (45%) | 23% (42%) |
| 98% opaque | 166 ms (279) | 165 ms (278) | 180 ms (304) |
| Animation over | 216 ms (298) | 216 ms (283) | **241 ms** (320) |
| Clock: first visible, over | 67, 212 ms | 35, 215 ms | 40, 220 ms |
| Calendar: first visible, over | 84, 279 ms | 79, 277 ms | 81, 292 ms |
| Contacts: first visible, over | 73, 211 ms | 52, 209 ms | 55, 238 ms |

The compositor's own frame times for the same openings, without the GPU:

| | First, median | Second, median | Later, p50 / p99 | Slowest after the first, median | Total | On time |
|---|---|---|---|---|---|---|
| Before | 35.2 ms | 14.2 ms | 0.6 / 10.6 ms | 14.2 ms | 58 ms | 97% |
| After | 1.1 ms | 0.8 ms | 0.6 / 7.5 ms | 1.0 ms | 7 ms | 100% |
| Not faster | 1.1 ms | 0.8 ms | 0.6 / 35.0 ms | 6.7 ms | 18 ms | 98% |

The drawing ahead isn't always counted in the second table, so its first frames and
totals flatter the change: go by the first table.

There's one plane: of several windows opening at once, the top one is drawn ahead, and
the others open on the GPU as before. Those with Files and Tasks, all five opened at
once and closed at once, 6 times each:

| Median (worst) | Before | After |
|---|---|---|
| Each window first visible | 182 ms (300) | 173 ms (270) |
| Its opacity | 70% (93%) | 70% (93%) |
| Its animation over | 319 ms (508) | 316 ms (501) |
| Opening, total of frame times | 386 ms | 337 ms |
| Closing, total of frame times | 92 ms | 124 ms |

Five at once are GPU-bound, and open about as before. Closing five took 119
to 140 ms after and 84 to 120 before, all of it in the frame that draws the top window
onto the plane. Both draw it once and nothing in the change touches closing, so why
isn't known. Closing one didn't change: its first frame took a median of 32 to 35 ms
in each of the six batches, so the 31 to 33 ms in the table before this is no change.

Limits: only six widgets were under the animating windows, against #167's 20 app
windows. The five-window cases have 4 runs each, and closing five with both
settings off managed only about two frames either way, so it's left out. One minimize without the plane
wasn't logged. The compositor was a test build of PR 1150's source with each frame's
time added to its log, and settings the saved ones couldn't change. The rest of the
system was what was installed at the time: for the first table, main 8c7292e5 with
#213's build of the compositor and Inspector; for the second, the one before it, whose
commit wasn't recorded; for the last, whatever was there at 03:28 UTC (only its
compositor, sha256 cbe03974, was noted, and it wasn't the one timed). Nobody watched the screen.

### R2 in the renderer: a small change drawn aside and copied in (#369)

A buffered window's change now goes through a scratch texture when the box around
its damage is at most half the window's buffer: the renderer draws the layer
through an alias of the scratch (cleared, offset to where the box sits), then
`copy_texture_to_texture` puts it in the buffer. Bigger damage clears and redraws
the buffer whole, as before. The scratch grows in 256 px steps and is kept.
`drag-bench --load-partial` keeps the old way (a load pass on the whole buffer)
to compare with.

On the Pi, 3440x1440, the real desktop, `--buffered`, 240 frames, two runs each
(run 2; run 1 within 3%). Reports `drag-bench-192.168.86.51-20261207-234029.md`
and `…-234108.md` (typing), `…-234621.md` and `…-234656.md` (caret):

| | Frame p50 | p99 | Layer updates GPU p50 | Composite GPU p50 | Drawn aside |
|---|---|---|---|---|---|
| caret move, in place (before) | 22.1 ms | 32.9 | 3.74 | 10.99 | 0 of 240 |
| caret move, scratch + copy | **19.3 ms** | 33.8 | **2.10** | 10.90 | 240 of 240 |
| typing, in place (before) | 36.0 ms | 38.3 | 7.49 | 13.22 | 0 of 240 |
| typing, scratch + copy | 36.7 ms | 38.5 | 7.93 | 13.11 | 240 of 240 |

`--caret` (new) moves the caret a character a frame with the right arrow: a change
a few pixels big, 0.33% of the screen. The window's update drops from 3.7 to 2.1
ms, and the frame by 3 ms. What's left of it is drawing the layer's items through
the alias, and the composite: the bench composites into a whole-screen target,
whose load and store alone are about 11 ms here. The KMS backend draws a partial
frame through aliases of the scanout buffer instead (see A1), so it pays less.

Typing doesn't gain, because a keystroke's damage isn't small: the text area
is one text item, and any change to its string damages all of what shows of it
(672x910 here, 12.5% of the screen with the composite's share). The box covers
most of the buffer, so it costs the same either way. Making typing cheap needs a
keystroke's damage cut down to the rows it changed. Those are known only to the
text's layout (`paragraphs.rs`), not to the damage code. That is #382.

R8 (#371), fewer passes and submits: each layer update is one pass on its own
buffer, and passes on different targets each load and store their own target
anyway, so merging submits saves nothing there. No easy cut was found; #371 stays
open.

### Where a drag frame's GPU time goes (#563)

2026-12-11, on the Pi at 3440x1440, `drag-bench --desktop mail` (a Mail window,
1180x760, an HTML email open; 25% of the screen redrawn a move frame, 26% a resize
frame), two runs each (run 2 shown; run 1 within 2%), V3D at 550 MHz. Reports
`drag-bench-192.168.86.51-20261211-0707*` to `-0719*`.

**drag-bench overstated the GPU by about 9 ms.** Without `--aliases` it draws a
partial frame with scissors on its whole-screen target, so every frame pays a
whole-screen load and store (11.6 ms, see A3). The KMS backend draws partial frames
through aliases of the scanout buffer, which `--aliases` now does too. With it, the
same frames take 10.8 ms of GPU, not 19.8. (v3dv refuses the bench's dma-buf from
the CMA heap, as it refused B5's, so on the Pi each damaged rectangle is a texture
of its own; a pass costs the same on a linear or tiled target.)

GPU p50, ms, as kinds of item are left out one after another (`--aliases --strip`):

| Drawn | Move | Resize | So this kind costs |
|---|---|---|---|
| scissors on the whole screen (as before) | 19.81 | 19.86 | |
| everything, through aliases | **10.83** | **10.92** | |
| all but text | 9.55 | 9.54 | text 1.3 |
| all but text, images and paths | 9.54 | 9.53 | images and paths 0 |
| … and shadows | 8.82 | 8.85 | shadows 0.7 |
| … and every other quad (backdrop only) | 4.33 | 4.25 | **quads 4.5** |
| nothing: clear and store | 1.63 | 1.64 | **backdrop 2.7**, floor 1.6 |

Whole frames (desktop + draw list + damage + encode + GPU, p50) through aliases:
move **14.9 ms**, resize **20.5 ms** (desktop 5.0 of it, encode 3.2). So drawn the
backend's way, a move already fits in 16 ms in the bench, and a resize is about
4.5 ms over, more of it CPU (layout and encode, 8 ms) than GPU above the floor.
`--no-shadows` (the setting) saves 1 ms of GPU; `--buffered` is cheaper to move
(8.5 ms frame) and dearer to resize (28.9 ms, GPU 16.7).

**Live, the same drags cost more than the bench says.** On the Pi's own session
(Mail 1180x788 with a thread open, aliases on, `osctl inspect drag`, six drags
each): move draw p50 20.4 ms, resize 26.5 ms, where `draw` is draw list + encode +
GPU. The bench's same parts through aliases are 14.0 and 14.9. The live desktop
differs (its own background and grain, the top bar, Mail's real content), so that
~6 ms gap is the next thing to find, with a GPU time in the live drag line.

### Live drags, with the GPU's part (#563)

The live drag line now gives the GPU's part of each drawn frame. On the Pi's own
session, 2026-12-11 (3440x1440, Mail 1180x788 with a thread open, the Pi's radial
three-colour background, `osctl inspect drag`), six moves and four resizes each,
p50 of the drags' p50s:

| | Move draw | Move GPU | Move redrew | Resize draw | Resize GPU | Resize redrew |
|---|---|---|---|---|---|---|
| planes off, grain 1 | 21.8 | 17.4 | 30% | 28.5 | 22.3 | 44% |
| planes off, grain 0 | 21.0 | 16.0 | 30% | 26.9 | 20.6 | 43% |
| planes on, grain 1 | **1.0** | (4 of 123 drawn) | | 28.5 | 22.3 | 44% |

So the gap to the bench is mostly area and background: a live move redraws 30% of
the screen, not the bench's 25%, and a live resize (600x300 px of growth) 44%, not
26%; the grain costs 1.4 to 1.7 ms. Per percent redrawn the live GPU is 0.51 to
0.58 ms, against the bench's 0.43 with its plain gradient. With planes on, a move
frame is a plane-only commit: draw p50 1.0 ms, 70% of frames one refresh apart
(40% off), input to screen 10.8 ms (31.3 off); the drag's first frame still costs
about 50 ms. Resizes don't change with planes: the window is drawn every frame.

### Live resizes, with and without `display.gpu_overlap` (#563)

2026-12-21, the Pi's own session at 3440x1440 and 60 Hz: Mail at 1180x788 with an
HTML email open, over the desktop's widgets, resized by its corner to 1780x1088 and
back (`osctl inspect drag --steps 120 --pace 6`, the compositor restarted with
`--inject`). The compositor was the one on the Pi, built that day (sha256
530313fc3627; it doesn't record its commit, but has the `display.gpu_overlap`
setting, so everything up to #705). Its settings were left as they were:
**`display.buffered_windows` on**, globe background, grain 1, dark theme. Eight
resizes a phase, four each way, phases in the order shown. The compositor's
`drag (resize)` lines, the median of the eight:

| | Overlap off | On | Off again | On again |
|---|---|---|---|---|
| Draw p50 (its range), ms | 27.5 (27.1–28.2) | **11.0** (10.6–11.4) | 27.6 (27.3–27.7) | **11.0** (10.7–11.1) |
| Draw p99, ms | 32.8 | 14.9 | 33.6 | 15.0 |
| Encode p50 / p99, ms | 6.0 / 9.0 | 7.3 / 11.1 | 6.0 / 8.9 | 7.4 / 11.8 |
| GPU p50 / p99, ms | 18.1 / 21.7 | not timed | 18.0 / 21.9 | not timed |
| Draw list to commit, mean, ms | 28.1 | 16.0 | 27.9 | 16.0 |
| Screen redrawn | 43–44% | 43–44% | 43–44% | 43–44% |
| Frames one refresh after the last | 0% | 50% | 0% | 50% |
| Frames three or more after | 37% | 1.5% | 36% | 1.1% |
| Frames a second | 25 | 40 | 26 | 40 |
| Input to screen p50, ms | 37.2 | 39.3 | 37.2 | 39.4 |

`draw` is the draw list, encoding and, with overlap off, the wait for the GPU; layout
isn't in it. With overlap on nothing waits for the GPU, so its time reads 0. "Draw
list to commit" also has the wait for the last frame's flip.

**With overlap off a live resize isn't under 16 ms, nor near it:** 27.5 ms, 18 of
them the GPU's, so no frame makes the next refresh. With it on, the compositor's own
work is 11 ms and half the frames do, 40 a second rather than 25. The GPU still needs
about 18 ms a frame, so it now sets the pace. Input takes 2 ms longer to show.

**Buffered windows cost a live resize 6 to 8 ms.** The first table is slower than
2026-12-11, when the same drags took about 20 ms with overlap off, and 82% of frames
were one refresh apart with it on (#705). `display.buffered_windows` was turned on
here on 2026-12-19. The same build, window, email and drags straight after, changing
only the two settings, eight resizes a phase in the order shown:

| Buffered windows, overlap | On, off | Off, off | On, off | Off, off | **Off, on** |
|---|---|---|---|---|---|
| Draw p50 (its range), ms | 27.6 (27.4–28.2) | 21.2 (21.0–21.3) | 29.4 (29.1–30.0) | 21.1 (20.9–21.3) | **9.2** (8.9–9.3) |
| Draw p99, ms | 33.5 | 25.2 | 34.3 | 25.6 | 11.0 |
| Encode p50 / p99, ms | 6.1 / 9.0 | 5.1 / 6.3 | 6.2 / 9.5 | 5.1 / 6.6 | 5.8 / 7.3 |
| GPU p50 / p99, ms | 18.1 / 21.8 | 12.6 / 15.6 | 19.8 / 23.6 | 12.6 / 15.8 | not timed |
| Draw list to commit, mean, ms | 28.3 | 21.6 | 29.7 | 21.7 | 11.3 |
| Frames one refresh after the last | 0% | 11% | 0% | 12% | **83%** |
| Frames three or more after | 39% | 6% | 47% | 7% | 0.4% |
| Frames a second | 25 | 31 | 24 | 31 | **52** |
| Input to screen p50, ms | 37.1 | 30.2 | 38.4 | 31.2 | **27.0** |

(Redrawn: 43–44% throughout.) Without buffers and with overlap off, a resize is back
within a millisecond of Dec 11 (21.1 against 20.3 ms), so buffering accounts for
nearly all of that difference. With overlap on, as many frames are one refresh apart
as then (83% against 82%), but the compositor's time is 9.2 ms against 6.6. The globe
background is also new since then and wasn't changed here; it could be some of what's
left. Even without buffers, 21 ms is over
16 with overlap off. With overlap on it's the best of the four: 9 ms of the
compositor's time, and the lowest input delay. The price is moves, which buffers make
cheaper (7 to 8 ms against 11 to 12 in `drag-bench`, #189), though a window dragged
on an overlay plane isn't drawn either way (#167).

Nothing in dmesg from vc4 or v3d during any of these drags. The log has four slow
frames, all with buffers on and overlap off: 62 ms in the first resize after Mail
opened, each time (28 of it preparing glyphs), and two of 51 ms later. Whether the
picture flickers or tears with overlap on is for someone watching the screen to say.

2026-12-22: Josh resized windows on the Pi with buffers off and overlap on, and the
picture stayed clean. `display.gpu_overlap` is now on by default (at first on V3D
only, trusting its kernel driver to fence every buffer a job uses; that wasn't enough,
see "A fence with every overlapped frame" below), and not
while someone watches the shared screen, as the video hardware reads frames without
waiting for the GPU. (At first it paused whenever sharing was on: the same Mail
resizes then ran at 29 frames a second with nobody watching, against 52 with sharing
off.) With it on, the live drag line's GPU time reads 0: turn it off to time the GPU.

### A fence with every overlapped frame (#380, #563)

2026-12-22. With overlap on and buffered windows off, windows flickered just after
opening. With overlap off, or buffers on, Josh saw none.

**Cause.** The kernel holds a flip by the fences on the buffer when it takes the
commit. Mesa's V3DV submits from a thread of its own, and v3d powers the GPU off after
50 ms idle: the submit that wakes it takes 13 to 20 ms (all 65 traced after 60 ms idle
or more; the other 1,273 at most 0.26 ms), and only then is the fence on the buffer.
The commit got there first, found none, and showed the buffer's old picture. An
animation on the window plane leaves the GPU idle, so the frame that ends it met this
nearly every time.

**Fix.** The frame's last submission signals a semaphore, exported as a sync file and
given to the plane showing the frame as `IN_FENCE_FD` (`src/frame_fence.rs`).
Exporting waits for the driver's thread, so for the GPU to wake, but not for it to
draw. It has to be the *last* submission: the renderer makes others while it encodes
(groups, window buffers), and with the fence on the first of those, 10 of 101 frames
were still shown early with `--damage-alias off`.

A test build compared each flip's vblank with when the GPU finished the frame, while
Clock, Calendar and Contacts opened and closed. Before, that's by watching the buffer's
own fence; after, by the kernel's time for the frame's fence.

| | Frames | Shown before drawn |
|---|---|---|
| Before | 105 | **45** |
| After | 135 | **0** |
| After, `--damage-alias off`, two runs | 199 | **0** |

After, with buffered windows on: 0 of 107, by watching the buffer. The closest any
fence came to its flip was 0.12 ms.

**Speed**, the Pi's own session with `--inject`, overlap on, buffers off, 3440x1440:
Mail 1182x789 (its list, no email open) resized by 500x200 and back, six drags, and moved
four times (`osctl inspect drag --steps 120 --pace 6`), and Clock opened and closed five
times. Three runs before and two after, the medians of the drags' medians:

| | Before | After |
|---|---|---|
| Resize: draw p50, ms | 6.9, 7.0, 7.2 | 7.2, 7.2 |
| Resize: frames a second | 60 | 60 |
| Resize: input to screen p50, ms | 28.9, 28.9, 28.3 | 28.5, 28.5 |
| Move, on the window plane: draw p50, ms | 14.9, 14.9, 14.7 | 14.7, 14.7 |
| Move: draw p99, ms | 15.5, 15.4, 15.4 | 23.6, 23.1 |
| Move: input to screen p50, ms | 31.4, 31.4, 31.3 | 31.3, 31.3 |
| Windows opening and closing: frames one refresh apart | 99, 97, 96% | 97, 97% |

A move draws 3 or 4 frames of its 120, each after an idle spell; those wait for the
GPU to wake, which is its p99. A Mail window that small gives the GPU too little to do
to show what overlap gains, so also a big one, resized from 2541x1141 to about
3140x1340 and back, six drags each:

| | Before | After | After, overlap off |
|---|---|---|---|
| Draw p50, ms | 8.6 | 8.9 | 30.1 |
| Of it, waiting for the GPU, ms | 0 | 0.2 | 21.9 |
| Frames a second | 40 | 40 | 25 |
| Frames three or more refreshes after the last | 1% | 0% | 44% |
| Input to screen p50, ms | 40.5 | 40.7 | 39.7 |

So overlap's gain holds: the compositor still doesn't wait for the GPU to draw.

**The price is the first frame after an idle spell**, such as a clock's tick: 34 ms
from starting it to the screen (median of 67; the worst 65 to 68), against 17 to 19
before, when what was shown was often the old picture. 15 ms of it is the GPU waking.
Exporting costs 0.1 ms when the GPU is awake.

Josh watched the three windows open and close with the fix, at normal speed and ten
times slower, and saw no flicker.

### A fence for a window drawn for its plane (#1238)

2026-12-22. A window opening, closing or starting to move is drawn into its plane's
buffer, and the frame loop waited there for the GPU to finish. Now the window's last
submission signals a semaphore of its own, and the commit that first shows the buffer
carries that fence. It's exported after the frame is submitted, so that the frame is
encoded while the GPU wakes.

Two builds alike but for this, with the slow-frame limit at 12 ms, in turn on the
Pi's own session at 3440x1440, overlap on, buffers off. Seven apps opened and closed
and Mail moved 5 times (two runs each), then three apps and 14 moves (one run each).
Frames that drew a window for its plane 50 ms or more after the last frame:

| | Before | After |
|---|---|---|
| Frame, median of each run, ms | 41, 40, 34 | 26, 23, 23 |
| Of 25 ms or more | 26 of 26 | 4 of 22 |
| Waiting for the GPU to finish, median of each run, ms | 22, 23, 22 | 0 |
| Slowest draw of a move, median of 14, ms | 34 | 23 |
| Slowest input to screen of a move, median of 14, ms | 49 | 42 |

**What's left is the GPU waking.** The frame's own `submit` now blocks for 10 to 14 ms
of it. Windows opening and closing pace as before (about 85% of frames one refresh
apart, 84% after), though their slowest frame fell from about 26 to 20 ms. Input to
screen varies a lot: in the two shorter pairs of runs, one was better after and one
worse.

### Plain quads' insides through a fill-only path (#563)

The quad breakdown above (4.5 ms) was shader work, not overdraw: occlusion
already runs the quad shader about once per redrawn pixel. But every pixel, even
in the middle of a pane, went through `shade()` to find that it was the fill. Now
each piece of a plain quad is drawn as its part inside the fill (clear of its
corners, border and anti-aliased edge, in whole pixels), which `fs_plain` returns
at once on a flag the whole draw shares, and the bands round it, which take the
full shader as before. Same pixels: the renderer's pixel-comparison tests pass.

Pi, 3440x1440, `drag-bench --desktop mail --aliases`, the same build with and
without `--no-solid`, run 2 of 2 (run 1 within 1%), p50 ms:

| | Move GPU | Move frame | Resize GPU | Resize frame |
|---|---|---|---|---|
| whole shader (`--no-solid`) | 12.45 | 15.98 | 13.05 | 22.53 |
| fill-only insides | **8.46** | **11.98** | **8.69** | **16.78** |

That's 4 ms of GPU a frame. The same command's GPU time on today's main (12.45 ms)
is higher than the morning's 10.83, so the quads cost more now than in that
breakdown. The resize frame is now 16.8 ms: desktop 2.9, encode 3.2 and GPU 8.7.

### A still gradient backdrop, cached (#563)

The Pi's own background is a three-colour radial gradient with grain 1. It cost
6.5 ms of a drag frame's GPU time at 3440x1440: 8.20 ms with `drag-bench --desktop
mail --aliases --background <the Pi's> --grain 1 --strip text,images,paths,shadows,quads`,
against 1.70 ms with `--strip all`. Of that, 3.7 ms was the ring mesh and its
dither, and 2.8 ms more was the grain. Now a gradient that stays the same for a
second frame is drawn once into a texture the frame's size, and each frame after
loads its pixels from it. The backdrop alone is now 3.88 ms (2.2 over nothing).

The same build, with and without `--no-backdrop-cache`, run 2 of 2, p50 ms:

| | Move GPU | Move frame | Resize GPU | Resize frame |
|---|---|---|---|---|
| mesh every frame | 12.77 | 15.75 | 13.01 | 19.27 |
| cached | **8.08** | **11.17** | **8.49** | **14.70** |

With the stock background (a linear gradient, no grain) it makes no difference:
move GPU is 8.02 ms against 8.29. Screenshots of the two after 10 frames are the
same bytes. The cache takes about 20 MB of GPU memory while there's a gradient.

### R4 in the renderer: blurs made ahead (#370)

blur, bloom, frosted and liquid glass each call `blurSrc` or `blurBg` with one
`@param` as the radius. `ShaderRunner` now blurs that picture before the effect
runs (`blur.wgsl`): boxed down by a power of two (so a Gaussian of at least about
1.2 texels is left), into a texture with a clear margin round it, then a
separable Gaussian across and down, two taps a bilinear read. The Gaussian's
deviation is the 64-tap disk's (0.41 of the radius; the disk is a Gaussian of half
the radius cut off at the radius), less what the box and the bilinear read back up
add. The effect then reads the blurred picture once where it read 64 times, and
the blur is kept until the picture, the node's size, its scale, its padding or the
radius changes. An effect whose radius is worked out (`P.r * 2.0`) still takes
the disk, now from a constant table rather than sqrt, cos, sin and exp per tap.
Shader Lab's "heavy" badge follows the same rule.

Next to the disk, at radii 1.5 to 30 over a checker (`blurs_made_ahead_look_like_the_disk`),
the mean difference is at most 1.5 of 255 and the 99th percentile at most 13,
mostly where the disk's 64 taps show grain at large radii.

`tools/pi-draw-bench --only effects --frames 10 --runs 1`, reports
`draw-bench-192.168.86.51-20261220-053915.md` (after) and B3's (before), GPU p50 ms:

| Effect | 1000x700 before | after | 1920x1080 before | after | Fragment shader after |
|---|---|---|---|---|---|
| blur (any radius) | 224 | **3.9** | 659 | **8.7** | 96 instructions, no loop |
| bloom | 223 | **7.1** | 657 | **17.2** | 154, no loop |
| frosted (any blur) | 187 | **11.9** | 547 | **31.3** | 248, no loop |
| liquid glass | 517 | **15.9** | 1525 | **43.0** | 358, no loop |
| blur, radius changing every frame | | 12.5 | | 24.9 | |
| frosted, blur changing every frame | | 21.1 | | 46.6 | |

All run 4 threads without spills. Blur and bloom are under the 10 ms aim. Frosted
and liquid glass are over it, but what's left is their own arithmetic (frosted's
sRGB round trip for its grain, liquid glass's five rounded-box distances), not
the blur: they now cost what the other effects of their size do. A radius that
changes every frame makes the blur again each time, about 8.6 ms more at 1000x700.
First frames, which compile the effect and make the blur, are 15 to 86 ms
(liquid glass was 605).

The bench's own blur variants hung V3D (B3), but nothing here did. The variants'
first pass to hang was their copy of the plain 64-tap disk, the same arithmetic
that ran fine through `ShaderRunner`, so the hang was in that harness rather than
in blurring over several passes. It wasn't looked into further.

With `FAST_BLUR_BG` the prelude's `blurBg` had kept the disk for a radius of 0,
which left its loop and table in frosted (766 instructions, 450 uniforms) and
liquid glass (1885, 1282 uniforms, first frame 5.3 s): a radius of 0 now reads
the backdrop once instead.

### R7 in the compositor: big pictures uploaded a strip a frame (#373)

A picture over 2 MB (`decode::STRIP_BYTES`) is held back once decoded. The KMS
loop uploads 2 MB of its rows a frame (`Offscreen::upload_ahead`), submitting each
strip on its own, and shows the picture once every row is on the GPU. kms-probe's
`upload` section times the same thing: the 4032x3024 photo going up 2 MB at a time,
a strip before each frame of the 20-window demo desktop.

`draw-bench-192.168.86.51-20261220-100112.md`, 3440x1440, two runs:

| Photo, 49 MB | Run 1 | Run 2 |
|---|---|---|
| Frames alone, p50 | 33.80 ms | 34.12 ms |
| `write_texture` whole, best | 103.6 ms | 104.4 ms |
| Whole, from a thread: frame meanwhile | 129.7 ms | 126.2 ms |
| In strips: frame p50 (worst) | 35.71 ms (37.46) | 35.54 ms (37.24) |
| In strips: all of it | 24 frames, 856 ms | 24 frames, 856 ms |

A whole photo upload is faster than it was in B5 (236 ms then), but it still holds
up the frame drawn meanwhile for about 130 ms. In strips, frames take 1.5 to 2 ms
longer while the photo goes up (3.5 ms at worst), and the photo shows about 0.9 s
after it's decoded. This is the bench's version of the real path, not a photo opened
in Photos while something animates. That check is still to do by hand.

### One submit a frame (#371) and a texture pool (#372): no gain

Two changes, measured on the Pi and not merged (draft PR 1094; #372's branch built
on it):

- **#371:** a buffered frame's layer updates, composite and direct draws recorded
  into one encoder and submitted once. Each draw's buffers rotate, so one draw
  doesn't overwrite another's data before the submit.
- **#372:** layer buffers and animation temporaries taken from a pool (sizes
  rounded to `STEP`, a 64 MB budget, freed after 600 unused frames), with one
  screen-sized texture made at start-up.

Run back to back on the same Pi, two rounds each, main (200190d1), then #371, then
#372: `drag-bench --size 3440x1440 --desktop real`. Reports
`drag-bench-192.168.86.51-20261220-0948…0955`. Frame p50 in ms, the two runs'
mean:

| Case | main | #371 | #372 |
|---|---|---|---|
| Resize, `--buffered --direct-resize` (GPU p50) | 45.4 (39.2) | 45.6 (39.4) | 45.6 (39.5) |
| Move, `--buffered --direct-resize` | 17.3 | 17.3 | 17.4 |
| `--animate` minimize | 39.9 | 40.5 | 40.8 |
| restore | 41.7 | 42.3 | 42.5 |
| close | 41.7 | 42.0 | 42.1 |
| open | 42.4 | 46.3 | 46.5 |
| minimize, worst frame | 66–67 | 68–69 | 69–70 |

Neither meets its issue's goal. #371 merged the submits but kept every pass, and
passes are what the `layer` section found expensive. Its GPU column for the
animations rose by 1.5 to 3 ms and encode fell by about 0.5 ms, so the work moved
into the measured submit rather than shrinking. Opening a window got about 9%
slower. One guess, not checked: with one submit, the GPU can't start on the layers
while the CPU is still encoding the rest of the frame. #372 left the worst
(first-cycle) frames where they were, so the first frame's cost isn't made
textures. The memory hints (small blocks) made earlier may already have removed
that cost.
### The quad shaders back to four threads (#374)

Main had slipped: `fs_main` was back at 2 threads after grain (#855), inset
shadows (#857) and corners of their own (#1034). `V3D_DEBUG=shaderdb
MESA_SHADER_CACHE_DISABLE=true`, `drag-bench --candy-border`, at 7108a323 and
after:

| Shader | Before | After |
|---|---|---|
| `fs_main` (gradient) | 688, **2 threads**, 44 temps, 115 uniforms | 756, **4 threads**, 37 temps, 156 uniforms |
| `fs_border` | 868, **2 threads**, 55 temps, 137 uniforms | 777, **4 threads**, 37 temps, 135 uniforms |
| `fs_border_image` (new) | (in `fs_border`) | 740, 4 threads, 36 temps, 165 uniforms |
| `fs_exact` | 371, 4 threads, 36 temps | 361, 4 threads, 36 temps |
| `fs_full` | 1726, 2 threads, 65 temps | 1717, 2 threads, 66 temps |
| `fs_border_full` | 1349, 2 threads, 69 temps | 1355, 2 threads, 69 temps |

None spill, before or after. Two changes did it:

- **Only the instance's index is passed as a varying** to the gradient and border
  fragment shaders. They read the rect, line and params from the storage buffer
  that already holds the colours and stops. V3D loads every flat varying at the
  start and keeps it, so those 12 floats were taken from every other value's
  registers. That alone brought `fs_main` to 4 threads.
- **Image borders (`border-image`) have a shader of their own.** Taking code out of
  `fs_border` one piece at a time on the Pi showed that removing any one of the
  image slicing, the tiled layout or the border's ramp brings it to 4 threads.
  The image mode is the rarest, so it went: `render.rs` sends quads whose mode is
  `MODE_IMAGE` to `fs_border_image`, which has only that mode's code.

`fs_full` and `fs_border_full` (conic gradients, more than eight stops) stay at
2 threads.

**On frame times it changes nothing measurable.** The shaders draw only title
bars and small widgets here. Back to back, two rounds each (reports
`drag-bench-192.168.86.51-20261220-1038…1050`), GPU p50 in ms, main → after:

| Case | Run 1 | Run 2 |
|---|---|---|
| `--candy-border` move | 19.69 → 19.53 | 19.71 → 19.67 |
| `--candy-border` resize | 19.92 → 19.91 | 19.79 → 19.63 |
| `--candy-cane` move | 19.17 → 19.34 | 19.32 → 19.38 |
| `--candy-cane` resize | 19.66 → 19.43 | 19.54 → 19.59 |
| `--candy-border --animate` minimize | 36.85 → 36.35 | 36.63 → 36.27 |
| restore | 38.66 → 38.41 | 38.66 → 38.59 |
| close | 38.18 → 37.87 | 38.20 → 38.13 |
| open | 38.40 → 38.64 | 39.13 → 38.61 |

Within a percent either way. A page or app that fills big areas with gradients
or gradient borders is where the threads would show; the stock desktop has
none.

### A resized window drawn directly, or from its buffer (#189)

2026-12-21, main at 6cc49cff, one build (`drag-bench` 06662b3f1bb1), the Pi at
3440x1440, V3D at 550 MHz: `drag-bench --size 3440x1440 --aliases`, with
`--desktop mail` and `--desktop real`, plain, with `--buffered`, and with
`--buffered --direct-resize` (the `display.buffered_direct_resize` setting). Two
rounds of two runs, the second in the opposite order. Reports
`drag-bench-192.168.86.51-20261221-153708` to `-154743`. As before, the driver
refused the bench's dma-buf, so each damaged rectangle is a texture of its own.

In these drags the `gpu` column is the wait after the last submit, for the layer
updates still running and the composite together; what overlaps the CPU's encoding
is in `encode`. So the frame total has both, but the bench can't split them for a
drag (only `--edit` times layer updates apart).

p50 / p99, ms, runs 1 and 2 of round 1, then runs 1 and 2 of round 2:

| Resize | GPU | Whole frame |
|---|---|---|
| mail, unbuffered | 8.40 / 10.78, 8.34 / 10.97, 8.33 / 11.02, 8.38 / 10.79 | 15.66 / 25.13, 15.89 / 22.63, 16.18 / 23.67, 16.38 / 22.35 |
| mail, buffered | 13.23 / 17.23, 13.24 / 17.19, 13.33 / 17.27, 13.30 / 16.97 | 22.80 / 33.84, 22.52 / 31.79, 22.77 / 33.36, 22.77 / 33.35 |
| mail, buffered, direct resize | 10.81 / 13.74, 10.76 / 13.86, 10.94 / 13.95, 10.80 / 13.71 | **19.61** / 27.03, **19.67** / 26.96, **19.69** / 26.43, **19.87** / 26.62 |
| real, unbuffered | 8.17 / 10.45, 8.21 / 10.45, 8.20 / 10.51, 8.21 / 10.43 | 12.31 / 15.97, 12.32 / 16.04, 12.19 / 16.03, 12.22 / 15.57 |
| real, buffered | 13.89 / 18.46, 14.05 / 18.56, 13.82 / 18.45, 14.06 / 18.81 | **19.44** / 25.07, **19.37** / 25.08, **19.31** / 25.14, **19.49** / 25.20 |
| real, buffered, direct resize | 15.35 / 21.61, 15.43 / 21.56, 15.29 / 21.51, 15.47 / 21.55 | 21.66 / 28.48, 21.40 / 28.19, 21.40 / 28.25, 21.33 / 28.33 |

| Move | GPU | Whole frame |
|---|---|---|
| mail, unbuffered | 8.22 / 9.59, 8.20 / 9.29, 8.22 / 9.25, 8.22 / 9.59 | 11.55 / 13.33, 11.53 / 13.26, 11.58 / 12.91, 11.60 / 13.19 |
| mail, buffered | 5.21 / 6.26, 5.23 / 6.21, 5.25 / 6.29, 5.22 / 6.48 | 7.17 / 9.43, 7.20 / 9.44, 7.25 / 9.55, 7.22 / 9.77 |
| mail, buffered, direct resize | 5.22 / 6.27, 5.25 / 6.24, 5.24 / 6.25, 5.20 / 6.39 | 7.24 / 9.64, 7.20 / 10.01, 7.24 / 9.62, 7.20 / 9.73 |
| real, unbuffered | 8.06 / 9.25, 8.04 / 9.21, 8.09 / 9.27, 8.04 / 9.01 | 11.28 / 14.22, 11.35 / 13.43, 11.36 / 13.75, 11.26 / 13.32 |
| real, buffered | 6.01 / 7.14, 6.01 / 7.09, 6.00 / 7.11, 6.03 / 7.18 | 7.82 / 10.34, 7.82 / 10.34, 7.81 / 10.37, 7.87 / 10.43 |
| real, buffered, direct resize | 6.03 / 7.15, 6.03 / 7.16, 6.00 / 7.14, 6.00 / 7.33 | 7.83 / 10.41, 7.85 / 10.25, 7.82 / 10.24, 7.82 / 10.32 |

**The two desktops disagree.** Drawing the resized window directly takes about
3 ms (13%) off a buffered resize on the mail desktop, and adds about 2 ms (11%) on
the real one. The old figure of 20 ms worse no longer holds on either. The worst
frame is better directly on both: 30 to 33 ms against 38 to 40 on mail, 28 to 29
against 36 to 38 on real.

**What's behind the window decides it.** The mail desktop has one window, the real
one three. Mail again with three demo windows behind it (`--windows 3`, one round
of two runs, reports `-154848` and `-154950`), resize p50:

| Mail, three windows behind | GPU | Whole frame |
|---|---|---|
| buffered | 13.65, 13.60 | **23.69**, **23.68** |
| buffered, direct resize | 15.17, 15.26 | 25.64, 25.27 |

The windows add 0.4 ms of GPU to the buffered resize and 4.4 ms to the direct one.
That fits how `buffered.rs` puts the frame together: with no buffers beneath it, a
window drawn directly shares its pass with the background; with some, they need a
pass of their own first, which stores the damage's tiles for the window's pass to
load again. The passes weren't timed apart.

So `display.buffered_direct_resize` stays, off by default: it helps a window with
nothing behind it and costs one that has. Either way a buffered resize is dearer
than an unbuffered one (by about 4 to 9 ms), and a buffered move about 4 ms cheaper.
Drawing the resized window inside the one compositing pass, not built yet, would
save the extra passes whatever is behind it.
