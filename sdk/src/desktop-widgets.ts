// Desktop widgets: small windows that live on the desktop, under every app's
// windows (a clock, the weather, what's playing). See docs/sdk/desktop-widgets.md.
//
// Each widget placed is a `Widget` document, `{app, kind, x, y, settings?}`.
// The user places one from the Apps menu's Widgets submenu, which lists the
// `widgets` an app's manifest offers; the system makes the document and starts
// the app. `widgetHost` does the rest for the app: it follows the app's own
// `Widget` documents, opens a widget window for each (at its `x` and `y`),
// keeps `x` and `y` as it's dragged, gives it a Remove Widget item on its
// right-click menu, and closes it when its document goes. So every widget of
// an app shares that app's one process, and they come back where they were
// after a restart with nothing else kept.
//
// A widget draws only when a signal it reads changes. `tick(ms)` is a clock
// that changes once a period, on the period's boundary (a clock widget showing
// minutes reads `tick(60_000)` and redraws once a minute, on the minute);
// `db.live` changes with the database. Nothing else wakes it.

import { appId } from "./bus.ts";
import * as db from "./db.ts";
import type { Doc } from "./protocol.ts";
import { after, logError, logWarn } from "./env.ts";
import { memo, onCleanup, signal, untrack, effect } from "./signals.ts";
import { openWindow, vstack, type AppWindow, type UiNode } from "./ui.ts";

/** The type of a placed widget's document. */
export const WIDGET_TYPE = "Widget";

/** The right-click menu item every widget has, last. */
export const REMOVE_WIDGET = "Remove Widget";

/** What a widget's build function and menu are given: its own document. */
export interface WidgetContext {
  /** Its `Widget` document's id. */
  readonly id: string;
  /** Its own settings (the document's `settings`), following changes. */
  settings(): Readonly<Record<string, unknown>>;
  /** Change some of its settings: a merge, as `db.update` does (null deletes one). */
  saveSettings(patch: Record<string, unknown>): void;
  /**
   * The time now (ms since the epoch), changing once every `ms`, on the
   * boundary: `tick(60_000)` changes as each minute starts, `tick(1000)` each
   * second. Read it in a prop function to redraw that often and no more.
   */
  tick(ms: number): () => number;
  /** Call `fn` now and then once every `ms`, until the widget is removed: to
   * fetch something that changes slowly, such as the weather. */
  every(ms: number, fn: () => void): void;
  /** Remove the widget: its document is deleted and its window closes. */
  remove(): void;
}

/** An item of a widget's own on its right-click menu, above Remove Widget. */
export interface WidgetMenuItem {
  readonly label: string;
  readonly run: () => void;
}

/** One kind of widget an app offers: `kinds`' keys are the `id`s its manifest's
 * `widgets` lists. */
export interface WidgetKind {
  /** What it's called (its window's title, where one shows). */
  readonly name: string;
  /** Its size, in logical pixels. */
  readonly width: number;
  readonly height: number;
  /** Build its content, once: as `openWindow`'s build function. */
  build(w: WidgetContext): UiNode;
  /** Its own right-click items; a function of signals to change with them. */
  menu?(w: WidgetContext): readonly WidgetMenuItem[];
}

export interface WidgetHostOptions {
  /** The kinds of widget, by the ids the manifest's `widgets` gives them. */
  readonly kinds: Readonly<Record<string, WidgetKind>>;
  /** A style sheet for every widget window (see `openWindow`'s `style`). */
  readonly style?: string;
}

/** A number, if `v` is one. */
const num = (v: unknown): number | undefined => (typeof v === "number" && Number.isFinite(v) ? v : undefined);

/** A document's `settings`, if they're an object. */
function settingsOf(doc: Doc | undefined): Readonly<Record<string, unknown>> {
  const s = doc?.data.settings;
  return typeof s === "object" && s !== null && !Array.isArray(s) ? (s as Record<string, unknown>) : {};
}

/** When the next multiple of `ms` after `now` is (in local time for whole
 * minutes and longer, so an hour ticks on the hour where the zone is offset
 * by a half hour too). */
export function nextBoundary(now: number, ms: number): number {
  const offset = ms >= 60_000 ? -new Date(now).getTimezoneOffset() * 60_000 : 0;
  return Math.floor((now + offset) / ms) * ms + ms - offset;
}

/** A signal of the time that changes on each boundary of `ms`. Make it inside
 * a widget's build function: it stops when the widget goes. */
function tick(ms: number): () => number {
  const period = Math.max(1000, ms);
  const [now, setNow] = signal(Date.now());
  let stop = () => {};
  const schedule = () => {
    // A few ms past the boundary, so the time read then is past it. A timer
    // set each time, not an interval, so it stays on the boundary.
    const wait = nextBoundary(Date.now(), period) - Date.now() + 5;
    stop = after(wait, () => {
      setNow(Date.now());
      schedule();
    });
  };
  schedule();
  onCleanup(() => stop());
  return now;
}

function every(ms: number, fn: () => void): void {
  const run = () => {
    try {
      fn();
    } catch (e) {
      logError("a widget's every() threw:", e);
    }
  };
  run();
  let stop = () => {};
  const again = () => {
    stop = after(Math.max(1000, ms), () => {
      run();
      again();
    });
  };
  again();
  onCleanup(() => stop());
}

/**
 * Show this app's placed widgets, and keep showing them as they're placed,
 * moved and removed. Call it once, from `main.ts`; the app keeps running while
 * it does, with or without widgets on the desktop.
 */
export function widgetHost(options: WidgetHostOptions): void {
  const app = appId();
  const docs = db.live({ type: WIDGET_TYPE, ...(app === undefined ? {} : { where: { app } }), limit: 500 });
  // Each placed widget's window, by document id, as it opens.
  const windows = new Map<string, Promise<AppWindow | undefined>>();
  // Documents of a kind this app doesn't have, warned of once.
  const unknown = new Set<string>();

  const open = (doc: Doc) => {
    const kind = options.kinds[String(doc.data.kind)];
    if (!kind) {
      if (!unknown.has(doc.id)) logWarn(`widget ${doc.id}: no kind ${JSON.stringify(doc.data.kind)}`);
      unknown.add(doc.id);
      return;
    }
    const id = doc.id;
    const current = () => docs().find((d) => d.id === id);
    const opened = openWindow(
      {
        title: kind.name,
        width: kind.width,
        height: kind.height,
        ...(options.style === undefined ? {} : { style: options.style }),
        widget: { x: num(doc.data.x), y: num(doc.data.y) },
        onMoved: (x, y) => {
          const d = untrack(current);
          if (!d || (num(d.data.x) === x && num(d.data.y) === y)) return;
          db.update(id, { x, y }).catch((e: Error) => logError(`couldn't keep where widget ${id} is:`, e.message));
        },
      },
      () => {
        const settings = memo(() => settingsOf(current()), (a, b) => JSON.stringify(a) === JSON.stringify(b));
        const remove = () => void db.remove(id).catch((e: Error) => logError(`couldn't remove widget ${id}:`, e.message));
        const ctx: WidgetContext = {
          id,
          settings,
          saveSettings: (patch) => {
            db.update(id, { settings: patch }).catch((e: Error) => logError(`couldn't keep widget ${id}'s settings:`, e.message));
          },
          tick,
          every,
          remove,
        };
        const items = memo(() => kind.menu?.(ctx) ?? []);
        return vstack(
          {
            grow: 1,
            align: "stretch",
            contextMenu: () => [...items().map((i) => i.label), REMOVE_WIDGET],
            onContextMenu: (label) => {
              if (label === REMOVE_WIDGET) return remove();
              untrack(items).find((i) => i.label === label)?.run();
            },
          },
          kind.build(ctx),
        );
      },
    ).catch((e: Error) => {
      logError(`couldn't show widget ${id}:`, e.message);
      return undefined;
    });
    windows.set(id, opened);
  };

  effect(() => {
    const list = docs();
    if (!docs.ready()) return;
    const placed = new Set(list.map((d) => d.id));
    for (const [id, w] of windows) {
      if (placed.has(id)) continue;
      windows.delete(id);
      void w.then((win) => win?.close());
    }
    for (const d of list) if (!windows.has(d.id)) untrack(() => open(d));
  });
}
