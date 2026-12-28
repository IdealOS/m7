// Activity Monitor: how busy the device is, from sysmond, about once a second.
//
// Tiles along the top show CPU (all cores, then each), memory, the GPU, the
// compositor's frames, how busy the disk and the database are, network throughput
// and storage, each with a minute of history drawn by the compositor's graph
// widget. Below, the busiest processes (or the largest, by
// memory or GPU memory), with apps named by their id; or, on the Activity tab, the background
// work services are doing for apps (imports, syncs, loading pictures), each with
// its progress; or, on the Scheduled tab, the wakeups apps have set with schedd
// (the Clock's alarms and timers), soonest first. Where the GPU's driver keeps no busy
// counter (QEMU's virtio-gpu, a Pi 3), the tile says so rather than guessing, and so
// for the memory its buffers take.

import {
  batch,
  button,
  countText,
  each,
  graph,
  grid,
  hstack,
  label,
  onCleanup,
  openWindow,
  progressBar,
  rect,
  request,
  scroll,
  signal,
  stream,
  vstack,
  wakeups,
  type ActivityList,
  type FrameStats,
  type ProcessSort,
  type Sample,
  type ScreenInfo,
  type UiNode,
  type Wakeup,
} from "@idealos/sdk";
import style from "./style.css";
import {
  FRAME_BUDGET_MS,
  activityProgress,
  activityTab,
  batteryDetail,
  serviceName,
  HISTORY,
  MIN_GPU_MEMORY_SCALE,
  SMOOTH_FPS,
  bytes,
  cmaLine,
  cpuDetail,
  databaseDetail,
  databaseHeadline,
  diskDetail,
  diskLoad,
  diskRates,
  emptyFrameHistories,
  emptyHistories,
  fpsHeadline,
  frameTimeDetail,
  gpuDetail,
  gpuHeadline,
  gpuMemoryLine,
  memoryDetail,
  memoryHeadline,
  meterWidth,
  ms,
  netRates,
  perSecond,
  percent,
  processCpu,
  processGpu,
  processName,
  rate,
  record,
  recordFrames,
  scaled,
  scaledTo,
  scheduledTab,
  uptime,
  volumeLine,
  volumeUsed,
  wakeupIn,
  wakeupOwner,
  wakeupTime,
} from "./stats.ts";

const SYSMON = "sysmon";
/** The compositor's `screen` method has the last whole second's frames. */
const COMPOSITOR = "compositor";
/** How often the compositor is asked for its frames: it counts them a second at a time. */
const FRAMES_MS = 1000;
/** Processes listed. */
const PROCESSES = 40;
/** Per-core graphs drawn; a device with more cores shows the first ones. */
const MAX_CORES = 8;
/** How long to wait before watching again after sysmon goes away. */
const RETRY_MS = 3000;
/** How often schedd is asked for every app's wakeups (it has no stream of them). */
const WAKEUPS_MS = 5000;

type Tab = "processes" | "activity" | "scheduled";

await openWindow({ title: "Activity Monitor", width: 1100, height: 720, style }, () => {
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
  // The compositor's frames, asked for once a second.
  const [frames, setFrames] = signal<FrameStats | null>(null);
  const [frameHist, setFrameHist] = signal(emptyFrameHistories());
  const askFrames = () =>
    request<ScreenInfo>(COMPOSITOR, "screen", null).then(
      (info) => {
        const f = info.frames ?? null;
        batch(() => {
          setFrames(f);
          if (f) setFrameHist((h) => recordFrames(h, f));
        });
      },
      () => setFrames(null),
    );
  void askFrames();
  const framesTimer = setInterval(askFrames, FRAMES_MS);
  onCleanup(() => clearInterval(framesTimer));

  // The background work going on, as sysmond hears of it, followed for as long
  // as the window's open.
  const [activity, setActivity] = signal<ActivityList>({ activities: [] });
  const [tab, setTab] = signal<Tab>("processes");
  let cancelActivity = () => {};
  let activityRetry = -1;
  const followActivity = () => {
    cancelActivity();
    cancelActivity = stream<ActivityList>(SYSMON, "activity", null, setActivity, (e) => {
      if (!e) return;
      setActivity({ activities: [] });
      activityRetry = setTimeout(followActivity, RETRY_MS);
    });
  };
  followActivity();
  onCleanup(() => {
    cancelActivity();
    clearTimeout(activityRetry);
  });

  // Every app's wakeups, asked of schedd every few seconds, and the time the
  // countdowns are measured from, kept to the second.
  const [scheduled, setScheduled] = signal<Wakeup[]>([]);
  const [scheduledError, setScheduledError] = signal("");
  const [now, setNow] = signal(Date.now());
  const askWakeups = () =>
    wakeups.listAll().then(
      (list) => batch(() => {
        setScheduled(list);
        setScheduledError("");
      }),
      (e: Error) => batch(() => {
        setScheduled([]);
        setScheduledError(`The scheduler isn't answering: ${e.message}`);
      }),
    );
  void askWakeups();
  const wakeupsTimer = setInterval(askWakeups, WAKEUPS_MS);
  const clockTimer = setInterval(() => setNow(Date.now()), 1000);
  onCleanup(() => {
    clearInterval(wakeupsTimer);
    clearInterval(clockTimer);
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
    label({ text: () => (s() ? cmaLine(s()!) : ""), color: "$muted", size: 12, hidden: () => !s()?.memory.cma }),
  );

  const gpuTile = tile(
    "GPU",
    () => (s() ? gpuHeadline(s()!.gpu) : "–"),
    graph({ values: () => hist().gpu, count: HISTORY, color: "$gpu", h: 26, class: "chart", radius: 4, hidden: () => hist().gpu.length === 0 }),
    graph({
      values: () => scaledTo(hist().gpuMemory, MIN_GPU_MEMORY_SCALE),
      count: HISTORY,
      color: "$gpu-memory",
      h: 26,
      class: "chart",
      radius: 4,
      hidden: () => hist().gpuMemory.length === 0,
    }),
    label({ text: () => (s() ? gpuDetail(s()!.gpu) : ""), color: "$muted", size: 12 }),
    label({
      text: () => (s() ? gpuMemoryLine(s()!, hist().gpuMemoryFrom) : ""),
      color: () => (hist().gpuMemory.length > 0 ? "$gpu-memory" : "$muted"),
      size: 12,
      hidden: () => !s()?.gpu,
    }),
  );

  const framesTile = tile(
    "Frames",
    () => fpsHeadline(frames()),
    chart(() => scaledTo(frameHist().fps, SMOOTH_FPS), "$fps", 26),
    chart(() => scaledTo(frameHist().maxMs, FRAME_BUDGET_MS), "$frame-max", 26),
    hstack(
      { gap: 12 },
      detail(() => `Average ${frames() ? ms(frames()!.avg_ms) : "–"}`),
      detail(() => `Worst ${frames() ? ms(frames()!.max_ms) : "–"}`, "$frame-max"),
    ),
    detail(frameTimeDetail),
  );

  // Half a tile's width: a graph and what it shows.
  const half = (values: () => readonly number[], text: () => string, color: string): UiNode =>
    vstack({ gap: 4, grow: 1, w: 0 }, chart(values, color, 26), detail(text, color));

  const diskTile = tile(
    "Disk",
    () => (s() ? percent(diskLoad(s()!).busy) : "–"),
    chart(() => hist().disk, "$disk", 26),
    hstack(
      { gap: 8 },
      half(() => scaled(hist().diskRead, hist().diskWrite), () => `Read ${rate(disk().read)}`, "$read"),
      half(() => scaled(hist().diskWrite, hist().diskRead), () => `Write ${rate(disk().write)}`, "$write"),
    ),
    detail(() => (s() ? diskDetail(s()!) : "")),
  );

  const databaseTile = tile(
    "Database",
    () => (s() ? databaseHeadline(s()!.database) : "–"),
    chart(() => hist().database, "$database", 26),
    hstack(
      { gap: 8 },
      half(() => hist().databaseReads, () => `${perSecond(s()?.database?.reads)} reads/s`, "$read"),
      half(() => hist().databaseWrites, () => `${perSecond(s()?.database?.writes)} writes/s`, "$write"),
    ),
    detail(() => databaseDetail(s()?.database)),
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
    detail(() => (s() ? `Up ${uptime(s()!.uptime_secs)} · ${countText(s()!.process_count, "process", "processes")}` : "")),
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

  const tabButton = (text: () => string, which: Tab): UiNode =>
    button({
      label: text,
      class: () => (tab() === which ? "flat sorted" : "flat"),
      onClick: () => setTab(which),
    });

  const processes = vstack(
    { grow: 1, gap: 4, hidden: () => tab() !== "processes" },
    hstack(
      { align: "center", gap: 8, padding: [0, 8] },
      label({ text: "Process", class: "heading", size: 12, weight: "bold", grow: 1 }),
      heading("CPU", 90, "cpu"),
      heading("Memory", 100, "memory"),
      heading("GPU memory", 120, "gpu"),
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
            cell(() => processGpu(p()), 120),
            cell(() => String(p().threads), 70),
            cell(() => String(p().pid), 70),
          ),
        { gap: 0 },
      ),
    ),
  );

  const activities = vstack(
    { grow: 1, gap: 4, hidden: () => tab() !== "activity" },
    hstack(
      { padding: 8, hidden: () => activity().activities.length > 0 },
      label({ text: "Nothing is loading in the background.", color: "$muted" }),
    ),
    scroll(
      { grow: 1 },
      each(
        () => activity().activities,
        (a) => `${a.service}/${a.id}`,
        (a) =>
          vstack(
            { class: "tile", padding: 10, gap: 6 },
            hstack(
              { align: "center", gap: 8 },
              label({ text: () => a().title, weight: "bold", size: 13, grow: 1 }),
              label({ text: () => serviceName(a().service), class: "heading", size: 12 }),
            ),
            progressBar({ value: () => activityProgress(a()), text: () => a().progress != null }),
          ),
        { gap: 8 },
      ),
    ),
  );

  const scheduledList = vstack(
    { grow: 1, gap: 4, hidden: () => tab() !== "scheduled" },
    hstack(
      { padding: 8, hidden: () => scheduled().length > 0 },
      label({
        text: () => scheduledError() || "No app has asked to be woken.",
        color: "$muted",
      }),
    ),
    hstack(
      { align: "center", gap: 8, padding: [0, 8], hidden: () => scheduled().length === 0 },
      label({ text: "Wakeup", class: "heading", size: 12, weight: "bold", grow: 1 }),
      heading("App", 140),
      heading("When", 160),
      heading("Due", 130),
    ),
    scroll(
      { grow: 1 },
      each(
        scheduled,
        (w) => `${w.app ?? ""}/${w.key}`,
        (w) =>
          hstack(
            { align: "center", gap: 8, padding: [3, 8] },
            label({ text: () => w().key, grow: 1, size: 13 }),
            cell(() => wakeupOwner(w().app), 140),
            cell(() => wakeupTime(w().at, now()), 160),
            cell(() => wakeupIn(w().at, now()), 130),
          ),
        { gap: 0 },
      ),
    ),
  );

  return vstack(
    { padding: 12, gap: 10, grow: 1 },
    label({ text: message, color: "$muted", hidden: () => !message() }),
    grid(
      { columns: 4, gap: 10 },
      cpuTile,
      memoryTile,
      gpuTile,
      framesTile,
      diskTile,
      databaseTile,
      netTile,
      storageTile,
    ),
    hstack(
      { class: "tile", padding: 10, gap: 12, align: "center", hidden: () => !s()?.battery },
      label({ text: "Battery", class: "heading", size: 12, weight: "bold" }),
      label({ text: () => percent((s()?.battery?.percent ?? 0) / 100), size: 18, weight: "bold" }),
      vstack({ grow: 1, w: 0 }, meter(() => (s()?.battery?.percent ?? 0) / 100, "$accent")),
      detail(() => batteryDetail(s()?.battery)),
    ),
    hstack(
      { gap: 4 },
      tabButton(() => "Processes", "processes"),
      tabButton(() => activityTab(activity().activities.length), "activity"),
      tabButton(() => scheduledTab(scheduled().length), "scheduled"),
    ),
    processes,
    activities,
    scheduledList,
  );
});
