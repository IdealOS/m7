// Assistant: press the launch key (Command-Space) anywhere, type, and Enter
// opens what's selected: an app by name, or a document db's `find` found.
// Settings, math and actions come later (epic #820).
//
// It runs from the start (autostart), with its window opened floating: hidden
// until the launch key shows it, which the compositor does without asking the
// app, so it's there at once. The installed apps are kept in memory, from a
// live query, so apps match with no request; documents are asked of db on
// each keystroke from the second letter, and only the latest answer is shown.

import style from "./style.css";
import { activateApp, db, each, effect, hstack, label, memo, openWindow, request, signal, textField, vstack, type Hit, type OpenedIn } from "@idealos/sdk";
import { appEntries, matchApps, moved } from "./match.ts";
import { choosable, FIND_LIMIT, Latest, OneAtATime, openersOf, rows, searchesDocs, TYPES, type Row } from "./results.ts";

const SELF = "org.idealos.assistant";
const WIDTH = 560;

const apps = db.live({ type: "App", where: {}, fields: ["id", "name", "opens"] });
const entries = memo(() => appEntries(apps(), SELF));
const openers = memo(() => openersOf(apps()));
const [query, setQuery] = signal("");
const [hits, setHits] = signal<Hit[]>([]);
const [selected, setSelected] = signal(0);
const [note, setNote] = signal("");

const list = memo(() => rows(matchApps(entries(), query()), hits(), openers(), Date.now()));
const choices = memo(() => choosable(list()));

// Documents for what's typed, from the second letter, one search at a time
// (typed while one runs, only the newest waits). An answer to an older query
// than the latest is dropped.
const latest = new Latest();
const search = new OneAtATime<{ text: string; n: number }>(({ text, n }) =>
  db
    .find(text, { types: TYPES, limit: FIND_LIMIT })
    .then((found) => {
      if (latest.fresh(n)) setHits(found);
    })
    .catch((e: Error) => {
      if (latest.fresh(n)) setHits([]);
      console.error("Assistant couldn't search:", e.message);
    }),
);
effect(() => {
  const text = query();
  const n = latest.ask();
  if (!searchesDocs(text)) {
    setHits([]);
    return;
  }
  search.ask({ text, n });
});

const fail = (what: string, e: Error) => {
  setNote(`Couldn't open ${what}.`);
  console.error(`Assistant couldn't open ${what}:`, e.message);
};

/** Open choosable row `i`: an app comes forward; a document opens in its app,
 * which then comes forward. Either way the assistant hides. */
const open = (i: number) => {
  const r = choices()[i];
  if (!r) return;
  if (r.kind === "app") {
    activateApp(r.id).catch((e: Error) => fail(r.name, e));
    return;
  }
  if (r.app === undefined) {
    setNote(`No app opens ${r.title} yet.`);
    return;
  }
  request<OpenedIn>("session", "open", { doc: r.id })
    .then((opened) => activateApp(opened.app))
    .catch((e: Error) => fail(r.title, e));
};

// Each time it's shown it starts over: an empty field, nothing selected.
const reset = () => {
  setQuery("");
  setSelected(0);
  setNote("");
};

/** The index among the choosable rows of row `r`, or -1 for a heading. */
const indexOf = (r: Row) => choices().findIndex((c) => c.key === r.key);

const row = (r: () => Row) => {
  const picked = () => indexOf(r()) === selected();
  const text = (base: string) => () => (picked() ? `${base} picked-text` : base);
  return hstack(
    {
      class: () => (r().kind === "heading" ? "heading" : picked() ? "row picked" : "row"),
      padding: () => (r().kind === "heading" ? [6, 8, 0, 8] : [4, 8]),
      gap: 8,
      align: "center",
      onClick: () => {
        const i = indexOf(r());
        if (i >= 0) open(i);
      },
    },
    label({
      class: () => (r().kind === "heading" ? "heading-text" : text("title")()),
      text: () => {
        const v = r();
        return v.kind === "heading" ? v.text : v.kind === "app" ? v.name : v.title;
      },
    }),
    label({
      class: text("context"),
      w: "fill",
      text: () => {
        const v = r();
        return v.kind === "doc" ? v.context : "";
      },
      hidden: () => r().kind !== "doc",
    }),
    label({
      class: text("opener"),
      text: () => {
        const v = r();
        return v.kind === "doc" ? (v.app ?? "") : "";
      },
      hidden: () => r().kind !== "doc",
    }),
  );
};

openWindow(
  {
    title: "Assistant",
    width: WIDTH,
    height: 480,
    style,
    floating: true,
    onShown: reset,
  },
  () =>
    vstack(
      {
        padding: 12,
        gap: 8,
        onKey: (e) => {
          if (e.key === "ArrowDown" || e.key === "ArrowUp") {
            setSelected((s) => moved(s, e.key === "ArrowDown" ? 1 : -1, choices().length));
          }
        },
      },
      textField({
        class: "query",
        placeholder: "Search apps and documents",
        value: query,
        onChange: (text) => {
          setQuery(text);
          setSelected(0);
          setNote("");
        },
        onSubmit: () => open(selected()),
      }),
      each(list, (r) => r.key, row, { gap: 0 }),
      label({
        class: "hint",
        text: () => note() || (query().trim() && list().length === 0 ? "Nothing matches." : ""),
        hidden: () => !note() && (!query().trim() || list().length > 0),
      }),
    ),
).catch((e: Error) => console.error("Assistant couldn't open its window:", e.message));
