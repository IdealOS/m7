// What each quad shader compiled to on the Pi's GPU, as a Markdown table, from
// what html-bench prints while it makes its renderer:
//
//   QUAD_SHADER_NAMES=1 MESA_SHADER_CACHE_DISABLE=true V3D_DEBUG=shaderdb \
//     html-bench --shaders 2>&1 | node tools/shader-stats.ts
//
// The renderer prints "quad shader: fs_main" (QUAD_SHADER_NAMES) just before it
// makes each quad pipeline, and Mesa compiles the pipeline's shaders then and
// prints a line of numbers for each (V3D_DEBUG=shaderdb), but names them by a
// hash: the first fragment shader's line after a name is that shader's. The
// shader cache is off so that Mesa compiles, and prints, every one.
//
// On the Pi 4's GPU (V3D) the number to watch is threads: a fragment shader
// runs on 4 threads while it needs few enough registers, about 40, and on 2
// past that, which slows every pixel it draws, not just the ones on the
// expensive path (#374, #1073). tools/pi-html-bench adds this table to its
// report, tools/pi-metrics.ts records each shader's threads and instructions,
// and tools/pi-alert.ts reports any that runs on fewer threads than the night
// before. With no V3D (a Mac, QEMU) there are no numbers, and no table.

import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

export interface Shader {
  name: string;
  instructions: number;
  threads: number;
  /** Mesa's max-temps: the most registers it needs at once. */
  registers: number;
}

export const HEADER = "| quad shader | instructions | threads | registers |";

const NAME = /^quad shader: (\w+)\s*$/;
const STATS = /MESA_SHADER_FRAGMENT shader: (\d+) inst, (\d+) threads,.*?, (\d+) max-temps/;

/** Each named quad shader's fragment numbers, in the order they were made. */
export function parse(log: string): Shader[] {
  const out: Shader[] = [];
  let name: string | undefined;
  for (const line of log.split("\n")) {
    const named = NAME.exec(line.trim());
    if (named) {
      name = named[1];
      continue;
    }
    const stats = STATS.exec(line);
    if (stats && name !== undefined) {
      out.push({ name, instructions: Number(stats[1]), threads: Number(stats[2]), registers: Number(stats[3]) });
      name = undefined;
    }
  }
  return out;
}

/** The report's section, or "" with no shaders. */
export function table(shaders: Shader[]): string {
  if (shaders.length === 0) return "";
  return [
    "## Quad shaders on the GPU",
    "",
    "What Mesa compiled each to: on the Pi 4, a shader on 2 threads, not 4, is slower for every pixel it draws.",
    "",
    HEADER,
    "|---|---:|---:|---:|",
    ...shaders.map((s) => `| ${s.name} | ${s.instructions} | ${s.threads} | ${s.registers} |`),
    "",
  ].join("\n");
}

/** The shaders back from a report's table (see table()), or none. */
export function fromReport(text: string): Shader[] {
  const all = text.split("\n");
  const at = all.findIndex((l) => l.startsWith(HEADER));
  if (at < 0) return [];
  const out: Shader[] = [];
  for (const l of all.slice(at + 2)) {
    if (!l.startsWith("|")) break;
    const [name, instructions, threads, registers] = l.split("|").slice(1, -1).map((c) => c.trim());
    const s = { name, instructions: Number(instructions), threads: Number(threads), registers: Number(registers) };
    if (/^\w+$/.test(name) && [s.instructions, s.threads, s.registers].every(Number.isFinite)) out.push(s);
  }
  return out;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.stdout.write(table(parse(readFileSync(0, "utf8"))));
}
