// Activity Monitor: how busy the device is, from sysmond, about once a second.
//
// Tiles along the top show CPU (all cores, then each), memory, the GPU, disk and
// network throughput, and storage, each with a minute of history drawn by the
// compositor's graph widget. Below, the busiest processes (or the largest, by
// memory), with apps named by their id. Where the GPU's driver keeps no busy
// counter (QEMU's virtio-gpu, a Pi 3), the tile says so rather than guessing.

import {
  batch,
  button,
  each,
  graph,
  grid,
  hstack,
  label,
  onCleanup,
  openWindow,
  rect,
  scroll,
  signal,
  stream,
  vstack,
  type ProcessSort,
  type Sample,
  type UiNode,
} from "@idealos/sdk";
import style from "./style.css";
import {
  HISTORY,
  bytes,
  cpuDetail,
  diskRates,
  emptyHistories,
  gpuDetail,
  gpuHeadline,
  memoryDetail,
  memoryHeadline,
  meterWidth,
  netRates,
  percent,
  processCpu,
  processName,
  rate,
  record,
  scaled,
  uptime,
  volumeLine,
  volumeUsed,
} from "./stats.ts";

const SYSMON = "sysmon";
/** Processes listed. */
const PROCESSES = 40;
/** Per-core graphs drawn; a device with more cores shows the first ones. */
const MAX_CORES = 8;
/** How long to wait before watching again after sysmon goes away. */
const RETRY_MS = 3000;

await openWindow({ title: "Activity Monitor", width: 900, height: 700, style }, () => {
  const [sample, setSample] = signal<Sample | null>(null);
  const [hist, setHist] = signal(emptyHistories());
  const [sort, setSort] = signal<ProcessSort>("cpu");
  const [message, setMessage] = signal("Connecting to the system monitor…");

  // One watch at a time, started again when the sort changes or sysmon goes away.
  let cancel = () => {};
  let retry = -1;
  const watch = () => {
    cancel();
    clearTimeout(retry);
    cancel = stream<Sample>(
      SYSMON,
      "watch",
      { processes: PROCESSES, sort: sort() },
      (s) => {
        batch(() => {
          setMessage("");
          setSample(s);
          setHist((h) => record(h, s));
        });
      },
      (e) => {
        if (!e) return;
        setMessage(`The system monitor isn't answering: ${e.message}`);
        retry = setTimeout(watch, RETRY_MS);
      },
    );
  };
  watch();
  onCleanup(() => {
    cancel();
    clearTimeout(retry);
  });
  const sortBy = (s: ProcessSort) => {
    if (s === sort()) return;
    setSort(s);
    watch();
  };

  const s = () => sample();
  const disk = () => (s() ? diskRates(s()!) : { read: 0, write: 0 });
  const net = () => (s() ? netRates(s()!) : { rx: 0, tx: 0 });

  const chart = (values: () => readonly number[], color: string, h: number): UiNode =>
    graph({ values, count: HISTORY, color, h, class: "chart", radius: 4 });

  const tile = (title: string, headline: () => string, ...body: UiNode[]): UiNode =>
    vstack(
      { class: "tile", padding: 10, gap: 6, grow: 1, min_h: 150 },
      hstack(
        { align: "center", gap: 8 },
        label({ text: title, class: "heading", size: 12, weight: "bold", grow: 1 }),
        label({ text: headline, size: 18, weight: "bold" }),
      ),
      ...body,
    );

  const detail = (text: () => string, color = "$muted"): UiNode => label({ text, color, size: 12 });

  // A bar showing how full something is.
  const meter = (fraction: () => number, color: string): UiNode =>
    hstack({ class: "meter", h: 6 }, rect({ w: () => meterWidth(fraction()), h: 6, color }));

  const cpuTile = tile(
    "CPU",
    () => (s() ? percent(s()!.cpu.busy) : "–"),
    chart(() => hist().cpu, "$cpu", 56),
    hstack(
      { gap: 4 },
      ...Array.from({ length: MAX_CORES }, (_, i) =>
        graph({
          values: () => hist().cores[i] ?? [],
          count: HISTORY,
          color: "$cpu",
          // No width of their own, so they share the tile rather than widen it.
          w: 0,
          h: 22,
          grow: 1,
          class: "chart",
          hidden: () => i >= hist().cores.length,
        }),
      ),
    ),
    detail(() => (s() ? cpuDetail(s()!) : "")),
  );

  const memoryTile = tile(
    "Memory",
    () => (s() ? memoryHeadline(s()!) : "–"),
    chart(() => hist().memory, "$memory", 56),
    detail(() => (s() ? memoryDetail(s()!) : "")),
  );

  const gpuTile = tile(
    "GPU",
    () => (s() ? gpuHeadline(s()!.gpu) : "–"),
    graph({ values: () => hist().gpu, count: HISTORY, color: "$gpu", h: 56, class: "chart", radius: 4, hidden: () => hist().gpu.length === 0 }),
    label({ text: () => (s() ? gpuDetail(s()!.gpu) : ""), color: "$muted", size: 12 }),
  );

  const diskTile = tile(
    "Disk",
    () => rate(disk().read + disk().write),
    chart(() => scaled(hist().diskRead, hist().diskWrite), "$read", 26),
    chart(() => scaled(hist().diskWrite, hist().diskRead), "$write", 26),
    hstack(
      { gap: 12 },
      detail(() => `Read ${rate(disk().read)}`, "$read"),
      detail(() => `Write ${rate(disk().write)}`, "$write"),
    ),
  );

  const netTile = tile(
    "Network",
    () => rate(net().rx + net().tx),
    chart(() => scaled(hist().netIn, hist().netOut), "$rx", 26),
    chart(() => scaled(hist().netOut, hist().netIn), "$tx", 26),
    hstack(
      { gap: 12 },
      detail(() => `In ${rate(net().rx)}`, "$rx"),
      detail(() => `Out ${rate(net().tx)}`, "$tx"),
    ),
  );

  const storageTile = tile(
    "Storage",
    () => {
      const vols = s()?.volumes ?? [];
      return vols.length > 0 ? `${bytes(vols.reduce((a, v) => a + v.available, 0))} free` : "–";
    },
    each(
      () => s()?.volumes ?? [],
      (v) => v.mount,
      (v) => vstack({ gap: 3 }, detail(() => volumeLine(v()), "$text"), meter(() => volumeUsed(v()), "$accent")),
      { gap: 8 },
    ),
    detail(() => (s() ? `Up ${uptime(s()!.uptime_secs)} · ${s()!.process_count} processes` : "")),
  );

  const heading = (text: string, w: number, by?: ProcessSort): UiNode =>
    by
      ? button({
          label: () => (sort() === by ? `${text} ▾` : text),
          class: () => (sort() === by ? "flat sorted" : "flat"),
          w,
          onClick: () => sortBy(by),
        })
      : label({ text, class: "heading", size: 12, weight: "bold", w, align: "center" });

  const cell = (text: () => string, w: number): UiNode => label({ text, w, align: "center", size: 13 });

  return vstack(
    { padding: 12, gap: 10, grow: 1 },
    label({ text: message, color: "$muted", hidden: () => !message() }),
    grid({ columns: 3, gap: 10 }, cpuTile, memoryTile, gpuTile, diskTile, netTile, storageTile),
    hstack(
      { align: "center", gap: 8, padding: [0, 8] },
      label({ text: "Process", class: "heading", size: 12, weight: "bold", grow: 1 }),
      heading("CPU", 90, "cpu"),
      heading("Memory", 100, "memory"),
      heading("Threads", 70),
      heading("PID", 70),
    ),
    scroll(
      { grow: 1 },
      each(
        () => s()?.processes ?? [],
        (p) => String(p.pid),
        (p) =>
          hstack(
            { align: "center", gap: 8, padding: [3, 8] },
            label({ text: () => processName(p()), grow: 1, size: 13 }),
            cell(() => processCpu(p().cpu), 90),
            cell(() => bytes(p().memory), 100),
            cell(() => String(p().threads), 70),
            cell(() => String(p().pid), 70),
          ),
        { gap: 0 },
      ),
    ),
  );
});
