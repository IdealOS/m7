// Style Editor: edit a style sheet live. A panel has a section for each kind of
// element (catalog.ts), with the properties its parts read and their values to
// change; a preview shows them; and a code pane, closed at first, has the text.
// The text is the one place a sheet is kept: the panel's changes are edits to
// it (db.splice), and the compositor, which follows the sheet's document,
// restyles the screen at once. As in a browser, a mistake leaves out only what
// it's in (a declaration, or a rule with a bad selector) and the rest applies.

import style from "./style.css";
import {
  button, db, effect, findAction, hstack, label, openWindow, request, select, signal, split, stored, textControl, toggle, toolbar, vstack,
  type AppAction,
  type Doc, type SystemStyleResult,
} from "@idealos/sdk";
import { CLASSES, SECTIONS } from "./catalog.ts";
import { codePane } from "./code.ts";
import { editing } from "./editing.ts";
import { panel } from "./panel.ts";
import { pickers } from "./pickers.ts";
import { previewPane } from "./preview.ts";
import { variables } from "./variables.ts";

const TYPE = "StyleSheet";
const THEME_KEY = "appearance.theme";
const STARTER = `/* Edits to the system style. They come after the built-in sheet, so they win
   where they match the same things. Every change applies as you type.
   Try:   :root { --accent: #d9480f; }
   or:    button { background: #fef3c7; box-shadow: 0 2px 6px #0003; }
   The panel on the left writes here too, and "Show built-in" lists every rule
   there is to change. */
`;

/** The newest document of each target. */
function newest(docs: Doc[]): Map<string, Doc> {
  const out = new Map<string, Doc>();
  for (const d of docs) {
    const t = String(d.data.target ?? "");
    const had = out.get(t);
    if (!had || had.updated < d.updated) out.set(t, d);
  }
  return out;
}

const apps = await db.query({ type: "App", limit: 500 });
const targets = ["system", ...apps.map((a) => `app:${String(a.data.id)}`).sort()];
const name = (t: string) => (t === "system" ? "System" : (apps.find((a) => `app:${a.data.id}` === t)?.data.name as string | undefined) ?? t);
// The built-in system sheet: what there is to change.
const { css: builtin, fonts, icons } = await request<SystemStyleResult>("compositor", "system_style", null);

/** What the window does by name: set once it's built. */
let actions = (): AppAction[] => [];

await openWindow({ title: "Style Editor", width: 1120, height: 720, style, menu: [{ action: "find" }], actions: () => actions() }, () => {
  const sheets = db.live({ type: TYPE, limit: 200 });
  // Followed, so an app installed again shows the sheet it has now.
  const installed = db.live({ type: "App", limit: 500 });
  const theme = stored(THEME_KEY, (v) => (v === "dark" ? "dark" : "light"));
  const [target, setTarget] = signal("system");
  const current = () => newest(sheets()).get(target());
  const e = editing({
    target,
    doc: current,
    system: () => String(newest(sheets()).get("system")?.data.css ?? ""),
    shipped: () => String(installed().find((a) => `app:${a.data.id}` === target())?.data.style ?? ""),
    builtin,
    theme: () => theme.value(),
    editor: textControl(),
  });

  // Make sure the chosen target has a document to bind to.
  effect(() => {
    const t = target();
    if (!sheets.ready() || current()) return;
    void db.put(TYPE, { target: t, css: t === "system" ? STARTER : "" }).catch((err: Error) => e.fail(err.message));
  });

  const picks = pickers(e, fonts ?? [], icons ?? []);
  const vars = variables(e, picks);
  const elements = panel(e, vars, picks, Array.from(builtin).length);
  actions = () => [findAction(elements.filter, "Find Element")];
  const samples = [...SECTIONS, { id: CLASSES, title: "Effects" }];

  return vstack(
    { grow: 1, gap: 0 },
    toolbar(
      { gap: 8, padding: [8, 12], align: "center", class: "border-bottom" },
      label({ text: "Sheet" }),
      select({ options: targets.map(name), value: () => name(target()), onChange: (v) => setTarget(targets.find((t) => name(t) === v) ?? "system") }),
      // Emptied as an edit like the others, so Command-Z in the code puts it back.
      button({
        label: "Reset",
        onClick: () => void e.write("reset", (text) => (text === "" ? null : { at: 0, del: Array.from(text).length, insert: "" })),
      }),
      label({ text: e.status, class: () => (e.failed() ? "err" : "ok"), grow: 1, truncate: true }),
      toggle({ label: "Dark theme", checked: () => theme.value() === "dark", onChange: (d) => theme.save(d ? "dark" : "light") }),
      button({ label: "Code", icon: "code", class: () => (e.codeOpen() ? "primary" : ""), onClick: () => e.setCodeOpen(!e.codeOpen()) }),
    ),
    hstack(
      { grow: 1, gap: 0, align: "stretch" },
      split({ ratio: 0.56, grow: 1 }, elements.node, previewPane(e, samples, elements)),
      codePane(e, builtin),
    ),
    ...picks.dialogs,
  );
});
