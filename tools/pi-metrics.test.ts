import { test } from "node:test";
import assert from "node:assert/strict";
import { dragBench, htmlBench, memory, processName } from "./pi-metrics.ts";

// Trimmed from real reports on the Pi 4.
const DRAG = `# Run 1 of 2
drag     drawn         styles         layout        desktop  styled   laid  items      draw list         damage         encode            gpu          frame     max  redrew  full  shade
move       240    0.00   0.00    0.00   0.00    0.49   0.58       0      0      0    0.13   0.17    0.19   0.24    3.14   4.07   19.96  21.33   23.79  25.54   34.30     27%     0   1.11
resize     236    0.00   0.00    0.93   1.04    1.30   1.43       0     22     47    0.40   0.48    0.18   0.24    3.34   4.30   20.11  23.23   25.62  28.75   28.95     28%     0   1.12
# Run 2 of 2
move       240    0.00   0.00    0.00   0.00    0.44   0.52       0      0      0    0.12   0.18    0.17   0.24    2.79   3.62   19.88  21.20   23.30  24.91   32.02     27%     0   1.11
resize     236    0.00   0.00    0.83   0.95    1.18   1.30       0     22     47    0.36   0.47    0.16   0.26    3.02   3.89   20.05  23.14   25.15  27.82   28.21     28%     0   1.12
`;

const HTML = `median of 5 runs, in ms; layout at 600 px wide unless it says 360

| page | HTML KB | tree KB | normalize | to JSON | parse+check | layout cold | layout warm | layout 360 | resized | a11y | draw |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| newsletter | 2 | 5 | 5.73 | 0.13 | 0.43 | 4.53 | 0.23 | 0.23 | 0.17 | 0.04 | 5.59 |
| receipt | 2 | 8 | 3.77 | 0.17 | 0.68 | 5.67 | 0.29 | 0.28 | 0.25 | 0.07 | 5.46 |
| 400 stories | 183 | 369 | 337.09 | 5.33 | 35.53 | 135.12 | 55.85 | 54.75 | 41.42 | 9.26 | 16.60 |

layout work at 600 px, measured as fixed-width text (the same on any machine)

| page | boxes | text runs | words | intrinsic hit/miss | inline-block hit/miss | table passes | lines | paints | fuel |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| newsletter | 99999 | 40 | 300 | 10/20 | 0/0 | 6 | 50 | 120 | 1.0% |

peak memory: 50 MB
`;

const MEM = `MemTotal:        3884272 kB
MemFree:         1000000 kB
MemAvailable:    1642104 kB
---
session 4100 /opt/idealos/bin/session
compositor 81234 /opt/idealos/bin/compositor --kms
dbd 20000 /opt/idealos/bin/dbd
app-host 30000 app-host --app org.idealos.music
app-host 25000 app-host --app org.idealos.mail
NetworkManager 9000 /usr/sbin/NetworkManager
`;

test("dragBench: frame and GPU times, the median over runs", () => {
  assert.deepEqual(dragBench(DRAG), {
    "pi.drag.move.frame_ms": 23.55,
    "pi.drag.move.frame_p99_ms": 25.23,
    "pi.drag.move.gpu_ms": 19.92,
    "pi.drag.move.gpu_p99_ms": 21.27,
    "pi.drag.resize.frame_ms": 25.39,
    "pi.drag.resize.frame_p99_ms": 28.29,
    "pi.drag.resize.gpu_ms": 20.08,
    "pi.drag.resize.gpu_p99_ms": 23.19,
  });
  assert.deepEqual(dragBench("no table here"), {});
});

test("htmlBench: the biggest page, the median cold layout and peak memory", () => {
  assert.deepEqual(htmlBench(HTML), {
    "pi.html.big_page.normalize_ms": 337.09,
    "pi.html.big_page.parse_ms": 35.53,
    "pi.html.big_page.layout_cold_ms": 135.12,
    "pi.html.big_page.layout_warm_ms": 55.85,
    "pi.html.big_page.draw_ms": 16.6,
    "pi.html.layout_cold_median_ms": 5.67,
    "pi.html.peak_memory_mb": 50,
  });
});

test("memory: used memory, and our processes' resident sets", () => {
  const m = memory(MEM);
  assert.equal(m["pi.mem.used_kib"], 3884272 - 1642104);
  assert.equal(m["pi.rss.compositor_kib"], 81234);
  assert.equal(m["pi.rss.app.music_kib"], 30000);
  assert.equal(m["pi.rss.apps_kib"], 55000);
  assert.equal(m["pi.rss.total_kib"], 4100 + 81234 + 20000 + 55000);
  assert.equal(m["pi.rss.NetworkManager_kib"], undefined);
});

test("processName: apps by their id", () => {
  assert.equal(processName("app-host", "app-host --app org.idealos.notes"), "app.notes");
  assert.equal(processName("app-host", "app-host notes"), "app-host");
  assert.equal(processName("dbd", "/opt/idealos/bin/dbd"), "dbd");
});
