// Widgets that show what's going on: the weather, today's to-dos, the newest
// unread news and how busy the device is. Each wakes only for its own timer
// or a change in the database.

import {
  button,
  db,
  each,
  effect,
  hstack,
  icon,
  label,
  memo,
  onCleanup,
  rect,
  request,
  signal,
  stored,
  untrack,
  vstack,
  type IconName,
  type Sample,
  type Weather,
  type WidgetKind,
} from "@idealos/sdk";
import {
  dayOf,
  degrees,
  meters,
  newsItem,
  placeOf,
  shortAgo,
  todayQuery,
  todayTasks,
  unreadQuery,
  weatherIcon,
  type Meter,
} from "./model.ts";

/** Something to say where a widget has nothing to show. */
const note = (text: () => string) => label({ text, color: "$muted", size: 13, align: "center" });

// --- Weather -------------------------------------------------------------------

/** How often the weather is asked for: weatherd keeps answers 10 minutes. */
const WEATHER_EVERY = 15 * 60_000;

export const weather: WidgetKind = {
  name: "Weather",
  width: 220,
  height: 120,
  build(w) {
    const place = stored("location.place", placeOf);
    const fahrenheit = stored("weather.fahrenheit", (v) => v === true);
    const [now, setNow] = signal<Weather | null>(null);
    const [problem, setProblem] = signal("");
    const fetchNow = () => {
      const p = place.value();
      if (!p) return;
      request<Weather>("weather", "now", { latitude: p.latitude, longitude: p.longitude })
        .then((r) => {
          setNow(r);
          setProblem("");
        })
        .catch((e: Error) => setProblem(e.message));
    };
    w.every(WEATHER_EVERY, fetchNow);
    // And as soon as the place is known, or changes.
    const where = memo(() => JSON.stringify(place.value()));
    effect(() => {
      where();
      untrack(fetchNow);
    });
    return vstack(
      { padding: [12, 16], gap: 4, grow: 1, align: "stretch", justify: "center" },
      hstack(
        { gap: 10, align: "center", hidden: () => !now() },
        icon({ name: () => weatherIcon(now()?.code ?? 0, now()?.isDay ?? true) as IconName, size: 40, color: "$accent" }),
        label({ text: () => (now() ? degrees(now()!.temperature, fahrenheit.value()) : ""), size: 36, weight: "bold" }),
        vstack(
          { gap: 0 },
          label({ text: () => (now()?.high != null ? `H ${degrees(now()!.high!, fahrenheit.value())}` : ""), size: 12, color: "$muted" }),
          label({ text: () => (now()?.low != null ? `L ${degrees(now()!.low!, fahrenheit.value())}` : ""), size: 12, color: "$muted" }),
        ),
      ),
      label({ text: () => (now() ? `${now()!.description} · ${place.value()?.name ?? ""}` : ""), size: 13, truncate: true, hidden: () => !now() }),
      note(() => {
        if (!place.value()) return "Choose where you are in Settings › Date & Time.";
        return problem() ? `No weather: ${problem()}` : now() ? "" : "Asking for the weather…";
      }),
    );
  },
};

// --- Today's to-dos ------------------------------------------------------------

export const tasks: WidgetKind = {
  name: "Today",
  width: 240,
  height: 200,
  build(w) {
    // The day, which changes the query at midnight: a new live query, the
    // old one closed.
    const minute = w.tick(60_000);
    const today = memo(() => dayOf(minute()));
    let live: db.Live | undefined;
    const follow = memo(() => {
      live?.close();
      live = db.live(todayQuery(today()));
      return live;
    });
    onCleanup(() => live?.close());
    const list = memo(() => todayTasks(follow()(), today()));
    const done = (id: string) => db.update(id, { completed: Date.now() }).catch(() => {});
    return vstack(
      { padding: [10, 12], gap: 6, grow: 1, align: "stretch" },
      hstack(
        { gap: 6, align: "center" },
        icon({ name: "sun", size: 14, color: "$accent" }),
        label({ text: "Today", weight: "bold", grow: 1 }),
        label({ text: () => (list().length ? String(list().length) : ""), color: "$muted", size: 13 }),
      ),
      vstack(
        { gap: 4, grow: 1, align: "stretch" },
        each(
          () => list().slice(0, 6),
          (t) => t.id,
          (t) =>
            hstack(
              { gap: 6, align: "center" },
              button({ icon: "circle", class: () => (t().due ? "task-due" : "task-check"), onClick: () => void done(t().id) }),
              label({ text: () => t().title, truncate: true, grow: 1, size: 13 }),
            ),
        ),
        label({ text: () => (list().length > 6 ? `and ${list().length - 6} more` : ""), color: "$muted", size: 12 }),
        note(() => (follow().ready() && list().length === 0 ? "Nothing for today." : "")),
      ),
    );
  },
};

// --- News ----------------------------------------------------------------------

const NEWS = 5;

export const news: WidgetKind = {
  name: "Unread News",
  width: 280,
  height: 212,
  build(w) {
    const docs = db.live(unreadQuery(NEWS));
    onCleanup(() => docs.close());
    const items = memo(() => docs().map(newsItem));
    // For "5m ago": once a minute is enough.
    const now = w.tick(60_000);
    // In Feeds, which marks it read; if Feeds can't be had, the article on the web.
    const open = (id: string, link: string | null) => {
      request("session", "open", { doc: id }).catch(() => {
        if (link) void request("session", "open_url", { url: link }).catch(() => {});
        void db.update(id, { read: true }).catch(() => {});
      });
    };
    return vstack(
      { padding: [10, 12], gap: 6, grow: 1, align: "stretch" },
      hstack({ gap: 6, align: "center" }, icon({ name: "rss", size: 14, color: "$accent" }), label({ text: "Unread", weight: "bold" })),
      each(
        items,
        (i) => i.id,
        (i) =>
          hstack(
            { gap: 8, align: "center", onClick: () => open(i().id, i().link), class: "news-row" },
            // The title starts at no width and grows into what the age leaves,
            // so it's the title that's cut short, never the age (#981).
            label({ text: () => i().title, truncate: true, grow: 1, w: 0, size: 13 }),
            label({ text: () => shortAgo(i().date, now()), color: "$muted", size: 12 }),
          ),
      ),
      note(() => (docs.ready() && items().length === 0 ? "All read." : "")),
    );
  },
};

// --- System stats --------------------------------------------------------------

/** How often the stats are read: sysmond reads /proc only when asked. */
const STATS_EVERY = 5_000;

const meterRow = (m: () => Meter | undefined) =>
  vstack(
    { gap: 3, align: "stretch", grow: 1, w: 0 },
    hstack(
      { gap: 6 },
      label({ text: () => m()?.label ?? "", size: 12, grow: 1 }),
      label({ text: () => m()?.text ?? "", size: 12, color: "$muted" }),
    ),
    hstack(
      { h: 6, w: "fill", class: "meter" },
      rect({ h: 6, w: () => `${Math.round((m()?.fraction ?? 0) * 100)}%`, color: "$accent" }),
      rect({ h: 6, grow: 1, class: "meter-track" }),
    ),
  );

export const stats: WidgetKind = {
  name: "System",
  width: 220,
  height: 168,
  build(w) {
    const [sample, setSample] = signal<Sample | null>(null);
    const [problem, setProblem] = signal("");
    w.every(STATS_EVERY, () => {
      request<Sample>("sysmon", "sample", {})
        .then((s) => {
          setSample(s);
          setProblem("");
        })
        .catch((e: Error) => setProblem(e.message));
    });
    const rows = memo(() => (sample() ? meters(sample()!) : []));
    return vstack(
      { padding: [10, 12], gap: 8, grow: 1, align: "stretch" },
      each(
        () => rows().map((row) => row.map((m) => m.label)),
        (labels) => labels.join(),
        (labels) =>
          hstack(
            { gap: 12 },
            ...labels().map((l) => meterRow(() => rows().flat().find((m) => m.label === l))),
          ),
        { gap: 8, align: "stretch" },
      ),
      note(() => (problem() ? `No numbers: ${problem()}` : sample() ? "" : "Reading…")),
    );
  },
};
