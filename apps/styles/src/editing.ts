// The sheet being edited, shared by the panes: its text (the only state there
// is), what it comes to over the built-in one, and the one way to change it.

import { batch, countText, db, effect, memo, request, signal, untrack, type CheckStyleResult, type Doc, type StyleError, type TextControl } from "@idealos/sdk";
import { cascade, type Cascade } from "./cascade.ts";
import { type Decl, type Rule, rules, type Scope, type Splice } from "./rules.ts";
import type { Theme, View } from "./rows.ts";
import { mistakeRanges } from "./sheet.ts";
import { writer } from "./writes.ts";

export interface Editing {
  /** The sheet's text, and its document's id once there is one. */
  css(): string;
  doc(): string | undefined;
  target(): "system" | "app";
  /** The sheet under it: the built-in one, with the system's edits for an app's. */
  builtin(): string;
  /** The sheet the app came with, which the edits come after: "" for the
   * system's, or an app with none. */
  shipped(): string;
  /** Which theme changes are for, and the one values are shown in. */
  scope(): Scope;
  setScope(s: Scope): void;
  theme(): Theme;
  rules(): readonly Rule[];
  cascade(): Cascade;
  view(): View;
  /** "Applied", or what went wrong, and the mistakes the compositor found. */
  status(): string;
  /** Whether that's of something wrong. */
  failed(): boolean;
  /** Say what went wrong. */
  fail(message: string): void;
  mistakes(): readonly StyleError[];
  marks(): readonly [number, number][];
  /**
   * Change the sheet, one change at a time, each worked out by `make` from the
   * text as stored when it's made, and undone by the text area's Command-Z. A
   * newer change with the same `key` replaces one still waiting, and a drag's
   * (`dragging`) are spaced out and undone as one (writes.ts).
   */
  write(key: string, make: (text: string) => Splice | null, dragging?: boolean): Promise<void>;
  /** Show characters `from` to `to` of the text in the code pane. */
  show(from: number, to: number): void;
  /** Where in the text to point out what the panel changed. */
  flashing(): readonly (readonly [number, number])[];
  /** The panel changed what `find` finds: select it in the code pane, if that's
   * open, and flash it once the changes stop. */
  changed(find: (rules: readonly Rule[]) => Decl | undefined): void;
  codeOpen(): boolean;
  setCodeOpen(open: boolean): void;
  /** The code pane's text area. */
  editor: TextControl;
}

/** How long each blink of a changed declaration is, in ms. */
const FLASH = 140;
/** How long it stays lit after them, in ms. */
const HOLD = 500;
/** How long a change has to reach the code pane, in ms. */
const WAIT = 1500;

export interface EditingOptions {
  target: () => string;
  doc: () => Doc | undefined;
  /** The system's sheet as edited, which an app's comes after. */
  system: () => string;
  /** The sheet the target app came with. */
  shipped: () => string;
  builtin: string;
  /** The theme the desktop shows. */
  theme: () => Theme;
  editor: TextControl;
}

export function editing(o: EditingOptions): Editing {
  const [scope, setScope] = signal<Scope>("both");
  const [status, setStatus] = signal("");
  const [failed, setFailed] = signal(false);
  const say = (message: string, bad: boolean) =>
    batch(() => {
      setStatus(message);
      setFailed(bad);
    });
  const fail = (message: string) => say(message, true);
  const [mistakes, setMistakes] = signal<readonly StyleError[]>([]);
  const [marks, setMarks] = signal<readonly [number, number][]>([]);
  const [codeOpen, setCodeOpen] = signal(false);
  const doc = memo(() => o.doc()?.id);
  const css = memo(() => String(o.doc()?.data.css ?? ""));
  const target = () => (o.target() === "system" ? "system" : "app") as "system" | "app";
  const builtin = memo(() => (target() === "system" ? o.builtin : `${o.builtin}\n${o.system()}`));
  const shipped = memo(() => (target() === "system" ? "" : o.shipped()));
  const theme = () => {
    const s = scope();
    return s === "both" ? o.theme() : s;
  };
  const parsed = memo(() => rules(css()));
  const whole = memo(() => cascade({ builtin: builtin(), app: shipped(), sheet: css(), target: target() }));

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
        const count = countText(found.length, "mistake", "mistakes");
        batch(() => {
          // (None, as before, is no change.)
          if (found.length > 0 || mistakes().length > 0) {
            setMistakes(found);
            setMarks(mistakeRanges(text, found));
          }
        });
        say(found.length === 0 ? "Applied" : `Applied, leaving out ${count}`, found.length > 0);
      },
      (e: Error) => fail(e.message),
    );
  });

  const writes = writer({
    text: async (id) => String((await db.get(id)).data.css ?? ""),
    splice: (id, s) => db.splice(id, "css", s.at, s.del, s.insert),
    undoable: (sets) => o.editor.addUndo(sets),
    failed: (e) => fail(e.message),
  });
  const write: Editing["write"] = (key, make, dragging) => {
    const id = doc();
    return id === undefined ? Promise.resolve() : writes(id, key, make, dragging);
  };

  // The text the code pane shows follows the database, so what was changed is
  // looked for each time that does.
  const [change, setChange] = signal<{ find: (rules: readonly Rule[]) => Decl | undefined } | null>(null);
  const [flashing, setFlashing] = signal<readonly (readonly [number, number])[]>([]);
  let flash: ReturnType<typeof setTimeout> | undefined;
  effect(() => {
    const decl = change()?.find(parsed());
    if (flash !== undefined) clearTimeout(flash);
    if (!decl) return setFlashing([]);
    const { start, end } = decl;
    const range = [[start, end]] as const;
    // (Which brings it into view.)
    o.editor.select(start, end);
    setFlashing(range);
    const blink = (times: number) => {
      flash = setTimeout(() => {
        setFlashing(times % 2 === 0 ? [] : range);
        if (times > 1) return blink(times - 1);
        // Typing in the code later is none of its business.
        flash = setTimeout(() => setChange(null), HOLD);
      }, FLASH);
    };
    blink(4);
  });

  return {
    css, doc, target, builtin, shipped, scope, setScope, theme, status, failed, fail, mistakes, marks, flashing, write, codeOpen,
    changed: (find) => {
      if (!codeOpen()) return;
      const to = { find };
      setChange(to);
      // One that never shows up (it was taken back, say) isn't waited for.
      setTimeout(() => change() === to && setChange(null), WAIT);
    },
    setCodeOpen,
    rules: parsed,
    cascade: whole,
    view: () => ({ cascade: whole(), rules: parsed(), scope: scope(), theme: theme() }),
    show: (from, to) => {
      const select = () => {
        o.editor.select(from, to);
        o.editor.focus();
      };
      if (codeOpen()) return select();
      // The text scrolls to what's selected once the pane has a size.
      setCodeOpen(true);
      setTimeout(select, 50);
    },
    editor: o.editor,
  };
}
