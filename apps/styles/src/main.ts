// Style Editor: edit a style sheet live. The text area is bound to the sheet's
// StyleSheet document, so each keystroke goes straight to the database and the
// compositor, which follows those documents, restyles the screen at once (the
// app's code isn't in that path). Below it, every mistake in the sheet is
// listed and marked in the text; as in a browser, a mistake leaves out only
// what it's in (a declaration, or a rule with a bad selector) and the rest
// applies. Edits to the system sheet show in this window's preview too;
// edits to an app's sheet show in that app's windows.
//
// The Variables tab lists every `:root` variable, built in or the sheet's own,
// with its value in the theme showing; changing one writes it into the sheet
// (sheet.ts finds where), as typing it there would.

import style from "./style.css";
import {
  button,
  buttonGroup,
  checkbox,
  colorPicker,
  db,
  each,
  effect,
  hstack,
  label,
  memo,
  openWindow,
  progress,
  request,
  scroll,
  select,
  signal,
  slider,
  split,
  stored,
  textArea,
  textControl,
  textField,
  toggle,
  toolbar,
  vstack,
  type CheckStyleResult,
  type Doc,
  type StyleError,
  type SystemStyleResult,
  type UiNode,
} from "@idealos/sdk";
import {
  isColor,
  mistakeRanges,
  removeVariable,
  resolve,
  setVariable,
  splitHex,
  valueIn,
  variableValues,
  type Scope,
  type Splice,
} from "./sheet.ts";

const TYPE = "StyleSheet";
const THEME_KEY = "appearance.theme";
const STARTER = `/* Edits to the system style. They come after the built-in sheet, so they win
   where they match the same things. Every change applies as you type.
   Try:   :root { --accent: #d9480f; }
   or:    button { background: #fef3c7; box-shadow: 0 2px 6px #0003; }
   The Variables tab changes the colours and sizes everything uses, and
   "Show built-in" lists every rule there is to change. */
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
// The built-in system sheet: its variables are the ones there are to change.
const builtinCss = (await request<SystemStyleResult>("compositor", "system_style", null)).css;
const builtinVars = variableValues(builtinCss);

const SCOPES: [string, Scope][] = [
  ["Both themes", "both"],
  ["Light only", "light"],
  ["Dark only", "dark"],
];

await openWindow({ title: "Style Editor", width: 1000, height: 680, style }, () => {
  const sheets = db.live({ type: TYPE, limit: 200 });
  const theme = stored(THEME_KEY, (v) => (v === "dark" ? "dark" : "light"));
  const [target, setTarget] = signal("system");
  const [status, setStatus] = signal("");
  const [mistakes, setMistakes] = signal<StyleError[]>([]);
  const [marks, setMarks] = signal<[number, number][]>([]);
  const [builtin, setBuiltin] = signal(false);
  const [tab, setTab] = signal<"preview" | "variables">("preview");
  const current = () => newest(sheets()).get(target());
  const css = () => String(current()?.data.css ?? "");
  const editor = textControl();

  // Make sure the chosen target has a document to bind to.
  effect(() => {
    const t = target();
    if (!sheets.ready() || current()) return;
    void db.put(TYPE, { target: t, css: t === "system" ? STARTER : "" }).catch((e: Error) => setStatus(e.message));
  });

  // Check the sheet whenever it changes, as the compositor will parse it, and
  // mark each mistake where it is. Answers to older checks are dropped.
  let checks = 0;
  effect(() => {
    const text = css();
    const n = ++checks;
    void request<CheckStyleResult>("compositor", "check_style", { css: text }).then(
      (r) => {
        if (n !== checks) return;
        const found = r.errors ?? (r.error ? [r.error] : []);
        setMistakes(found);
        setMarks(mistakeRanges(text, found));
        const count = found.length === 1 ? "1 mistake" : `${found.length} mistakes`;
        setStatus(found.length === 0 ? "Applied" : `Applied, leaving out ${count}:`);
      },
      (e: Error) => setStatus(e.message),
    );
  });

  // Show mistake `i` in the text: select what's marked.
  const showMistake = (i: number) => {
    const m = marks()[i];
    if (!m) return;
    editor.select(m[0], m[1]);
    editor.focus();
  };

  const editorPane = vstack(
    { gap: 8, padding: 12, grow: 1 },
    hstack(
      { gap: 8, align: "center" },
      label({ text: "Sheet" }),
      select({ options: targets.map(name), value: () => name(target()), onChange: (v) => setTarget(targets.find((t) => name(t) === v) ?? "system") }),
      button({
        label: "Reset",
        onClick: async () => {
          const d = current();
          if (d) await db.update(d.id, { css: "" });
        },
      }),
      button({ label: () => (builtin() ? "Hide built-in" : "Show built-in"), onClick: () => setBuiltin(!builtin()) }),
    ),
    // The text area follows its document, so changes made elsewhere (osctl
    // style set, make style-watch, Reset, the Variables tab) show in it as
    // they happen.
    each(
      () => {
        const d = current();
        return d ? [d.id] : [];
      },
      (id) => id,
      (id) => textArea({ bind: { doc: id(), path: "css" }, class: "code", syntax: "css", h: "fill", marks, control: editor }),
      { grow: 1 },
    ),
    label({ text: status, class: () => (mistakes().length === 0 ? "ok" : "err"), size: 13 }),
    // Each mistake, to click to its place in the text.
    scroll(
      { max_h: 110, hidden: () => mistakes().length === 0 },
      each(
        () => mistakes().map((m, i) => ({ ...m, i })),
        (m) => `${m.i}:${m.line}:${m.col}:${m.message}`,
        (m) =>
          button({
            label: () => `Line ${m().line}, column ${m().col}: ${m().message}`,
            icon: "circle-alert",
            class: "mistake",
            size: 12,
            onClick: () => showMistake(m().i),
          }),
        { gap: 2 },
      ),
    ),
    scroll({ h: 160, hidden: () => !builtin() }, label({ text: builtinCss, class: "code" })),
  );

  // --- Variables --------------------------------------------------------------

  const picker = colorPicker({ title: "Choose a colour" });
  const [filter, setFilter] = signal("");
  const [scope, setScope] = signal<Scope>("both");
  const ownVars = memo(() => variableValues(css()));
  // The theme to show values in: the one chosen for, or the one showing.
  const shownTheme = () => {
    const s = scope();
    return s === "both" ? theme.value() : s;
  };
  // What the sheet sets for the scope chosen (bold, with a button to take it
  // out), and the value in effect in the theme shown, from the sheet or built in.
  const own = (n: string) => ownVars().get(n)?.[scope()];
  const value = (n: string): string =>
    valueIn(ownVars().get(n), shownTheme()) ?? valueIn(builtinVars.get(n), shownTheme()) ?? "";
  const resolved = (n: string) => resolve(value(n), value);
  const names = () => {
    const f = filter().trim().toLowerCase();
    const all = [...builtinVars.keys(), ...[...ownVars().keys()].filter((n) => !builtinVars.has(n))];
    return all.filter((n) => n.toLowerCase().includes(f));
  };

  // Changes to the sheet, one at a time, each worked out from the text as
  // stored when it's made; a newer change to the same variable replaces one
  // still waiting (a colour being dragged about).
  let writing: Promise<unknown> = Promise.resolve();
  const latest = new Map<string, number>();
  let writes = 0;
  const write = (key: string, make: (text: string) => Splice | null) => {
    const d = current();
    if (!d) return;
    const n = ++writes;
    latest.set(key, n);
    writing = writing
      .then(async () => {
        if (latest.get(key) !== n) return;
        const text = String((await db.get(d.id)).data.css ?? "");
        const s = make(text);
        if (!s) return;
        editor.addUndo([await db.splice(d.id, "css", s.at, s.del, s.insert)]);
      })
      .catch((e: Error) => setStatus(e.message));
  };
  const setVar = (n: string, v: string) => {
    const s = scope();
    if (v.trim() !== "") write(n, (text) => setVariable(text, n, v.trim(), s));
  };
  const resetVar = (n: string) => {
    const s = scope();
    write(n, (text) => removeVariable(text, n, s));
  };
  const pick = (n: string) => {
    const hex = splitHex(resolved(n));
    picker.open(hex?.rgb ?? "#808080", (c) => setVar(n, c + (hex?.alpha ?? "")));
  };

  const variableRow = (n: () => string) =>
    hstack(
      { gap: 8, align: "center" },
      button({
        label: "",
        w: 22,
        h: 22,
        class: "swatch",
        color: () => resolved(n()),
        hidden: () => !isColor(resolved(n())),
        onClick: () => pick(n()),
      }),
      hstack({ w: 22, hidden: () => isColor(resolved(n())) }),
      label({ text: n, class: () => (own(n()) === undefined ? "code var-name" : "code var-name changed"), w: 170, truncate: true }),
      textField({ value: () => value(n()), class: "code", w: 80, grow: 1, onSubmit: (v) => setVar(n(), v) }),
      button({
        icon: "undo-2",
        class: "flat",
        hidden: () => own(n()) === undefined,
        onClick: () => resetVar(n()),
      }),
    );

  const variablesPane = vstack(
    { gap: 8, padding: 12, grow: 1, hidden: () => tab() !== "variables" },
    hstack(
      { gap: 8, align: "center" },
      textField({ placeholder: "Filter", value: filter, onChange: setFilter, grow: 1 }),
      select({
        options: SCOPES.map(([l]) => l),
        value: () => SCOPES.find(([, s]) => s === scope())![0],
        onChange: (l) => setScope(SCOPES.find(([x]) => x === l)?.[1] ?? "both"),
      }),
    ),
    label({
      text: () =>
        `Values in the ${shownTheme()} theme. Changes go into the sheet's ${scope() === "both" ? ":root" : `@${scope()} :root`}; bold names are set there.`,
      color: "$muted",
      size: 12,
    }),
    scroll({ grow: 1 }, each(names, (n) => n, variableRow, { gap: 4 })),
  );

  // --- Preview ----------------------------------------------------------------

  // A little of everything, to see a sheet's effect.
  const [on, setOn] = signal(true);
  const [level, setLevel] = signal(60);
  const sample = (caption: string, node: UiNode) =>
    vstack({ gap: 4, align: "center" }, node, label({ text: caption, size: 11, color: "$muted" }));
  const tile = (cls: string, text = "", textClass = "") =>
    vstack({ class: cls, w: 104, h: 56, align: "center", justify: "center" }, label({ text, class: textClass }));
  const previewPane = scroll(
    { padding: 16, gap: 12, grow: 1, hidden: () => tab() !== "preview" },
    label({ text: "Controls", size: 16, weight: "bold" }),
    label({ text: "Body text, and a muted line below it." }),
    label({ text: "Secondary text", color: "$muted" }),
    hstack({ gap: 8 }, button({ label: "Button" }), button({ label: "Primary", class: "primary" })),
    buttonGroup({}, { label: "Day" }, { label: "Week" }, { label: "Month" }),
    checkbox({ label: "Checkbox", checked: on, onChange: setOn }),
    toggle({ label: "Toggle", checked: on, onChange: setOn }),
    slider({ value: level, min: 0, max: 100, w: 200, onChange: setLevel }),
    progress({ value: () => level() / 100, w: 200 }),
    select({ options: ["One", "Two", "Three"], value: "One" }),
    textField({ placeholder: "A text field" }),

    label({ text: "A window and a menu", size: 16, weight: "bold" }),
    label({ text: "Drawn with the system's .window, .titlebar, .window-title and .menu-surface rules.", color: "$muted", size: 12 }),
    hstack(
      { gap: 20, align: "start", padding: [4, 8, 24, 8] },
      vstack(
        { class: "window sample-window", w: 220, gap: 0 },
        hstack(
          { class: "titlebar", h: 28, align: "center", justify: "center", padding: [0, 8] },
          label({ text: "A window", class: "window-title" }),
        ),
        vstack({ padding: 12, gap: 8 }, label({ text: "What's in it." }), button({ label: "OK", class: "primary" })),
      ),
      vstack(
        { class: "menu-surface sample-menu", w: 120, padding: [4, 0] },
        ...["Cut", "Copy", "Paste"].map((t) => hstack({ padding: [4, 12] }, label({ text: t }))),
      ),
    ),

    label({ text: "Effects", size: 16, weight: "bold" }),
    label({ text: "Examples of each, from this app's own sheet; write them into yours as you like.", color: "$muted", size: 12 }),
    hstack(
      { gap: 16, wrap: true, padding: [4, 4, 12, 4] },
      sample("box-shadow ×2", tile("fx-card")),
      sample("inset", tile("fx-inset")),
      sample("glow", tile("fx-glow")),
      sample("gradient", tile("fx-gradient")),
      sample("background-grain", tile("fx-grain")),
      sample("text-shadow", tile("fx-plain", "Shadow", "fx-text-shadow")),
      sample("glowing text", tile("fx-night", "Neon", "fx-neon")),
      sample("text-outline", tile("fx-plain", "Outline", "fx-outline")),
    ),
  );

  const side = vstack(
    { grow: 1, gap: 0 },
    toolbar(
      { gap: 8, padding: [8, 12], align: "center", class: "border-bottom" },
      buttonGroup(
        {},
        { label: "Preview", class: () => (tab() === "preview" ? "segment-on" : ""), onClick: () => setTab("preview") },
        { label: "Variables", class: () => (tab() === "variables" ? "segment-on" : ""), onClick: () => setTab("variables") },
      ),
      hstack({ grow: 1 }),
      toggle({ label: "Dark theme", checked: () => theme.value() === "dark", onChange: (d) => theme.save(d ? "dark" : "light") }),
    ),
    previewPane,
    variablesPane,
  );

  return vstack({ grow: 1, gap: 0 }, split({ ratio: 0.55, grow: 1 }, editorPane, side), picker.node);
});
