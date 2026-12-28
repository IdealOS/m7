// Histories, scales and how numbers read in Activity Monitor.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { Sample } from "@idealos/sdk";
import {
  FRAME_BUDGET_MS,
  activityProgress,
  activityTab,
  batteryDetail,
  serviceName,
  HISTORY,
  MIN_RATE_SCALE,
  bytes,
  cmaLine,
  cpuDetail,
  databaseDetail,
  databaseHeadline,
  diskDetail,
  diskLoad,
  emptyFrameHistories,
  emptyHistories,
  fpsHeadline,
  gpuDetail,
  gpuHeadline,
  gpuMemoryLine,
  memoryDetail,
  memoryHeadline,
  meterWidth,
  ms,
  perSecond,
  percent,
  processCpu,
  processGpu,
  processName,
  pushed,
  scheduledTab,
  wakeupIn,
  wakeupOwner,
  wakeupTime,
  rate,
  record,
  recordFrames,
  scaled,
  scaledTo,
  uptime,
  volumeLine,
  volumeUsed,
} from "../src/stats.ts";

const MiB = 1024 ** 2;
const GiB = 1024 ** 3;

function sample(over: Partial<Sample> = {}): Sample {
  return {
    uptime_secs: 100,
    interval_secs: 1,
    cpu: { busy: 0.25, cores: [0.5, 0, 0.25, 0.25], load: [0.22, 0.06, 0.02] },
    memory: { total: 2 * GiB, available: 1.5 * GiB, used: 0.5 * GiB, cached: 400 * MiB, swap_total: 0, swap_used: 0 },
    gpu: { driver: "v3d", busy: 0.3, engines: [{ name: "render", busy: 0.3 }, { name: "bin", busy: 0.04 }, { name: "tfu", busy: 0 }] },
    volumes: [{ mount: "/data", total: 28 * GiB, available: 24 * GiB, used: 3 * GiB }],
    disks: [{ name: "mmcblk0", read_rate: 1000, write_rate: 24, busy: 0.4, wait_ms: 4.25, read_total: 0, written_total: 0 }],
    database: { busy: 0.5, store_busy: 0.5, readers_busy: 0.1, reads: 41.2, writes: 3, waiting: 0, read_rate: 0, write_rate: 270 * 1024 },
    net: [
      { name: "eth0", rx_rate: 0, tx_rate: 0, rx_total: 0, tx_total: 0 },
      { name: "wlan0", rx_rate: 2048, tx_rate: 512, rx_total: 0, tx_total: 0 },
    ],
    process_count: 96,
    processes: [],
    ...over,
  };
}

test("histories keep the newest minute", () => {
  let values: number[] = [];
  for (let i = 0; i < HISTORY + 5; i++) values = pushed(values, i);
  assert.equal(values.length, HISTORY);
  assert.equal(values[0], 5);
  assert.equal(values.at(-1), HISTORY + 4);
  assert.deepEqual(pushed([1], Number.NaN), [1, 0], "a bad number reads as nothing");
  const before = [1, 2];
  assert.notEqual(pushed(before, 3), before, "a new array each time");
});

test("a sample adds a point to every graph, once", () => {
  const h1 = record(emptyHistories(), sample());
  assert.deepEqual(h1.cpu, [0.25]);
  assert.deepEqual(h1.cores, [[0.5], [0], [0.25], [0.25]]);
  assert.deepEqual(h1.memory, [0.25]);
  assert.deepEqual(h1.gpu, [0.3]);
  assert.deepEqual([h1.diskRead, h1.diskWrite, h1.netIn, h1.netOut], [[1000], [24], [2048], [512]]);
  // The same sample again (a restarted watch repeats it) changes nothing.
  assert.equal(record(h1, sample()), h1);
  const h2 = record(h1, sample({ uptime_secs: 101, gpu: { driver: "virtio_gpu", engines: [] } }));
  assert.deepEqual(h2.cpu, [0.25, 0.25]);
  assert.deepEqual(h2.gpu, [], "an unmeasured GPU has no graph");
});

test("rate graphs share a scale with a floor", () => {
  assert.deepEqual(scaled([0, MIN_RATE_SCALE / 2]), [0, 0.5], "small rates stay small");
  assert.deepEqual(scaled([100_000, 200_000], [400_000]), [0.25, 0.5], "against the other series' peak");
});

test("numbers read as people expect", () => {
  assert.equal(bytes(0), "0 B");
  assert.equal(bytes(512), "512 B");
  assert.equal(bytes(1536), "1.5 KB");
  assert.equal(bytes(812 * MiB), "812 MB");
  assert.equal(bytes(1.8 * GiB), "1.8 GB");
  assert.equal(bytes(16 * GiB), "16 GB");
  assert.equal(bytes(1.8 * GiB, "de-DE"), "1,8 GB");
  assert.equal(rate(0), "0 B/s");
  assert.equal(rate(1.25 * MiB), "1.3 MB/s");
  assert.equal(percent(0.234), "23%");
  assert.equal(percent(-1), "0%");
  assert.equal(processCpu(0), "0%");
  assert.equal(processCpu(0.004), "0.4%");
  assert.equal(processCpu(0.123), "12%");
  assert.equal(processCpu(1.8), "180%", "past one core");
  assert.equal(uptime(45), "45 s");
  assert.equal(uptime(12 * 60 + 5), "12 min");
  assert.equal(uptime(3 * 3600 + 7 * 60), "3 h 7 min");
  assert.equal(uptime(2 * 86400 + 4 * 3600 + 59), "2 d 4 h");
  assert.equal(meterWidth(0.334), "33%");
  assert.equal(meterWidth(2), "100%");
});

test("tiles describe the sample", () => {
  const s = sample();
  assert.equal(cpuDetail(s), "4 cores · load 0.22 0.06 0.02");
  assert.equal(memoryHeadline(s), "512 MB of 2.0 GB");
  assert.equal(memoryDetail(s), "400 MB cached · no swap");
  assert.equal(memoryDetail(sample({ memory: { ...s.memory, swap_total: GiB, swap_used: 0 } })), "400 MB cached · swap 0 B of 1.0 GB");
  assert.equal(volumeLine(s.volumes[0]), "/data: 3.0 GB of 28 GB used");
  assert.equal(volumeUsed(s.volumes[0]), 3 / 28);
  assert.equal(volumeUsed({ mount: "/", total: 0, available: 0, used: 0 }), 0);
});

test("GPU memory is graphed and says how it has grown", () => {
  const gpu = (at_least: number, at_most = at_least) => ({ driver: "v3d", engines: [], memory: { at_least, at_most, clients: 2 } });
  const first = sample({ gpu: gpu(200 * MiB) });
  const h1 = record(emptyHistories(), first);
  assert.deepEqual([h1.gpuMemory, h1.gpuMemoryFrom], [[200 * MiB], { at: 100, bytes: 200 * MiB }]);
  assert.equal(gpuMemoryLine(first, h1.gpuMemoryFrom), "Memory 200 MB");
  const later = sample({ uptime_secs: 100 + 7500, gpu: gpu(212 * MiB, 272 * MiB) });
  const h2 = record(h1, later);
  assert.deepEqual(h2.gpuMemory, [200 * MiB, 212 * MiB]);
  assert.equal(gpuMemoryLine(later, h2.gpuMemoryFrom), "Memory 212 MB to 272 MB · +12 MB in 2 h 5 min");
  const less = sample({ uptime_secs: 160, gpu: gpu(150 * MiB) });
  assert.equal(gpuMemoryLine(less, h1.gpuMemoryFrom), "Memory 150 MB · −50 MB in 1 min");
  // Not measured is said, and never drawn as nothing used.
  const unsaid = sample({ uptime_secs: 101, gpu: { driver: "virtio_gpu", engines: [] } });
  const h3 = record(h1, unsaid);
  assert.deepEqual([h3.gpuMemory, h3.gpuMemoryFrom], [[], null]);
  assert.equal(gpuMemoryLine(unsaid, null), "Memory: its driver doesn't report it.");
  assert.equal(gpuMemoryLine(sample({ gpu: null }), null), "");
});

test("a process without the GPU open has a dash, not 0", () => {
  const p = { pid: 1, name: "compositor", cpu: 0, memory: 0, threads: 1 };
  assert.equal(processGpu(p), "–");
  assert.equal(processGpu({ ...p, gpu_memory: { total: 0, shared: 0 } }), "0 B", "open, and holding nothing");
  assert.equal(processGpu({ ...p, gpu_memory: { total: 207 * MiB, shared: 97 * MiB } }), "207 MB");
});

test("contiguous memory comes with why it looks low", () => {
  const s = sample();
  assert.equal(cmaLine(s), "");
  const cma = { total: 512 * MiB, free: 12 * MiB };
  assert.equal(
    cmaLine(sample({ memory: { ...s.memory, cma } })),
    "CMA 12 MB free of 512 MB · low is normal: files are cached in it",
  );
});

test("the GPU tile says plainly what can't be measured", () => {
  assert.equal(gpuHeadline(sample().gpu), "30%");
  assert.equal(gpuDetail(sample().gpu), "VideoCore VI (V3D) · render 30%, bin 4%");
  const idle = { driver: "v3d", busy: 0, engines: [{ name: "render", busy: 0 }] };
  assert.equal(gpuDetail(idle), "VideoCore VI (V3D) · idle");
  const virtio = { driver: "virtio_gpu", engines: [] };
  assert.equal(gpuHeadline(virtio), "Not measured");
  assert.equal(gpuDetail(virtio), "virtio-gpu: its driver doesn't report how busy it is.");
  assert.equal(gpuHeadline(null), "No GPU");
  assert.match(gpuDetail(undefined), /no graphics processor/);
});

test("apps are listed by id, other processes by program", () => {
  assert.equal(processName({ pid: 1, name: "app-host", app: "org.idealos.notes", cpu: 0, memory: 0, threads: 1 }), "org.idealos.notes");
  assert.equal(processName({ pid: 2, name: "compositor", cpu: 0, memory: 0, threads: 4 }), "compositor");
});

test("the compositor's frames are kept a minute, a second at a time", () => {
  let h = emptyFrameHistories();
  for (let i = 0; i < HISTORY + 5; i++) h = recordFrames(h, { fps: i, avg_ms: 1, max_ms: 2 });
  assert.equal(h.fps.length, HISTORY);
  assert.equal(h.fps.at(-1), HISTORY + 4);
  assert.deepEqual(h.maxMs.slice(0, 2), [2, 2]);
});

test("frame graphs are scaled against a full scale that's at least the floor", () => {
  assert.deepEqual(scaledTo([30, 60], 60), [0.5, 1]);
  assert.deepEqual(scaledTo([60, 120], 60), [0.5, 1]);
  assert.deepEqual(scaledTo([], 60), []);
  assert.ok(Math.abs(FRAME_BUDGET_MS - 16.67) < 0.01);
});

test("the frame tiles read as rates and times, and say when nothing was drawn", () => {
  assert.equal(fpsHeadline({ fps: 60, avg_ms: 2.44, max_ms: 5.1 }), "60 fps");
  assert.equal(fpsHeadline({ fps: 0, avg_ms: 0, max_ms: 0 }), "Idle");
  assert.equal(fpsHeadline(null), "–");
  assert.equal(ms(0.04), "0.0 ms");
  assert.equal(ms(16.66), "16.7 ms");
  assert.equal(ms(120.4), "120 ms");
});

test("background work reads by service, with something to show even without progress", () => {
  assert.equal(serviceName("import"), "Import");
  assert.equal(serviceName("weather"), "Weather");
  assert.equal(serviceName(""), "");
  const a = { service: "mail", id: "sync", title: "Checking mail" };
  assert.deepEqual(activityProgress(a), { done: 0, unit: "items" });
  const p = { done: 3, total: 10, unit: "items" as const };
  assert.equal(activityProgress({ ...a, progress: p }), p);
  assert.equal(activityTab(0), "Activity");
  assert.equal(activityTab(2), "Activity (2)");
});

/** Without the narrow no-break space English puts before AM and PM. */
const plain = (s: string) => s.replace(/\u202f/g, " ");

test("wakeups read as who set them, when, and how soon", () => {
  assert.equal(wakeupOwner("org.idealos.clock"), "Clock");
  assert.equal(wakeupOwner("conn:4"), "conn:4");
  assert.equal(wakeupOwner(undefined), "");

  const now = new Date(2026, 11, 18, 9, 0).getTime();
  assert.equal(plain(wakeupTime(new Date(2026, 11, 18, 7, 30).getTime() + 86_400_000, now, "en-US")), "Sat 7:30 AM");
  assert.equal(plain(wakeupTime(new Date(2026, 11, 18, 21, 5).getTime(), now, "en-US")), "9:05 PM");
  assert.equal(plain(wakeupTime(new Date(2026, 11, 18, 12, 0).getTime(), now, "en-US")), "12:00 PM");
  assert.equal(plain(wakeupTime(new Date(2027, 0, 9, 0, 15).getTime(), now, "en-US")), "Jan 9, 12:15 AM");
  assert.equal(wakeupTime(new Date(2026, 11, 19, 7, 30).getTime(), now, "de-DE"), "Sa., 07:30");
  assert.equal(wakeupTime(new Date(2026, 11, 18, 21, 5).getTime(), now, "de-DE"), "21:05");


  assert.equal(wakeupIn(now + 45_000, now), "in 45 s");
  assert.equal(wakeupIn(now + 12 * 60_000, now), "in 12 min");
  assert.equal(wakeupIn(now + 185 * 60_000, now), "in 3 h 5 min");
  assert.equal(wakeupIn(now + 120 * 60_000, now), "in 2 h");
  assert.equal(wakeupIn(now + 3 * 86_400_000, now), "in 3 days");
  assert.equal(wakeupIn(now - 5000, now), "in 0 s");

  assert.equal(scheduledTab(0), "Scheduled");
  assert.equal(scheduledTab(2), "Scheduled (2)");
});

test("the disk's load is the busiest disk's", () => {
  const card = sample().disks[0]!;
  const s = sample({ disks: [card, { ...card, name: "sda", busy: 0.9, wait_ms: 12 }] });
  assert.equal(diskLoad(s).busy, 0.9);
  assert.equal(diskDetail(s), "12.0 ms a request");
  assert.equal(diskDetail(sample({ disks: [] })), "Idle");
  assert.deepEqual(record(emptyHistories(), s).disk, [0.9]);
});

test("the database's load, and one that doesn't answer", () => {
  const s = sample();
  const db = s.database!;
  assert.equal(databaseHeadline(db), "50%");
  assert.equal(databaseDetail(db), "Writes 270 KB/s to disk");
  assert.equal(databaseDetail({ ...db, waiting: 3, write_rate: null }), "3 waiting");
  const h = record(emptyHistories(), s);
  assert.deepEqual([h.database, h.databaseReads, h.databaseWrites], [[0.5], [0.1], [0.5]]);
  const gone = sample({ uptime_secs: 101, database: null });
  assert.equal(databaseHeadline(gone.database), "Not answering");
  assert.equal(databaseDetail(gone.database), "");
  assert.deepEqual(record(h, gone).database, [0.5, 0], "the graph keeps time");
  assert.deepEqual([perSecond(undefined), perSecond(0), perSecond(0.42), perSecond(41.2)], ["–", "0", "0.4", "41"]);
});

test("the battery's line says what the battery does, and no more", () => {
  const b = { percent: 78, state: "discharging", plugged_in: false } as const;
  assert.equal(
    batteryDetail({ ...b, secs_left: 14252, watts: 5.51, health: 0.828, cycles: 123 }),
    "Discharging · 3 h 57 min left · 5.5 W · 83% health · 123 cycles",
  );
  assert.equal(batteryDetail({ percent: 50, state: "charging", plugged_in: true, secs_left: 4500 }), "Charging · 1 h 15 min until full");
  assert.equal(batteryDetail(b), "Discharging");
  assert.equal(batteryDetail({ percent: 60, state: "not_charging", plugged_in: true }), "Plugged in, not charging");
  assert.equal(batteryDetail(undefined), "");
});
