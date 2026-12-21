import assert from "node:assert/strict";
import { test } from "node:test";

import { fromReport, parse, table } from "./shader-stats.ts";

/** What html-bench --shaders prints on the Pi, cut down: Mesa's lines for a
 * compute shader before any quad pipeline, then each pipeline's vertex and
 * fragment shaders after its name, and a pipeline that isn't a quad's. */
const LOG = `MESA: info: SHADER-DB-set event cs - MESA_SHADER_COMPUTE shader: 10 inst, 4 threads, 0 loops, 5 uniforms, 3 max-temps, 0:0 spills:fills, 0 sfu-stalls, 10 inst-and-stalls, 3 nops
quad shader: fs_main
MESA: info: SHADER-DB-0a1b - MESA_SHADER_VERTEX shader: 40 inst, 4 threads, 0 loops, 23 uniforms, 7 max-temps, 0:0 spills:fills, 0 sfu-stalls, 40 inst-and-stalls, 4 nops
MESA: info: SHADER-DB-2c3d - MESA_SHADER_FRAGMENT shader: 686 inst, 2 threads, 0 loops, 119 uniforms, 46 max-temps, 0:0 spills:fills, 2 sfu-stalls, 688 inst-and-stalls, 50 nops
quad shader: fs_plain
MESA: info: SHADER-DB-4e5f - MESA_SHADER_FRAGMENT shader: 118 inst, 4 threads, 0 loops, 55 uniforms, 22 max-temps, 0:0 spills:fills, 0 sfu-stalls, 118 inst-and-stalls, 9 nops
MESA: info: SHADER-DB-6a7b - MESA_SHADER_FRAGMENT shader: 47 inst, 4 threads, 0 loops, 32 uniforms, 22 max-temps, 0:0 spills:fills, 0 sfu-stalls, 47 inst-and-stalls, 5 nops
renderer: V3D 4.2.14 (Vulkan)
`;

test("each quad shader's fragment numbers, by the name printed before it", () => {
  assert.deepEqual(parse(LOG), [
    { name: "fs_main", instructions: 686, threads: 2, registers: 46 },
    { name: "fs_plain", instructions: 118, threads: 4, registers: 22 },
  ]);
});

test("no V3D (a Mac, QEMU): names but no numbers, and no table", () => {
  assert.deepEqual(parse("quad shader: fs_main\nquad shader: fs_full\nrenderer: Apple M3 (Metal)\n"), []);
  assert.equal(table([]), "");
});

test("the table reads back as the shaders it was made from", () => {
  const shaders = parse(LOG);
  const report = `# html-bench\n\n| stress page | items | frame |\n|---|---:|---:|\n| gradients | 166 | 20.5 |\n\n${table(shaders)}`;
  assert.deepEqual(fromReport(report), shaders);
  assert.deepEqual(fromReport("# html-bench\n\nno table\n"), []);
});
