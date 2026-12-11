// Calendar: the Google account's calendars, which maild keeps in sync, read
// from the database. Read-only for now.
//
// The calendars down the left, each with its colour and a box to show or hide
// it. In the middle a month, each day with its first events, or an agenda of
// the days ahead. On the right the chosen day's events, and the chosen event's
// details: when, where, who, its notes, and links to its video call and to
// Google Calendar. Times are in the device's time zone (Settings' Location).

import style from "./style.css";
import {
  button,
  checkbox,
  db,
  each,
  grid,
  hstack,
  label,
  listStatus,
  memo,
  onCleanup,
  opens,
  openWindow,
  rect,
  scroll,
  signal,
  split,
  toolbar,
  virtualList,
  vstack,
  weekdayNames,
  type UiNode,
} from "@idealos/sdk";
import {
  agenda,
  byDay,
  calOf,
  dayTitle,
  DEFAULT_COLOR,
  eventOf,
  isWebLink,
  mapLink,
  monthCells,
  monthTitle,
  notesText,
  personText,
  responseText,
  syncText,
  timeText,
  todayIn,
  weeksIn,
  type CalEvent,
} from "./calendar.ts";

/** Events a month's day shows before "+2 more". */
const CHIPS = 3;
/** An agenda or day list row. */
const ROW = 48;
/** How far ahead the agenda looks, in days (maild keeps 90). */
const AGENDA_DAYS = 90;

await openWindow({ title: "Calendar", width: 1120, height: 740, style }, () => {
  const calDocs = db.live({ type: "Calendar", limit: 500 });
  const eventDocs = db.live({ type: "Event", limit: 10_000 });
  const accountDocs = db.live({ type: "MailAccount", limit: 1 });
  onCleanup(() => {
    calDocs.close();
    eventDocs.close();
    accountDocs.close();
  });

  const tz = Temporal.Now.timeZoneId();
  const [now, setNow] = signal(Date.now());
  const tick = setInterval(() => setNow(Date.now()), 60_000);
  onCleanup(() => clearInterval(tick));
  const today = memo(() => todayIn(now(), tz));

  const [view, setView] = signal<"month" | "agenda">("month");
  /** Any day of the month shown. */
  const [month, setMonth] = signal(todayIn(Date.now(), tz));
  const [day, setDay] = signal(todayIn(Date.now(), tz));
  const [openId, setOpenId] = signal<string | null>(null);
  const [problem, setProblem] = signal("");

  // Primary first, then by name.
  const cals = memo(() =>
    calDocs()
      .map(calOf)
      .sort((a, b) => Number(b.primary) - Number(a.primary) || a.name.localeCompare(b.name)),
  );
  const colorOf = memo(() => new Map(cals().map((c) => [c.calendarId, c.color])));
  const nameOf = memo(() => new Map(cals().map((c) => [c.calendarId, c.name])));
  const shownCals = memo(() => new Set(cals().filter((c) => !c.hidden).map((c) => c.calendarId)));
  const allEvents = memo(() => eventDocs().map(eventOf));
  const events = memo(() => allEvents().filter((e) => shownCals().has(e.calendar)));
  const days = memo(() => byDay(events(), tz));
  const eventsOn = (d: Temporal.PlainDate) => days().get(d.toString()) ?? [];
  const color = (e: CalEvent | undefined) => (e ? (colorOf().get(e.calendar) ?? DEFAULT_COLOR) : DEFAULT_COLOR);
  const opened = (): CalEvent | null => events().find((e) => e.id === openId()) ?? null;

  const open = async (url: string, what: string) => {
    if (!isWebLink(url)) return setProblem(`That ${what} isn't a web link.`);
    try {
      setProblem("");
      await opens.openUrl(url);
    } catch (err) {
      setProblem(`Couldn't open the ${what}: ${(err as Error).message}`);
    }
  };
  const pickDay = (d: Temporal.PlainDate) => {
    setDay(d);
    setOpenId(null);
  };
  const goToday = () => {
    setMonth(today());
    pickDay(today());
  };
  const step = (by: number) => {
    const m = month().with({ day: 1 }).add({ months: by });
    setMonth(m);
    pickDay(m.month === today().month && m.year === today().year ? today() : m);
  };
  const showCal = async (id: string, show: boolean) => {
    try {
      await db.update(id, { hidden: show ? null : true });
    } catch (err) {
      setProblem(`Couldn't change it: ${(err as Error).message}`);
    }
  };

  // --- The calendars -------------------------------------------------------------
  const sidebar = vstack(
    { grow: 1, class: "sidebar" },
    hstack({ padding: [14, 14, 8, 14] }, label({ text: "Calendars", size: 13, weight: "bold", color: "$muted" })),
    listStatus({ loading: calDocs.loading, empty: () => (calDocs.ready() && cals().length === 0 ? "No calendars yet." : "") }),
    scroll(
      { grow: 1 },
      each(
        cals,
        (c) => c.id,
        (c) =>
          vstack(
            { gap: 2, padding: [4, 14] },
            hstack(
              { gap: 8, align: "center" },
              rect({ w: 12, h: 12, radius: 3, color: () => c().color }),
              checkbox({ label: () => c().name, checked: () => !c().hidden, onChange: (v) => void showCal(c().id, v), grow: 1 }),
            ),
            label({ text: () => c().error, size: 11, class: "err", hidden: () => c().error === "" }),
          ),
        { gap: 0 },
      ),
    ),
    hstack(
      { padding: 12 },
      label({ text: () => syncText(accountDocs()[0], allEvents().length, now()), size: 12, color: "$muted", grow: 1 }),
    ),
  );

  // --- The month -----------------------------------------------------------------
  const cells = memo(() => monthCells(month()));
  const cellClass = (i: number) => () => {
    const d = cells()[i]!;
    const parts = ["day"];
    if (d.month !== month().month) parts.push("day-out");
    if (d.equals(day())) parts.push("day-chosen");
    return parts.join(" ");
  };
  const chip = (i: number, n: number) => {
    const e = () => eventsOn(cells()[i]!)[n];
    return button({
      label: () => {
        const x = e();
        if (!x) return "";
        return x.allDay ? x.title || "(No title)" : `${timeText(x, tz).split(" – ")[0]} ${x.title || "(No title)"}`;
      },
      hidden: () => e() === undefined,
      size: 11,
      class: "event-chip",
      w: "100%",
      min_w: 0,
      color: () => color(e()),
      text_color: "#ffffff",
      h: 20,
      onClick: () => {
        const x = e();
        if (!x) return;
        setDay(cells()[i]!);
        setOpenId(x.id);
      },
    });
  };
  const cell = (i: number) =>
    vstack(
      { class: cellClass(i), gap: 2, padding: 4, align: "stretch", grow: 1, w: 0, min_w: 0, min_h: 0 },
      hstack(
        {},
        button({
          label: () => String(cells()[i]!.day),
          class: () => (cells()[i]!.equals(today()) ? "day-num day-today" : "day-num"),
          size: 12,
          w: 28,
          h: 24,
          onClick: () => pickDay(cells()[i]!),
        }),
      ),
      ...Array.from({ length: CHIPS }, (_, n) => chip(i, n)),
      label({
        text: () => `+${eventsOn(cells()[i]!).length - CHIPS} more`,
        size: 11,
        color: "$muted",
        hidden: () => eventsOn(cells()[i]!).length <= CHIPS,
      }),
    );
  const week = (w: number) =>
    hstack(
      { gap: 0, grow: 1, h: 0, min_h: 0, align: "stretch", hidden: () => w >= weeksIn(month()) },
      ...Array.from({ length: 7 }, (_, d) => cell(w * 7 + d)),
    );
  const monthView = vstack(
    { grow: 1, align: "stretch", hidden: () => view() !== "month" },
    grid({ columns: 7, gap: 0, padding: [0, 0, 4, 0] }, ...weekdayNames().map((n) => label({ text: n, size: 12, color: "$muted", align: "center" }))),
    vstack({ grow: 1, gap: 0, align: "stretch", class: "month" }, ...Array.from({ length: 6 }, (_, w) => week(w))),
  );

  // --- The agenda ----------------------------------------------------------------
  type Row = { kind: "day"; day: Temporal.PlainDate } | { kind: "event"; event: CalEvent; day: Temporal.PlainDate };
  const agendaRows = memo((): Row[] =>
    agenda(events(), today(), AGENDA_DAYS, tz).flatMap((g): Row[] => [
      { kind: "day", day: g.day },
      ...g.events.map((event): Row => ({ kind: "event", event, day: g.day })),
    ]),
  );
  /** A row of a list of events: its colour, title and time. */
  const eventRow = (e: () => CalEvent | undefined, hidden: () => boolean) =>
    hstack(
      { gap: 10, align: "center", padding: [0, 12], hidden },
      rect({ w: 4, h: 32, radius: 2, color: () => color(e()) }),
      vstack(
        { gap: 2, grow: 1 },
        label({ text: () => e()?.title || "(No title)", weight: "bold", truncate: true }),
        label({
          text: () => {
            const x = e();
            if (!x) return "";
            const where = x.location ? ` · ${x.location}` : "";
            return `${timeText(x, tz)}${where}`;
          },
          size: 12,
          color: "$muted",
          truncate: true,
        }),
      ),
    );
  const agendaRow = (i: number) => {
    const r = () => agendaRows()[i];
    return vstack(
      { grow: 1 },
      hstack(
        { padding: [18, 12, 0, 12], hidden: () => r()?.kind !== "day" },
        label({ text: () => (r() ? dayTitle(r()!.day, today()) : ""), weight: "bold", color: "$accent", truncate: true }),
      ),
      eventRow(
        () => {
          const x = r();
          return x?.kind === "event" ? x.event : undefined;
        },
        () => r()?.kind !== "event",
      ),
    );
  };
  const agendaView = vstack(
    { grow: 1, hidden: () => view() !== "agenda" },
    listStatus({
      loading: eventDocs.loading,
      empty: () => (eventDocs.ready() && agendaRows().length === 0 ? "Nothing in the next 90 days." : ""),
    }),
    virtualList(
      {
        count: () => agendaRows().length,
        rowHeight: ROW,
        grow: 1,
        selectable: "single",
        selected: () => {
          const i = agendaRows().findIndex((r) => r.kind === "event" && r.event.id === openId());
          return i >= 0 ? [i] : [];
        },
        onSelectionChange: (rows) => {
          const r = agendaRows()[rows[0] ?? -1];
          if (r?.kind === "event") {
            setDay(r.day);
            setOpenId(r.event.id);
          }
        },
      },
      agendaRow,
    ),
  );

  // --- The day and the event -------------------------------------------------------
  const dayEvents = memo(() => eventsOn(day()));
  const dayList = vstack(
    { h: 290, class: "day-list", hidden: () => view() !== "month" },
    hstack({ padding: [14, 14, 6, 14] }, label({ text: () => dayTitle(day(), today()), size: 16, weight: "bold", grow: 1 })),
    hstack({ padding: [0, 14], hidden: () => dayEvents().length > 0 }, label({ text: "Nothing on this day.", color: "$muted" })),
    virtualList(
      {
        count: () => dayEvents().length,
        rowHeight: ROW,
        grow: 1,
        selectable: "single",
        selected: () => {
          const i = dayEvents().findIndex((e) => e.id === openId());
          return i >= 0 ? [i] : [];
        },
        onSelectionChange: (rows) => {
          const e = dayEvents()[rows[0] ?? -1];
          if (e) setOpenId(e.id);
        },
      },
      (i) => eventRow(() => dayEvents()[i], () => dayEvents()[i] === undefined),
    ),
  );
  const section = (title: string, hidden: () => boolean, ...children: UiNode[]) =>
    vstack({ gap: 4, hidden }, label({ text: title, size: 12, color: "$muted" }), ...children);
  const people = memo(() => {
    const e = opened();
    if (!e) return [];
    const list = e.attendees.length ? e.attendees : e.organizer ? [{ ...e.organizer, organizer: true }] : [];
    return list.map((p, i) => ({ ...p, i }));
  });
  const detail = scroll(
    { grow: 1, hidden: () => opened() === null },
    vstack(
      { gap: 14, padding: 18 },
      hstack(
        { gap: 10, align: "start" },
        rect({ w: 6, h: 28, radius: 3, color: () => color(opened() ?? undefined) }),
        label({ text: () => opened()?.title || "(No title)", size: 20, weight: "bold", grow: 1 }),
      ),
      vstack(
        { gap: 2 },
        label({ text: () => (opened() ? dayTitle(day(), today()) : "") }),
        label({ text: () => (opened() ? timeText(opened()!, tz) : ""), color: "$muted" }),
        label({ text: () => (opened()?.status === "tentative" ? "Tentative" : ""), size: 12, color: "$muted", hidden: () => opened()?.status !== "tentative" }),
      ),
      hstack(
        { gap: 8, align: "center" },
        rect({ w: 10, h: 10, radius: 3, color: () => color(opened() ?? undefined) }),
        label({ text: () => nameOf().get(opened()?.calendar ?? "") ?? "", size: 12, color: "$muted" }),
      ),
      label({ text: problem, class: "err", hidden: () => problem() === "" }),
      hstack(
        { gap: 8, wrap: true },
        button({
          icon: "video",
          label: "Join video call",
          class: "primary",
          hidden: () => !opened()?.videoLink,
          onClick: () => void open(opened()?.videoLink ?? "", "video call"),
        }),
        button({
          icon: "external-link",
          label: "Open in Google Calendar",
          hidden: () => !opened()?.link,
          onClick: () => void open(opened()?.link ?? "", "event"),
        }),
      ),
      section(
        "Where",
        () => !opened()?.location,
        hstack(
          { gap: 8, align: "center" },
          label({ text: () => opened()?.location ?? "", grow: 1 }),
          button({ icon: "map-pin", label: "Map", onClick: () => void open(mapLink(opened()?.location ?? ""), "map") }),
        ),
      ),
      section(
        "People",
        () => people().length === 0,
        each(
          people,
          (p) => `${p.i}:${p.email}`,
          (p) =>
            hstack(
              { gap: 8 },
              label({ text: () => personText(p()), grow: 1, truncate: true }),
              label({ text: () => responseText(p()), size: 12, color: "$muted" }),
            ),
          { gap: 4 },
        ),
      ),
      section("Notes", () => !opened()?.notes, label({ text: () => notesText(opened()?.notes ?? "") })),
    ),
  );
  const right = vstack(
    { grow: 1, class: "side" },
    dayList,
    vstack(
      { grow: 1 },
      detail,
      vstack(
        { grow: 1, align: "center", justify: "center", hidden: () => opened() !== null },
        label({ text: "Choose an event to see it here.", color: "$muted" }),
      ),
    ),
  );

  // --- The window ------------------------------------------------------------------
  const tab = (name: "month" | "agenda", text: string) =>
    button({ label: text, class: () => (view() === name ? "primary" : ""), onClick: () => setView(name) });
  const main = vstack(
    { grow: 1 },
    toolbar(
      { padding: 10, gap: 8, align: "center" },
      button({ label: "Today", onClick: goToday }),
      button({ icon: "chevron-left", label: "", w: 32, onClick: () => step(-1), hidden: () => view() !== "month" }),
      button({ icon: "chevron-right", label: "", w: 32, onClick: () => step(1), hidden: () => view() !== "month" }),
      label({ text: () => (view() === "month" ? monthTitle(month()) : "Coming up"), size: 20, weight: "bold", grow: 1 }),
      tab("month", "Month"),
      tab("agenda", "Agenda"),
    ),
    hstack({ grow: 1, align: "stretch", padding: [0, 10, 10, 10] }, monthView, agendaView),
  );
  return split({ ratio: 0.17 }, sidebar, split({ ratio: 0.7 }, main, right));
});
