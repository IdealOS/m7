// What Activity Monitor shows, worked out from sysmond's samples: the histories
// the graphs draw, and how numbers read. Kept free of UI so it can be tested.

import type { Activity, FrameStats, Gpu, Process, Progress, Sample, Volume } from "@idealos/sdk";

/** How many samples each graph shows: a minute, at one a second. */
export const HISTORY = 60;

/** The smallest full scale for a rate graph, so an idle disk or network doesn't
 * blow a few bytes up to a full-height bar. */
export const MIN_RATE_SCALE = 64 * 1024;

/** Each graph's history, oldest first, newest at most `HISTORY` long. CPU, memory
 * and GPU are fractions (0 to 1); rates are bytes per second. */
export interface Histories {
  /** The uptime of the last sample recorded, so a sample sent twice (a watch
   * restarted with another sort repeats the last one) is recorded once. */
  at: number;
  cpu: number[];
  cores: number[][];
  memory: number[];
  /** Empty where the GPU isn't measured. */
  gpu: number[];
  diskRead: number[];
  diskWrite: number[];
  netIn: number[];
  netOut: number[];
}

export const emptyHistories = (): Histories => ({
  at: -1,
  cpu: [],
  cores: [],
  memory: [],
  gpu: [],
  diskRead: [],
  diskWrite: [],
  netIn: [],
  netOut: [],
});

/** `values` with `v` added, keeping the newest `cap`. A new array (signals compare by value). */
export function pushed(values: readonly number[], v: number, cap = HISTORY): number[] {
  const next = [...values, Number.isFinite(v) ? v : 0];
  return next.length > cap ? next.slice(next.length - cap) : next;
}

const sum = (xs: readonly number[]): number => xs.reduce((a, b) => a + b, 0);

/** Total read and write rates over every disk. */
export function diskRates(s: Sample): { read: number; write: number } {
  return { read: sum(s.disks.map((d) => d.read_rate)), write: sum(s.disks.map((d) => d.write_rate)) };
}

/** Total receive and send rates over every interface. */
export function netRates(s: Sample): { rx: number; tx: number } {
  return { rx: sum(s.net.map((n) => n.rx_rate)), tx: sum(s.net.map((n) => n.tx_rate)) };
}

/** Memory in use, as a fraction of all of it. */
export function memoryUsed(s: Sample): number {
  return s.memory.total > 0 ? s.memory.used / s.memory.total : 0;
}

/** The histories with sample `s` added (unless it was already). */
export function record(h: Histories, s: Sample): Histories {
  if (s.uptime_secs <= h.at) return h;
  const disk = diskRates(s);
  const net = netRates(s);
  const busy = s.gpu?.busy;
  return {
    at: s.uptime_secs,
    cpu: pushed(h.cpu, s.cpu.busy),
    cores: s.cpu.cores.map((c, i) => pushed(h.cores[i] ?? [], c)),
    memory: pushed(h.memory, memoryUsed(s)),
    gpu: typeof busy === "number" ? pushed(h.gpu, busy) : [],
    diskRead: pushed(h.diskRead, disk.read),
    diskWrite: pushed(h.diskWrite, disk.write),
    netIn: pushed(h.netIn, net.rx),
    netOut: pushed(h.netOut, net.tx),
  };
}

/** Rates scaled to 0..1 for a graph, against the largest of them (and of each
 * series sharing the graph's scale), never less than `MIN_RATE_SCALE`. */
export function scaled(values: readonly number[], ...sharing: (readonly number[])[]): number[] {
  const top = Math.max(MIN_RATE_SCALE, ...values, ...sharing.flat());
  return values.map((v) => v / top);
}

/** Bytes as people read them, in powers of 1024 named like the rest of the
 * system (Files shows "16.0 GB"): "512 B", "1.5 KB", "812 MB", "1.8 GB". */
export function bytes(n: number): string {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let v = Math.max(0, n);
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  if (i === 0) return `${Math.round(v)} B`;
  return `${v < 10 ? v.toFixed(1) : Math.round(v)} ${units[i]}`;
}

/** A rate: "0 B/s", "1.2 MB/s". */
export const rate = (bytesPerSec: number): string => `${bytes(bytesPerSec)}/s`;

/** A fraction as a whole percentage: "23%". */
export const percent = (fraction: number): string => `${Math.round(Math.max(0, fraction) * 100)}%`;

/** A process's CPU, in cores, as a percentage of one core (it can pass 100% on
 * several cores, as in other activity monitors): "0.4%", "12%", "180%". */
export function processCpu(cores: number): string {
  const p = Math.max(0, cores) * 100;
  if (p === 0) return "0%";
  return p < 10 ? `${p.toFixed(1)}%` : `${Math.round(p)}%`;
}

/** How long the device has been up: "45 s", "12 min", "3 h 7 min", "2 d 4 h". */
export function uptime(secs: number): string {
  const s = Math.floor(Math.max(0, secs));
  const d = Math.floor(s / 86400);
  const h = Math.floor((s % 86400) / 3600);
  const m = Math.floor((s % 3600) / 60);
  if (d > 0) return `${d} d ${h} h`;
  if (h > 0) return `${h} h ${m} min`;
  if (m > 0) return `${m} min`;
  return `${s} s`;
}

/** The CPU tile's second line: cores and load. */
export function cpuDetail(s: Sample): string {
  const n = s.cpu.cores.length;
  const load = s.cpu.load.map((l) => l.toFixed(2)).join(" ");
  return `${n} core${n === 1 ? "" : "s"} · load ${load}`;
}

/** The memory tile's lines. */
export function memoryHeadline(s: Sample): string {
  return `${bytes(s.memory.used)} of ${bytes(s.memory.total)}`;
}

export function memoryDetail(s: Sample): string {
  const swap = s.memory.swap_total > 0 ? `swap ${bytes(s.memory.swap_used)} of ${bytes(s.memory.swap_total)}` : "no swap";
  return `${bytes(s.memory.cached)} cached · ${swap}`;
}

/** A GPU driver's name as people know the hardware. */
export function gpuName(driver: string): string {
  const known: Record<string, string> = { v3d: "VideoCore VI (V3D)", vc4: "VideoCore IV", virtio_gpu: "virtio-gpu" };
  return known[driver] ?? driver;
}

/** What the GPU tile says: a percentage, or plainly that it can't be measured. */
export function gpuHeadline(gpu: Gpu | null | undefined): string {
  if (!gpu) return "No GPU";
  return typeof gpu.busy === "number" ? percent(gpu.busy) : "Not measured";
}

export function gpuDetail(gpu: Gpu | null | undefined): string {
  if (!gpu) return "This device has no graphics processor the system can see.";
  if (typeof gpu.busy !== "number") return `${gpuName(gpu.driver)}: its driver doesn't report how busy it is.`;
  const engines = (gpu.engines ?? []).filter((e) => e.busy >= 0.005).map((e) => `${e.name} ${percent(e.busy)}`);
  return `${gpuName(gpu.driver)}${engines.length > 0 ? ` · ${engines.join(", ")}` : " · idle"}`;
}

/** A volume's line: "/data: 3.0 GB of 28 GB used". */
export function volumeLine(v: Volume): string {
  return `${v.mount}: ${bytes(v.used)} of ${bytes(v.total)} used`;
}

/** A volume's fill, 0 to 1. */
export const volumeUsed = (v: Volume): number => (v.total > 0 ? v.used / v.total : 0);

/** What a process is called in the list: its app's id, else its program. */
export function processName(p: Process): string {
  return p.app ?? p.name;
}

/** A whole-number width for a meter, as a percentage the layout takes ("33%"). */
export function meterWidth(fraction: number): `${number}%` {
  return `${Math.round(Math.min(1, Math.max(0, fraction)) * 100)}%`;
}

/** The frame rate a smooth screen draws at, and the least a frame-rate graph's
 * full scale is, so a few frames don't fill it. */
export const SMOOTH_FPS = 60;

/** The time one frame has at [`SMOOTH_FPS`], in ms: the least a frame-time
 * graph's full scale is. */
export const FRAME_BUDGET_MS = 1000 / SMOOTH_FPS;

/** The compositor's last minute of frames, oldest first, one entry a second:
 * frames drawn, and the CPU time they took on average and at worst (ms). */
export interface FrameHistories {
  fps: number[];
  avgMs: number[];
  maxMs: number[];
}

export const emptyFrameHistories = (): FrameHistories => ({ fps: [], avgMs: [], maxMs: [] });

/** The frame histories with the compositor's last second `f` added. */
export function recordFrames(h: FrameHistories, f: FrameStats): FrameHistories {
  return { fps: pushed(h.fps, f.fps), avgMs: pushed(h.avgMs, f.avg_ms), maxMs: pushed(h.maxMs, f.max_ms) };
}

/** Values scaled to 0..1 for a graph, against the largest of them, never less than `floor`. */
export function scaledTo(values: readonly number[], floor: number): number[] {
  const top = Math.max(floor, ...values);
  return values.map((v) => v / top);
}

/** A time in ms: "0.8 ms", "16.7 ms", "120 ms". */
export function ms(v: number): string {
  const t = Math.max(0, v);
  return t < 100 ? `${t.toFixed(1)} ms` : `${Math.round(t)} ms`;
}

/** The frame-rate tile's headline: "60 fps", or "Idle" when nothing was drawn. */
export function fpsHeadline(f: FrameStats | null | undefined): string {
  if (!f) return "–";
  return f.fps > 0 ? `${f.fps} fps` : "Idle";
}

export function fpsDetail(f: FrameStats | null | undefined): string {
  if (!f) return "";
  if (f.fps === 0) return "Nothing on screen changed in the last second.";
  return f.fps >= SMOOTH_FPS - 2 ? "Drawing every frame: something moves." : "Redrawn only when something changes.";
}

/** The frame-time tile's headline: the average, while anything was drawn. */
export function frameTimeHeadline(f: FrameStats | null | undefined): string {
  if (!f) return "–";
  return f.fps > 0 ? ms(f.avg_ms) : "–";
}

/** What the frame times mean: CPU time, against the time a frame has. */
export const frameTimeDetail = (): string => `CPU time a frame · ${ms(FRAME_BUDGET_MS)} keeps ${SMOOTH_FPS} fps`;

/** Who's doing a piece of background work, for people: the service's own name, capitalised, or a friendlier one. */
const SERVICE_NAMES: Record<string, string> = {
  import: "Import",
  mail: "Mail",
  feed: "Feeds",
  jellyfin: "Jellyfin",
  backup: "Backup",
};
export function serviceName(service: string): string {
  return SERVICE_NAMES[service] ?? (service ? service[0]!.toUpperCase() + service.slice(1) : "");
}

/** What a progress bar shows for an activity: its progress, or (when the service can't say) work under way. */
export const activityProgress = (a: Activity): Progress => a.progress ?? { done: 0, unit: "items" };

/** The tab's label: "Activity", with how many are running. */
export const activityTab = (n: number): string => (n > 0 ? `Activity (${n})` : "Activity");
