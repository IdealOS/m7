// The sheet being edited, shared by the panes: its text (the only state there
// is), what it comes to over the built-in one, and the one way to change it.

import { batch, db, effect, memo, request, signal, type CheckStyleResult, type Doc, type StyleError, type TextControl } from "@idealos/sdk";
import { cascade, type Cascade } from "./cascade.ts";
import { type Rule, rules, type Scope, type Splice } from "./rules.ts";
import type { Theme, View } from "./rows.ts";
import { mistakeRanges } from "./sheet.ts";

export interface Editing {
  /** The sheet's text, and its document's id once there is one. */
  css(): string;
  doc(): string | undefined;
  target(): "system" | "app";
  /** The sheet under it: the built-in one, with the system's edits for an app's. */
  builtin(): string;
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
   * newer change with the same `key` replaces one still waiting (a colour
   * being dragged about).
   */
  write(key: string, make: (text: string) => Splice | null): Promise<void>;
  /** Show characters `from` to `to` of the text in the code pane. */
  show(from: number, to: number): void;
  codeOpen(): boolean;
  setCodeOpen(open: boolean): void;
  /** The code pane's text area. */
  editor: TextControl;
}

export interface EditingOptions {
  target: () => string;
  doc: () => Doc | undefined;
  /** The system's sheet as edited, which an app's comes after. */
  system: () => string;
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
  const theme = () => {
    const s = scope();
    return s === "both" ? o.theme() : s;
  };
  const parsed = memo(() => rules(css()));
  const whole = memo(() => cascade({ builtin: builtin(), sheet: css(), target: target() }));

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
        say(found.length === 0 ? "Applied" : `Applied, leaving out ${count}`, found.length > 0);
      },
      (e: Error) => fail(e.message),
    );
  });

  let writing: Promise<void> = Promise.resolve();
  const latest = new Map<string, number>();
  let writes = 0;
  const write = (key: string, make: (text: string) => Splice | null): Promise<void> => {
    const id = doc();
    if (id === undefined) return Promise.resolve();
    const n = ++writes;
    latest.set(key, n);
    writing = writing
      .then(async () => {
        if (latest.get(key) !== n) return;
        const s = make(String((await db.get(id)).data.css ?? ""));
        if (s) o.editor.addUndo([await db.splice(id, "css", s.at, s.del, s.insert)]);
      })
      .catch((e: Error) => fail(e.message));
    return writing;
  };

  return {
    css, doc, target, builtin, scope, setScope, theme, status, failed, fail, mistakes, marks, write, codeOpen, setCodeOpen,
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
