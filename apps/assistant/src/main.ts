// Assistant: press the launch key (Command-Space) anywhere, type, and Enter
// opens what's selected. For now it opens apps by name; documents, settings,
// math and actions come later (epic #820).
//
// It runs from the start (autostart), with its window opened floating: hidden
// until the launch key shows it, which the compositor does without asking the
// app, so it's there at once. The installed apps are kept in memory, from a
// live query, so each keystroke is matched here with no request.

import style from "./style.css";
import { activateApp, button, db, each, label, memo, openWindow, signal, textField, vstack } from "@idealos/sdk";
import { appEntries, matchApps, moved } from "./match.ts";

const SELF = "org.idealos.assistant";
const WIDTH = 560;

const apps = db.live({ type: "App", where: {}, fields: ["id", "name"] });
const entries = memo(() => appEntries(apps(), SELF));
const [query, setQuery] = signal("");
const [selected, setSelected] = signal(0);
const results = memo(() => matchApps(entries(), query()));

const open = (i: number) => {
  const m = results()[i];
  if (!m) return;
  activateApp(m.app.id).catch((e: Error) => console.error(`Assistant couldn't open ${m.app.name}:`, e.message));
};

// Each time it's shown it starts over: an empty field, nothing selected.
const reset = () => {
  setQuery("");
  setSelected(0);
};

openWindow(
  {
    title: "Assistant",
    width: WIDTH,
    height: 360,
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
            setSelected((s) => moved(s, e.key === "ArrowDown" ? 1 : -1, results().length));
          }
        },
      },
      textField({
        class: "query",
        placeholder: "Open an app",
        value: query,
        onChange: (text) => {
          setQuery(text);
          setSelected(0);
        },
        onSubmit: () => open(selected()),
      }),
      each(
        () => results().map((m, i) => ({ m, i })),
        (r) => r.m.app.id,
        (r) =>
          button({
            class: () => (r().i === selected() ? "result picked" : "result"),
            label: () => r().m.app.name,
            onClick: () => open(r().i),
          }),
        { gap: 2 },
      ),
      label({
        class: "hint",
        text: () => (query().trim() && results().length === 0 ? "No apps match." : ""),
        hidden: () => !query().trim() || results().length > 0,
      }),
    ),
).catch((e: Error) => console.error("Assistant couldn't open its window:", e.message));
