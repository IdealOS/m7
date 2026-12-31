// A stand-in for the compositor, in the browser: each window an app opens is a
// framed box on the page, and each node of its scene an HTML element named after
// its kind (`<vstack>`, `<button>`, `<text_field>`), so the system's style sheet
// and the app's apply to them nearly as written (see style.ts). Layout is CSS
// flexbox, which the compositor's own layout (taffy) follows; widgets are the
// browser's own where it has them (buttons, inputs, selects), and the events
// they make go back to the app as the compositor would send them.
//
// It's for seeing and trying an app's UI, not a copy of the compositor: GPU
// effects, terminals and other processes' surfaces show as placeholders.

import type { MemDb } from "./db.ts";
import { chord, color, gradient, length, padding, size, textShadow, toCss } from "./style.ts";

type Props = Record<string, unknown>;
type Op =
  | { op: "create"; id: number; type: string; props?: Props }
  | { op: "set"; id: number; props: Props }
  | { op: "insert"; parent: number; child: number; index: number }
  | { op: "remove"; parent: number; child: number }
  | { op: "destroy"; id: number }
  | { op: "listen"; id: number; events: string[] };

/** The window's content area: node 1 of every window. */
const CONTENT = 1;
/** Kinds whose children are laid out as a column, and as a row. */
const COLUMNS = new Set(["vstack", "scroll", "dialog"]);
const ROWS = new Set(["hstack", "toolbar"]);
/** Kinds that shrink below their natural size in a stack (text wraps). */
const SHRINKS = new Set(["label", "text", "vstack", "hstack", "toolbar", "scroll", "grid", "split", "group", "vlist", "canvas", "html"]);

interface Node {
  id: number;
  kind: string;
  props: Props;
  /** The element placed in its parent. */
  el: HTMLElement;
  /** Where its children go (the element itself, or one inside it). */
  box: HTMLElement;
  children: number[];
  parent?: number;
  listens: Set<string>;
  /** The style element of its own `style` prop, if it has one. */
  sheet?: HTMLStyleElement;
  /** Undoes what it set up outside its element (a bound field's watch). */
  cleanup?: () => void;
}

/** What a window sends its app: the parts of `open_window`'s stream. */
export type Send = (part: unknown) => void;

export interface OpenParams {
  title?: string;
  width?: number;
  height?: number;
  style?: string;
  app?: string;
  floating?: boolean;
  widget?: boolean;
}

/** Lucide's icons by name, as the icon font's code points. */
let icons: Record<string, number> = {};
/** Chords to actions: the app's keymap over the system's global one. */
let keymap: Record<string, string> = {};
/** The clipboard, as far as the page knows (the browser's needs a permission). */
let clip: { text: string; doc?: string; html?: string } = { text: "" };
/** The theme the page shows, or undefined to follow the browser's. */
let theme: "light" | "dark" | undefined;

export function setTheme(t: "light" | "dark" | undefined) {
  theme = t;
}

export async function loadIcons(): Promise<void> {
  icons = await (await fetch("/crates/osfonts/fonts/lucide-codepoints.json")).json();
}

export function setKeymap(global: Record<string, string>, app: Record<string, string>) {
  keymap = { ...global, ...app };
}

export function clipboard() {
  return clip;
}

export function setClipboard(c: { text: string; doc?: string; html?: string }) {
  clip = c;
  navigator.clipboard?.writeText(c.text).catch(() => {});
}

let nextWindow = 1;
/** The windows open, by id. */
export const windows = new Map<number, Win>();

/** What the modifiers held ask of the pointer, in the default keymap. */
const pointerModifiers = (e: MouseEvent) => ({ constrain: e.shiftKey, add_to_selection: e.shiftKey, duplicate: e.altKey });

/** Each scroll view's `place` now, and how far each it has shown was scrolled. */
const scrollPlaces = new WeakMap<HTMLElement, { last?: string; places: Map<string, number> }>();

export class Win {
  readonly id: number;
  readonly frame: HTMLElement;
  readonly content: HTMLElement;
  readonly nodes = new Map<number, Node>();
  private readonly sheet: HTMLStyleElement;
  private readonly title: HTMLElement;
  private readonly send: Send;
  private readonly db: MemDb;
  private observer: ResizeObserver;
  /** The held actions going on, by the `code` of the key down for each. */
  private readonly held = new Map<string, { id: string; node: number }>();

  constructor(params: OpenParams, send: Send, db: MemDb, desktop: HTMLElement) {
    this.id = nextWindow++;
    this.send = send;
    this.db = db;
    const n = windows.size;
    this.frame = h("div", { class: "window", "data-window": String(this.id), tabindex: "-1" });
    this.frame.style.left = `${24 + 32 * n}px`;
    this.frame.style.top = `${24 + 32 * n}px`;
    const bar = h("div", { class: "titlebar" });
    const menuButton = h("button", { class: "titlebar-button menu-button", title: "App menu", "aria-label": "App menu" });
    menuButton.append(iconEl("menu"));
    menuButton.addEventListener("click", () => this.appMenu(menuButton));
    this.title = h("span", { class: "window-title" });
    this.title.textContent = params.title ?? "";
    const close = h("button", { class: "titlebar-button close-button", title: "Close", "aria-label": "Close" });
    close.append(iconEl("x"));
    close.addEventListener("click", () => this.send({ kind: "close" }));
    const max = h("button", { class: "titlebar-button max-button", title: "Maximize", "aria-label": "Maximize" });
    max.append(iconEl("square"));
    max.addEventListener("click", () => this.frame.classList.toggle("maximized"));
    bar.append(close, max, this.title, menuButton);
    dragWindow(bar, this.frame);
    this.content = h("div", { class: "content" });
    this.content.style.width = `${params.width || 640}px`;
    this.content.style.height = `${params.height || 480}px`;
    this.frame.append(bar, this.content);
    this.sheet = document.createElement("style");
    this.setStyle(params.style ?? null);
    document.head.append(this.sheet);
    const root: Node = { id: CONTENT, kind: "vstack", props: {}, el: this.content, box: this.content, children: [], listens: new Set() };
    this.content.dataset.id = String(CONTENT);
    this.nodes.set(CONTENT, root);
    desktop.append(this.frame);
    this.frame.addEventListener("pointerdown", () => this.raise(), true);
    this.frame.addEventListener("keydown", (e) => this.key(e));
    this.frame.addEventListener("keyup", (e) => this.letGo(e.code));
    // Another window, or another page: whatever was held ends.
    this.frame.addEventListener("focusout", (e) => {
      if (!this.frame.contains(e.relatedTarget as globalThis.Node | null)) for (const code of [...this.held.keys()]) this.letGo(code);
    });
    let first = true;
    this.observer = new ResizeObserver(() => {
      if (first) return void (first = false);
      this.send({ kind: "resized", width: this.content.clientWidth, height: this.content.clientHeight });
    });
    this.observer.observe(this.content);
    windows.set(this.id, this);
    this.raise();
    send({ kind: "opened", window: this.id, width: this.content.clientWidth, height: this.content.clientHeight });
  }

  raise() {
    for (const w of windows.values()) w.frame.classList.toggle("focused", w === this);
    this.frame.style.zIndex = String(++zTop);
  }

  close() {
    this.observer.disconnect();
    for (const n of this.nodes.values()) {
      n.cleanup?.();
      n.sheet?.remove();
    }
    this.frame.remove();
    this.sheet.remove();
    windows.delete(this.id);
  }

  setStyle(css: string | null) {
    this.sheet.textContent = css ? `@layer app {\n${toCss(css, `[data-window="${this.id}"]`, theme)}\n}` : "";
  }

  commit(ops: Op[]) {
    for (const op of ops) {
      try {
        this.apply(op);
      } catch (e) {
        console.warn(`web-host: window ${this.id}: ${op.op} failed:`, e, op);
      }
    }
  }

  private event(id: number, event: string, value?: unknown) {
    this.send(value === undefined ? { kind: "event", node: id, event } : { kind: "event", node: id, event, value });
  }

  private apply(op: Op) {
    switch (op.op) {
      case "create": {
        if (this.nodes.has(op.id)) this.destroy(op.id);
        const n = this.make(op.id, op.type, op.props ?? {});
        this.nodes.set(op.id, n);
        this.render(n, Object.keys(n.props));
        break;
      }
      case "set": {
        const n = this.nodes.get(op.id);
        if (!n) return;
        Object.assign(n.props, op.props);
        for (const [k, v] of Object.entries(op.props)) if (v === null) delete n.props[k];
        if (op.id === CONTENT && typeof op.props.title === "string") this.title.textContent = op.props.title;
        this.render(n, Object.keys(op.props));
        break;
      }
      case "insert": {
        const parent = this.nodes.get(op.parent);
        const child = this.nodes.get(op.child);
        if (!parent || !child) return;
        this.detach(child);
        const at = Math.max(0, Math.min(op.index, parent.children.length));
        parent.children.splice(at, 0, child.id);
        child.parent = parent.id;
        this.place(parent);
        this.layout(child);
        break;
      }
      case "remove": {
        const child = this.nodes.get(op.child);
        if (child && child.parent === op.parent) this.detach(child);
        break;
      }
      case "destroy":
        this.destroy(op.id);
        break;
      case "listen": {
        const n = this.nodes.get(op.id);
        if (!n) return;
        for (const e of op.events) n.listens.add(e);
        this.render(n, []);
        break;
      }
    }
  }

  private detach(child: Node) {
    if (child.parent === undefined) return;
    const parent = this.nodes.get(child.parent);
    if (parent) parent.children = parent.children.filter((c) => c !== child.id);
    child.parent = undefined;
    child.el.remove();
    if (parent) this.place(parent);
  }

  private destroy(id: number) {
    const n = this.nodes.get(id);
    if (!n || id === CONTENT) return;
    this.detach(n);
    const gone = (m: Node) => {
      for (const c of m.children) {
        const cn = this.nodes.get(c);
        if (cn && cn.parent === m.id) gone(cn);
      }
      m.cleanup?.();
      m.sheet?.remove();
      this.nodes.delete(m.id);
    };
    gone(n);
  }

  /** Put a node's children's elements in its box, in order. */
  private place(n: Node) {
    const els = n.children.map((c) => this.nodes.get(c)!.el);
    if (n.kind === "split") {
      const divider = n.box.querySelector<HTMLElement>(":scope > .split-divider") ?? this.divider(n);
      n.box.replaceChildren(...els.slice(0, 1), divider, ...els.slice(1));
      this.render(n, ["ratio"]);
      return;
    }
    if (n.kind === "vlist") {
      const spacer = n.box;
      for (const el of els) if (el.parentElement !== spacer) spacer.append(el);
      for (const el of [...spacer.children]) if (!els.includes(el as HTMLElement)) el.remove();
      return;
    }
    // Move only what's out of place, so focus and scroll positions survive.
    els.forEach((el, i) => {
      if (n.box.children[i] !== el) n.box.insertBefore(el, n.box.children[i] ?? null);
    });
    while (n.box.children.length > els.length) n.box.lastElementChild!.remove();
  }

  private make(id: number, kind: string, props: Props): Node {
    // Kinds that are HTML elements of another meaning get a name of their own.
    const tag = kind === "html" ? "html-doc" : kind === "canvas" ? "canvas-view" : kind;
    let el: HTMLElement;
    let box: HTMLElement;
    switch (kind) {
      case "button":
        el = h("button", { type: "button" });
        break;
      case "select":
        el = h("select");
        break;
      case "text_field":
        el = h("text_field");
        el.append(h("input", { type: "text" }));
        break;
      case "text_area":
        el = h("text_area");
        el.append(h("textarea"));
        break;
      case "checkbox":
      case "toggle":
        el = h("label", { "data-check": kind });
        el.append(h("input", { type: "checkbox", ...(kind === "toggle" ? { role: "switch" } : {}) }), h("span"));
        break;
      case "slider":
        el = h("input", { type: "range" });
        break;
      case "progress":
        el = h("progress");
        break;
      case "dialog":
        el = h("dialog", { open: "" });
        break;
      case "image":
        el = h("img", { alt: "", draggable: "false" });
        break;
      case "menu":
        el = h("button", { type: "button", "data-menu": "" });
        break;
      case "path":
        el = h("svg-path");
        el.append(svg("svg"));
        el.firstElementChild!.append(svg("path"));
        break;
      default:
        el = document.createElement(tag);
    }
    el.dataset.kind = kind;
    el.dataset.id = String(id);
    box = el;
    if (kind === "scroll" || kind === "canvas") {
      box = h("div", { class: kind === "scroll" ? "scroll-box" : "canvas-box" });
      el.append(box);
    }
    if (kind === "vlist") {
      el.tabIndex = 0;
      box = h("div", { class: "vlist-rows" });
      el.append(box);
    }
    const n: Node = { id, kind, props: { ...props }, el, box, children: [], listens: new Set() };
    this.wire(n);
    return n;
  }

  /** The events a node's own element makes, sent to the app. */
  private wire(n: Node) {
    const { el, id } = n;
    el.addEventListener("click", (e) => {
      if (n.kind === "menu") return this.menuPopup(n, e);
      if (!n.listens.has("click") || n.kind === "vlist") return;
      // A press inside a nested clickable belongs to it.
      if ((e.target as HTMLElement).closest("[data-clicks]") !== el) return;
      e.stopPropagation();
      this.event(id, "click", { mod: e.metaKey || e.ctrlKey, ...pointerModifiers(e) });
    });
    el.addEventListener("contextmenu", (e) => {
      const items = n.props.context_menu;
      if (!Array.isArray(items) || items.length === 0) {
        if (!n.listens.has("secondary")) return;
        e.preventDefault();
        e.stopPropagation();
        const r = el.getBoundingClientRect();
        this.event(id, "secondary", { x: e.clientX - r.left, y: e.clientY - r.top, w: r.width, h: r.height });
        return;
      }
      e.preventDefault();
      e.stopPropagation();
      popup(e.clientX, e.clientY, items.map((i) => this.item(i)), (chosen) => {
        if (typeof chosen === "string") this.event(id, "context", chosen);
        else this.runAction(chosen.action);
      });
    });
    el.addEventListener("pointerenter", () => n.listens.has("hover") && this.event(id, "hover", true));
    el.addEventListener("pointerleave", () => n.listens.has("hover") && this.event(id, "hover", false));
    this.track(n);
    this.dragging(n);
    switch (n.kind) {
      case "text_field":
      case "text_area": {
        const input = el.firstElementChild as HTMLInputElement | HTMLTextAreaElement;
        input.addEventListener("input", () => {
          this.event(id, "change", input.value);
          const bind = n.props.bind as { doc?: string; path?: string } | undefined;
          if (bind?.doc && bind.path) {
            try {
              this.db.update(bind.doc, pathPatch(bind.path, input.value));
            } catch (e) {
              console.warn("web-host: bound field:", e);
            }
          }
        });
        input.addEventListener("keydown", (e) => {
          const ke = e as KeyboardEvent;
          if (n.kind === "text_field" && ke.key === "Enter") this.event(id, "submit", input.value);
          if (ke.key === "Escape") {
            // A search field is cleared first, as the compositor does it.
            if (n.props.search && input.value) {
              ke.preventDefault();
              ke.stopPropagation();
              input.value = "";
              input.dispatchEvent(new Event("input"));
            } else this.event(id, "cancel");
          }
          if (ke.key === "Tab" && n.kind === "text_area" && n.props.tabs) {
            ke.preventDefault();
            const tab = n.props.tabs === true ? "\t" : String(n.props.tabs);
            input.setRangeText(tab, input.selectionStart ?? 0, input.selectionEnd ?? 0, "end");
            input.dispatchEvent(new Event("input"));
          }
        });
        const sel = () => {
          if (!n.listens.has("select") || document.activeElement !== input) return;
          const text = input.value;
          const cp = (i: number) => Array.from(text.slice(0, i)).length;
          const [a, b] = input.selectionDirection === "backward" ? [input.selectionEnd ?? 0, input.selectionStart ?? 0] : [input.selectionStart ?? 0, input.selectionEnd ?? 0];
          this.event(id, "select", [cp(a), cp(b)]);
        };
        input.addEventListener("select", sel);
        input.addEventListener("keyup", sel);
        input.addEventListener("pointerup", sel);
        break;
      }
      case "checkbox":
      case "toggle": {
        const input = el.querySelector("input")!;
        input.addEventListener("change", () => {
          el.toggleAttribute("data-checked", input.checked);
          this.event(id, "change", input.checked);
        });
        break;
      }
      case "slider":
        el.addEventListener("input", () => this.event(id, "change", Number((el as HTMLInputElement).value)));
        break;
      case "select":
        el.addEventListener("change", () => this.event(id, "change", (el as HTMLSelectElement).value));
        break;
      case "image":
        el.addEventListener("load", () => this.event(id, "state", "shown"));
        el.addEventListener("error", () => this.event(id, "state", "failed"));
        break;
      case "scroll":
        break;
      case "vlist":
        this.wireList(n);
        break;
      case "canvas":
        el.addEventListener(
          "wheel",
          (e) => {
            if (n.props.page) return;
            e.preventDefault();
            const v = this.view(n);
            const zmin = Number(n.props.zoom_min ?? 0.1);
            const zmax = Number(n.props.zoom_max ?? 32);
            let next: { x: number; y: number; zoom: number };
            if (e.ctrlKey) {
              const r = el.getBoundingClientRect();
              const px = e.clientX - r.left;
              const py = e.clientY - r.top;
              const zoom = Math.min(zmax, Math.max(zmin, v.zoom * Math.exp(-e.deltaY / 200)));
              next = { x: v.x + px / v.zoom - px / zoom, y: v.y + py / v.zoom - py / zoom, zoom };
            } else next = { x: v.x + e.deltaX / v.zoom, y: v.y + e.deltaY / v.zoom, zoom: v.zoom };
            this.look(n, next);
          },
          { passive: false },
        );
        // The hand tool: a drag moves the view, and what's on it hears nothing.
        el.addEventListener(
          "pointerdown",
          (e) => {
            if (n.props.pan !== true || n.props.page || e.button !== 0) return;
            e.preventDefault();
            e.stopPropagation();
            let at = { x: e.clientX, y: e.clientY };
            const stop = () => {
              removeEventListener("pointermove", move);
              removeEventListener("pointerup", stop);
            };
            const move = (m: PointerEvent) => {
              if (n.props.pan !== true) return stop();
              const v = this.view(n);
              const next = { x: v.x - (m.clientX - at.x) / v.zoom, y: v.y - (m.clientY - at.y) / v.zoom, zoom: v.zoom };
              at = { x: m.clientX, y: m.clientY };
              this.look(n, next);
            };
            addEventListener("pointermove", move);
            addEventListener("pointerup", stop);
          },
          true,
        );
        break;
    }
  }

  private view(n: Node) {
    const v = (n.props.view ?? {}) as { x?: number; y?: number; zoom?: number };
    return { x: v.x ?? 0, y: v.y ?? 0, zoom: v.zoom ?? 1 };
  }

  /** Have canvas `n` look at `to`, as far as its bounds let it, and those linked with it. */
  private look(n: Node, to: { x: number; y: number; zoom: number }) {
    const show = (c: Node, v: { x: number; y: number; zoom: number }) => {
      const [w, h] = (c.props.bounds as [number, number] | undefined) ?? [Infinity, Infinity];
      const keep = (at: number, size: number, shown: number) => (size === Infinity ? at : Math.max(0, Math.min(at, size - shown / v.zoom)));
      const next = { x: keep(v.x, w, c.el.clientWidth), y: keep(v.y, h, c.el.clientHeight), zoom: v.zoom };
      const was = this.view(c);
      if (next.x === was.x && next.y === was.y && next.zoom === was.zoom) return was;
      c.props.view = next;
      this.render(c, ["view"]);
      this.event(c.id, "view", next);
      return next;
    };
    const v = show(n, to);
    for (const c of this.nodes.values()) {
      const [x, y] = [n.props.link_x !== undefined && c.props.link_x === n.props.link_x, n.props.link_y !== undefined && c.props.link_y === n.props.link_y];
      if (c === n || c.kind !== "canvas" || !(x || y)) continue;
      const was = this.view(c);
      show(c, { x: x ? v.x : was.x, y: y ? v.y : was.y, zoom: v.zoom });
    }
  }

  /** `onTrack`: the pointer pressed the node and where it goes until let go. */
  private track(n: Node) {
    let active = false;
    const at = (e: PointerEvent) => {
      const r = n.el.getBoundingClientRect();
      return { x: e.clientX - r.left, y: e.clientY - r.top, w: r.width, h: r.height, ...pointerModifiers(e) };
    };
    n.el.addEventListener("pointerdown", (e) => {
      if (!n.listens.has("track") || e.button !== 0) return;
      active = true;
      n.el.setPointerCapture(e.pointerId);
      this.event(n.id, "track", { phase: "start", ...at(e) });
    });
    n.el.addEventListener("pointermove", (e) => active && this.event(n.id, "track", { phase: "move", ...at(e) }));
    const end = (e: PointerEvent, phase: string) => {
      if (!active) return;
      active = false;
      this.event(n.id, "track", { phase, ...at(e) });
    };
    n.el.addEventListener("pointerup", (e) => end(e, "end"));
    n.el.addEventListener("pointercancel", (e) => end(e, "cancel"));
  }

  /** `drag`: a node that hears clicks, pressed and moved, takes its group's nodes
   * of its rank or higher with it, and drops them on a `drop_target`. */
  private dragging(n: Node) {
    let start: { x: number; y: number; moved: boolean; nodes: Node[] } | null = null;
    n.el.addEventListener("pointerdown", (e) => {
      const key = n.props.drag as { group?: string; rank?: number } | null | undefined;
      if (!key || e.button !== 0) return;
      const nodes = [...this.nodes.values()].filter((m) => {
        const k = m.props.drag as { group?: string; rank?: number } | null | undefined;
        return k && k.group === key.group && (k.rank ?? 0) >= (key.rank ?? 0);
      });
      start = { x: e.clientX, y: e.clientY, moved: false, nodes };
      n.el.setPointerCapture(e.pointerId);
    });
    n.el.addEventListener("pointermove", (e) => {
      if (!start) return;
      const dx = e.clientX - start.x;
      const dy = e.clientY - start.y;
      if (!start.moved && Math.hypot(dx, dy) < 4) return;
      start.moved = true;
      for (const m of start.nodes) {
        m.el.style.translate = `${dx}px ${dy}px`;
        m.el.style.zIndex = "1000";
        m.el.style.pointerEvents = "none";
      }
    });
    n.el.addEventListener("pointerup", (e) => {
      if (!start) return;
      const { moved, nodes } = start;
      start = null;
      for (const m of nodes) {
        m.el.style.translate = "";
        m.el.style.zIndex = "";
        m.el.style.pointerEvents = "";
      }
      if (!moved) return;
      // The click that ends a drag isn't one.
      n.el.addEventListener("click", (c) => c.stopImmediatePropagation(), { capture: true, once: true });
      const under = document.elementsFromPoint(e.clientX, e.clientY);
      let target: string | null = null;
      for (const el of under) {
        const t = (el as HTMLElement).closest<HTMLElement>("[data-drop-target]");
        if (t && this.frame.contains(t)) {
          target = t.dataset.dropTarget ?? null;
          break;
        }
      }
      this.event(n.id, "drag_drop", { target });
    });
  }

  private wireList(n: Node) {
    const { el, id } = n;
    let anchor = -1;
    const rows = () => this.selectedRows(n);
    const select = (next: number[], keep?: number) => {
      const ranges = toRanges(next);
      n.props.selected = ranges;
      this.render(n, ["selected"]);
      this.event(id, "selection", ranges);
      if (keep !== undefined) this.scrollToRow(n, keep, true);
    };
    const rowAt = (e: MouseEvent) => {
      const row = (e.target as HTMLElement).closest<HTMLElement>("[data-row]");
      return row && el.contains(row) ? Number(row.dataset.row) : -1;
    };
    el.addEventListener("scroll", () => this.range(n));
    new ResizeObserver(() => this.range(n)).observe(el);
    el.addEventListener("click", (e) => {
      const row = rowAt(e);
      if (row < 0 || !n.props.selectable) return;
      const multiple = n.props.selectable === "multiple";
      const now = rows();
      if (multiple && e.shiftKey && anchor >= 0) {
        const [a, b] = anchor < row ? [anchor, row] : [row, anchor];
        select(Array.from({ length: b - a + 1 }, (_, i) => a + i));
      } else if (multiple && (e.metaKey || e.ctrlKey)) {
        select(now.includes(row) ? now.filter((r) => r !== row) : [...now, row]);
        anchor = row;
      } else {
        select([row]);
        anchor = row;
      }
    });
    el.addEventListener("dblclick", (e) => {
      const row = rowAt(e);
      if (row >= 0) this.event(id, "activate", row);
    });
    el.addEventListener("contextmenu", (e) => {
      const row = rowAt(e);
      if (row >= 0 && n.props.selectable && !rows().includes(row)) select([row]);
    }, true);
    el.addEventListener("keydown", (e) => {
      const count = Number(n.props.count ?? 0);
      const now = rows();
      const at = now.length ? now[now.length - 1]! : -1;
      if (n.props.selectable && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
        e.preventDefault();
        const to = Math.max(0, Math.min(count - 1, at + (e.key === "ArrowDown" ? 1 : -1)));
        if (e.shiftKey && n.props.selectable === "multiple" && anchor >= 0) {
          const [a, b] = anchor < to ? [anchor, to] : [to, anchor];
          select(Array.from({ length: b - a + 1 }, (_, i) => a + i), to);
        } else {
          anchor = to;
          select([to], to);
        }
      } else if (e.key === "Enter" && at >= 0) {
        e.preventDefault();
        this.event(id, "activate", at);
      } else if (n.props.tree && (e.key === "ArrowLeft" || e.key === "ArrowRight") && at >= 0) {
        e.preventDefault();
        this.event(id, "expand", [at, e.key === "ArrowRight"]);
      } else if (e.key === "a" && (e.metaKey || e.ctrlKey) && n.props.selectable === "multiple") {
        e.preventDefault();
        select(Array.from({ length: count }, (_, i) => i));
      }
    });
  }

  private selectedRows(n: Node): number[] {
    const out: number[] = [];
    for (const r of (n.props.selected as [number, number][] | undefined) ?? []) for (let i = r[0]; i <= r[1]; i++) out.push(i);
    return out;
  }

  private header(n: Node): number {
    return n.el.querySelector<HTMLElement>(":scope > .table-header")?.offsetHeight ?? 0;
  }

  /** Tell the app which rows show, when that changed. */
  private range(n: Node) {
    const rh = Number(n.props.row_height) || 24;
    const count = Number(n.props.count ?? 0);
    const top = Math.max(0, n.el.scrollTop - this.header(n));
    const first = Math.min(Math.max(0, count - 1), Math.floor(top / rh));
    const last = Math.max(first, Math.min(count - 1, Math.ceil((top + n.el.clientHeight) / rh) - 1));
    const end = n.el.scrollHeight - n.el.clientHeight;
    const atEnd = end > 0 && n.el.scrollTop >= end - 0.5;
    const key = count === 0 ? "" : `${first},${last},${atEnd}`;
    if (n.el.dataset.range === key) return;
    n.el.dataset.range = key;
    if (count > 0) this.event(n.id, "range", [first, last, atEnd]);
  }

  private scrollToRow(n: Node, row: number, justEnough: boolean) {
    const rh = Number(n.props.row_height) || 24;
    const top = row * rh;
    const view = n.el.clientHeight - this.header(n);
    if (!justEnough) n.el.scrollTop = top;
    else if (top < n.el.scrollTop) n.el.scrollTop = top;
    else if (top + rh > n.el.scrollTop + view) n.el.scrollTop = top + rh - view;
  }

  private divider(n: Node): HTMLElement {
    const d = h("div", { class: "split-divider" });
    d.addEventListener("pointerdown", (e) => {
      d.setPointerCapture(e.pointerId);
      const move = (m: PointerEvent) => {
        const r = n.el.getBoundingClientRect();
        const vertical = n.props.vertical === true;
        const ratio = Math.min(0.95, Math.max(0.05, vertical ? (m.clientY - r.top) / r.height : (m.clientX - r.left) / r.width));
        n.props.ratio = ratio;
        this.render(n, ["ratio"]);
        this.event(n.id, "change", ratio);
      };
      d.addEventListener("pointermove", move);
      d.addEventListener("pointerup", () => d.removeEventListener("pointermove", move), { once: true });
    });
    return d;
  }

  /** A menu item as the popup shows it: a label, or an action's label. */
  private item(i: unknown): { label: string; value: string | { action: string }; enabled: boolean } {
    if (typeof i === "string") return { label: i, value: i, enabled: true };
    const action = String((i as { action?: unknown })?.action ?? "");
    const declared = this.actions().find((a) => a.id === action);
    return { label: declared?.label ?? action, value: { action }, enabled: declared?.enabled !== false && !declared?.held };
  }

  /** The actions declared now: an open dialog's first, then the window's. */
  private actions(): { id: string; label?: string; enabled?: boolean; held?: boolean; node: number }[] {
    const out: { id: string; label?: string; enabled?: boolean; held?: boolean; node: number }[] = [];
    const dialogs = [...this.nodes.values()].filter((n) => n.kind === "dialog" && n.el.isConnected && !n.props.hidden);
    for (const n of [...dialogs, this.nodes.get(CONTENT)!]) {
      for (const a of (n.props.actions as { id: string; label?: string; enabled?: boolean; held?: boolean }[] | undefined) ?? []) out.push({ ...a, node: n.id });
      if (n.kind === "dialog") break;
    }
    return out;
  }

  /** Ask for action `id`: true if something declared it. */
  private runAction(id: string, code?: string): boolean {
    const a = this.actions().find((x) => x.id === id);
    if (!a || a.enabled === false) return false;
    if (a.held) {
      // Only a key can hold one.
      if (code === undefined) return false;
      if (![...this.held.values()].some((h) => h.id === id)) this.event(a.node, "action", { id, phase: "begin" });
      this.held.set(code, { id, node: a.node });
      return true;
    }
    this.event(a.node, "action", { id });
    return true;
  }

  /** The key `code` came up: what it held ends, unless another key holds it too. */
  private letGo(code: string) {
    const h = this.held.get(code);
    this.held.delete(code);
    if (h && ![...this.held.values()].some((o) => o.id === h.id)) this.event(h.node, "action", { id: h.id, phase: "end" });
  }

  private appMenu(anchor: HTMLElement) {
    const content = this.nodes.get(CONTENT)!;
    const items = [{ label: "About", value: "About", enabled: true }, ...((content.props.app_menu as unknown[] | undefined) ?? []).map((i) => this.item(i))];
    const r = anchor.getBoundingClientRect();
    popup(r.left, r.bottom, items, (chosen) => {
      if (typeof chosen === "string") this.event(CONTENT, "menu", chosen);
      else this.runAction(chosen.action);
    });
  }

  private menuPopup(n: Node, e: MouseEvent) {
    e.stopPropagation();
    const options = (n.props.options as unknown[] | undefined) ?? [];
    const r = n.el.getBoundingClientRect();
    popup(r.left, r.bottom, options.map((o) => this.item(o)), (chosen) => {
      if (typeof chosen === "string") this.event(n.id, "choose", chosen);
      else this.runAction(chosen.action);
    });
  }

  /** Keys: the keymap's actions first, then copy and paste, then `onKey`. */
  private key(e: KeyboardEvent) {
    // A held action's key, repeating.
    if (this.held.has(e.code)) return e.preventDefault();
    const target = e.target as HTMLElement;
    const inText = target.matches("input:not([type=checkbox]):not([type=range]), textarea, select");
    if (e.key === "Escape") {
      const dialog = [...this.nodes.values()].reverse().find((n) => n.kind === "dialog" && n.el.isConnected && !n.props.hidden);
      if (dialog) {
        e.preventDefault();
        return this.event(dialog.id, "cancel");
      }
    }
    const action = keymap[chord(e)];
    // A key alone (an app's `Space`) is the focused widget's first, if it takes it.
    const bare = !(e.metaKey || e.ctrlKey || e.altKey);
    const widgets = bare && (target.matches("button") ? [" ", "Enter"] : target.matches("input[type=range]") ? ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End", "PageUp", "PageDown"] : []);
    const widgetsKey = widgets && widgets.includes(e.key);
    if (action && (!inText || e.metaKey || e.ctrlKey) && !widgetsKey && this.runAction(action, e.code)) {
      e.preventDefault();
      return;
    }
    const mod = e.metaKey || e.ctrlKey;
    const listener = (event: string) => {
      for (let el: HTMLElement | null = target; el && this.frame.contains(el); el = el.parentElement) {
        const n = el.dataset.id ? this.nodes.get(Number(el.dataset.id)) : undefined;
        if (n?.listens.has(event)) return n;
      }
      return [...this.nodes.values()].find((n) => n.listens.has(event));
    };
    if (mod && !inText && ["c", "x", "v"].includes(e.key.toLowerCase())) {
      const event = { c: "copy", x: "cut", v: "paste" }[e.key.toLowerCase()]!;
      const n = listener(event);
      if (n) {
        e.preventDefault();
        const list = target.closest<HTMLElement>("[data-kind=vlist]");
        const ln = list ? this.nodes.get(Number(list.dataset.id)) : undefined;
        if (event === "paste") return this.event(n.id, event, { ...clip });
        return this.event(n.id, event, ln ? { rows: toRanges(this.selectedRows(ln)) } : {});
      }
    }
    if (inText && (e.key.length === 1 || ["Backspace", "Delete", "ArrowLeft", "ArrowRight", "Enter", "Home", "End"].includes(e.key))) return;
    const n = listener("key");
    if (!n || ["Tab", "Shift", "Meta", "Control", "Alt"].includes(e.key)) return;
    e.preventDefault();
    this.event(n.id, "key", { key: e.key, mods: { shift: e.shiftKey, ctrl: e.ctrlKey, alt: e.altKey, logo: e.metaKey } });
  }

  /** Lay a node out in its parent: its size, growth and place, as layout.rs does. */
  private layout(n: Node) {
    const s = n.el.style;
    const p = n.props;
    const parent = n.parent === undefined ? undefined : this.nodes.get(n.parent);
    const pk = parent?.kind ?? "";
    const row = ROWS.has(pk) || (pk === "split" && parent?.props.vertical !== true);
    const column = COLUMNS.has(pk) || pk === "vstack" || (pk === "split" && parent?.props.vertical === true) || parent?.id === CONTENT;
    const main = row ? "w" : "h";
    const cross = row ? "h" : "w";
    s.width = size(p.w) ?? "";
    s.height = size(p.h) ?? "";
    s.flexGrow = typeof p.grow === "number" ? String(p.grow) : "";
    s.flexBasis = "";
    s.alignSelf = "";
    s.minWidth = typeof p.min_w === "number" ? `${p.min_w}px` : "";
    s.minHeight = typeof p.min_h === "number" ? `${p.min_h}px` : "";
    s.maxWidth = typeof p.max_w === "number" ? `${p.max_w}px` : "";
    s.maxHeight = typeof p.max_h === "number" ? `${p.max_h}px` : "";
    s.flexShrink = SHRINKS.has(n.kind) && !(n.kind === "canvas" && typeof p[main] === "number") ? "" : "0";
    if (parent?.id === CONTENT) {
      // A root fills the window's content area unless it has a size of its own.
      if (p.h === undefined) {
        s.flexGrow = "1";
        s.flexBasis = "0";
        s.minHeight = s.minHeight || "0";
      }
      if (p.w === undefined) s.alignSelf = "stretch";
    } else if (row || column) {
      if (p[main] === "fill") {
        s.flexGrow = "1";
        s.flexBasis = "0";
      }
      if (p[cross] === "fill" && p[main] !== "fill") s.alignSelf = "stretch";
      // A child that grows along a stack takes the room it's given, not its content's.
      if (typeof p.grow === "number" && p.grow > 0 && p[main] === undefined) {
        if (main === "w" && !s.minWidth) s.minWidth = "0";
        if (main === "h" && !s.minHeight) s.minHeight = "0";
      }
    } else {
      if (p.w === "fill") s.width = "100%";
      if (p.h === "fill") s.height = "100%";
    }
    if (pk === "split") {
      // The first pane takes `ratio` of the space, the second the rest; each
      // keeps to its share even when what's in it is bigger.
      const ratio = Math.min(0.95, Math.max(0.05, Number(parent!.props.ratio ?? 0.5)));
      const first = parent!.children[0] === n.id;
      s.flexBasis = first ? `${ratio * 100}%` : "0";
      s.flexGrow = first ? "0" : "1";
      s.flexShrink = "1";
      s.minWidth = "0";
      s.minHeight = "0";
    }
    // Placed by x and y: in a group, a canvas, or anywhere not a stack.
    const placed = pk === "group" || pk === "canvas" || ((typeof p.x === "number" || typeof p.y === "number") && !row && !column && pk !== "grid");
    s.marginLeft = placed ? `${Number(p.x ?? 0)}px` : "";
    s.marginTop = placed ? `${Number(p.y ?? 0)}px` : "";
    if (pk === "vlist") {
      const rh = Number(parent!.props.row_height) || 24;
      const index = Number(p.index ?? 0);
      s.position = "absolute";
      s.top = `${index * rh}px`;
      s.height = `${rh}px`;
      n.el.dataset.row = String(index);
      n.el.classList.add("list-row");
      n.el.toggleAttribute("data-odd", parent!.props.striped === true && index % 2 === 1);
      n.el.toggleAttribute("data-selected", this.selectedRows(parent!).includes(index));
      const cols = parent!.props.columns as { width: number; grow?: number }[] | undefined;
      if (cols) n.el.style.setProperty("--columns", columnsCss(cols));
      n.el.classList.toggle("table-row", cols !== undefined);
    }
  }

  /** Bring a node's element up to date with its props. */
  private render(n: Node, changed: string[]) {
    const { el, box, props: p } = n;
    const has = (k: string) => changed.length === 0 || changed.includes(k);
    el.hidden = p.hidden === true;
    // The app's classes, after the window's own for its content area (a list's
    // rows get theirs back from layout below).
    el.className = [n.id === CONTENT ? "content" : "", typeof p.class === "string" ? p.class : ""].filter(Boolean).join(" ");
    if (n.listens.has("click")) el.dataset.clicks = "";
    if (typeof p.drop_target === "string") el.dataset.dropTarget = p.drop_target;
    if (n.listens.has("key") || p.focusable === true) {
      if (el.tabIndex < 0) el.tabIndex = 0;
    }
    if (has("debug") && typeof p.debug === "string") el.dataset.debug = p.debug;
    if (has("style")) this.nodeStyle(n);
    if (has("transition") && p.transition && typeof p.transition === "object") {
      el.style.transition = Object.entries(p.transition as Record<string, unknown>)
        .map(([k, v]) => {
          const [ms, ease] = Array.isArray(v) ? v : [v, "ease"];
          const prop = k === "x" ? "margin-left" : k === "y" ? "margin-top" : k.includes("color") ? "background-color, color, border-color" : "transform";
          return prop.split(", ").map((q) => `${q} ${ms}ms ${ease}`).join(", ");
        })
        .join(", ");
    }
    if (COLUMNS.has(n.kind) || ROWS.has(n.kind) || n.kind === "grid") {
      const s = box.style;
      s.padding = padding(p.padding) ?? "";
      s.gap = length(p.gap) ?? "";
      const align: Record<string, string> = { start: "flex-start", center: "center", end: "flex-end", stretch: "stretch" };
      s.alignItems = align[String(p.align)] ?? "";
      const justify: Record<string, string> = { start: "flex-start", center: "center", end: "flex-end", between: "space-between", around: "space-around" };
      s.justifyContent = justify[String(p.justify)] ?? "";
      s.flexWrap = p.wrap === true ? "wrap" : "";
      if (n.kind === "grid") s.gridTemplateColumns = `repeat(${Math.max(1, Math.min(64, Number(p.columns ?? 2)))}, 1fr)`;
      if (p.color !== undefined) box.style.background = color(p.color) ?? "";
    }
    if (n.id !== CONTENT && n.parent !== undefined) this.layout(n);
    switch (n.kind) {
      case "label":
      case "text": {
        if (has("text") || has("runs")) {
          if (Array.isArray(p.runs)) {
            el.replaceChildren(
              ...(p.runs as { text: string; font?: string; size?: number; weight?: string | number; italic?: boolean; color?: string }[]).map((r) => {
                const span = h("span");
                span.textContent = r.text;
                if (r.font) span.style.fontFamily = `"${r.font}"`;
                if (r.size) span.style.fontSize = `${r.size}px`;
                if (r.weight !== undefined) span.style.fontWeight = String(r.weight);
                if (r.italic) span.style.fontStyle = "italic";
                if (r.color) span.style.color = color(r.color) ?? "";
                return span;
              }),
            );
          } else el.textContent = String(p.text ?? "");
        }
        el.style.fontSize = typeof p.size === "number" ? `${p.size}px` : "";
        el.style.color = color(p.color) ?? "";
        el.style.fontWeight = p.weight === undefined ? "" : String(p.weight);
        el.style.textAlign = typeof p.align === "string" ? p.align : "";
        el.classList.toggle("truncate", p.truncate === true);
        el.classList.toggle("selectable", p.selectable === true);
        el.style.textShadow = textShadow(p.shadow) ?? "";
        el.style.webkitTextStroke = typeof p.stroke === "string" ? `${p.stroke_width ?? 1}px ${color(p.stroke)}` : "";
        break;
      }
      case "button": {
        el.replaceChildren();
        const name = p.icon;
        if (typeof name === "string" && name) el.append(iconEl(name, el));
        if (typeof p.label === "string" && p.label) el.append(document.createTextNode(p.label));
        if (!p.label && p.icon) el.setAttribute("aria-label", String(p.icon));
        el.style.fontSize = typeof p.size === "number" ? `${p.size}px` : "";
        el.style.background = color(p.color) ?? "";
        el.style.color = color(p.text_color) ?? "";
        (el as HTMLButtonElement).disabled = p.disabled === true;
        break;
      }
      case "menu": {
        el.replaceChildren();
        if (typeof p.icon === "string" && p.icon) el.append(iconEl(p.icon, el));
        if (typeof p.label === "string") el.append(document.createTextNode(p.label));
        el.append(iconEl("chevron-down", el));
        break;
      }
      case "checkbox":
      case "toggle": {
        const input = el.querySelector("input")!;
        if (has("checked")) input.checked = p.checked === true;
        el.toggleAttribute("data-checked", input.checked);
        el.querySelector("span")!.textContent = String(p.label ?? "");
        break;
      }
      case "slider": {
        const input = el as HTMLInputElement;
        input.min = String(p.min ?? 0);
        input.max = String(p.max ?? 100);
        input.step = String(p.step ?? 1);
        if (has("value") && p.value !== undefined) input.value = String(p.value);
        break;
      }
      case "select": {
        const sel = el as HTMLSelectElement;
        if (has("options")) {
          sel.replaceChildren(
            ...((p.options as string[] | undefined) ?? []).map((o) => {
              const opt = h("option") as HTMLOptionElement;
              opt.value = opt.textContent = String(o);
              return opt;
            }),
          );
        }
        if (p.value !== undefined) sel.value = String(p.value);
        break;
      }
      case "text_field":
      case "text_area": {
        const input = el.firstElementChild as HTMLInputElement | HTMLTextAreaElement;
        if (has("value") && typeof p.value === "string" && input.value !== p.value) input.value = p.value;
        input.placeholder = String(p.placeholder ?? "");
        if (input instanceof HTMLInputElement) input.type = p.secret === true ? "password" : "text";
        input.style.fontSize = typeof p.size === "number" ? `${p.size}px` : "";
        if (p.syntax || p.lineNumbers) input.classList.add("code");
        input.readOnly = p.readOnly === true;
        if (changed.includes("focus") && p.focus) setTimeout(() => input.focus());
        if (changed.includes("selection") && Array.isArray(p.selection)) {
          const [a, b] = p.selection as [number, number];
          const at = (i: number) => Array.from(input.value).slice(0, i).join("").length;
          input.focus();
          input.setSelectionRange(Math.min(at(a), at(b)), Math.max(at(a), at(b)), a > b ? "backward" : "forward");
        }
        if (has("bind")) this.bind(n, input);
        break;
      }
      case "progress": {
        const bar = el as HTMLProgressElement;
        if (typeof p.value === "number") bar.value = Math.max(0, Math.min(1, p.value));
        else bar.removeAttribute("value");
        bar.max = 1;
        break;
      }
      case "image": {
        const img = el as HTMLImageElement;
        if (has("blob") && typeof p.blob === "string") img.src = `/__blob/${p.blob}`;
        img.style.objectFit = p.fit === "cover" || p.fit === "contain" ? p.fit : "fill";
        img.style.borderRadius = typeof p.radius === "number" ? `${p.radius}px` : "";
        break;
      }
      case "icon": {
        el.replaceChildren(iconEl(String(p.name ?? ""), el));
        el.style.fontSize = typeof p.size === "number" ? `${p.size}px` : "";
        el.style.color = color(p.color) ?? "";
        break;
      }
      case "rect": {
        const s = el.style;
        const g = p.gradient === undefined ? undefined : gradient(p.color, p.gradient, p.gradient_shape, p.gradient_angle);
        s.background = g ?? color(p.color) ?? "";
        s.borderRadius = typeof p.radius === "number" ? `${p.radius}px` : "";
        s.borderStyle = "solid";
        s.borderWidth = typeof p.border_width === "number" ? `${p.border_width}px` : "";
        s.borderColor = color(p.border_color) ?? "";
        break;
      }
      case "group": {
        el.style.overflow = p.clip === true ? "hidden" : "";
        const t: string[] = [];
        if (typeof p.rotate === "number") t.push(`rotate(${p.rotate}deg)`);
        const sc = typeof p.scale === "number" ? p.scale : 1;
        if (sc !== 1 || p.scale_x !== undefined || p.scale_y !== undefined) t.push(`scale(${sc * Number(p.scale_x ?? 1)}, ${sc * Number(p.scale_y ?? 1)})`);
        if (typeof p.skew_x === "number" || typeof p.skew_y === "number") t.push(`skew(${p.skew_x ?? 0}deg, ${p.skew_y ?? 0}deg)`);
        el.style.transform = t.join(" ");
        el.style.opacity = typeof p.opacity === "number" ? String(p.opacity) : "";
        el.style.mixBlendMode = typeof p.blend === "string" ? p.blend : "";
        // Masks (`mask`) aren't shown here.
        el.style.clipPath = typeof p.clip_path === "string" ? `path(${p.clip_rule === "evenodd" ? "evenodd, " : ""}${JSON.stringify(p.clip_path)})` : "";
        el.style.transformOrigin = `${Number(p.origin_x ?? 0.5) * 100}% ${Number(p.origin_y ?? 0.5) * 100}%`;
        break;
      }
      case "scroll": {
        // It shows something else now: the last one's place is kept, and this
        // one starts where it was left, or at its top.
        const place = typeof p.place === "string" ? p.place : undefined;
        const kept = scrollPlaces.get(el) ?? { places: new Map<string, number>() };
        scrollPlaces.set(el, kept);
        if (place !== kept.last) {
          if (kept.last !== undefined) {
            kept.places.set(kept.last, el.scrollTop);
            const to = (place !== undefined ? kept.places.get(place) : undefined) ?? 0;
            if (typeof p.scroll_to_y !== "number" || !changed.includes("scroll_to_y")) requestAnimationFrame(() => (el.scrollTop = to));
          }
          kept.last = place;
        }
        if (changed.includes("scroll_to_y") && typeof p.scroll_to_y === "number") {
          const y = p.scroll_to_y;
          requestAnimationFrame(() => (el.scrollTop = y));
        }
        break;
      }
      case "split": {
        const vertical = p.vertical === true;
        el.style.flexDirection = vertical ? "column" : "row";
        el.classList.toggle("vertical", vertical);
        if (has("ratio") || has("vertical")) for (const c of n.children) this.layout(this.nodes.get(c)!);
        break;
      }
      case "vlist":
        this.renderList(n, changed);
        break;
      case "dialog":
        break;
      case "graph": {
        const values = (p.values as number[] | undefined) ?? [];
        const count = Math.max(Number(p.count ?? values.length), values.length, 1);
        const g = svg("svg");
        g.setAttribute("viewBox", `0 0 ${count} 1`);
        g.setAttribute("preserveAspectRatio", "none");
        values.forEach((v, i) => {
          const r = svg("rect");
          const hgt = Math.max(0, Math.min(1, v));
          r.setAttribute("x", String(count - values.length + i));
          r.setAttribute("y", String(1 - hgt));
          r.setAttribute("width", "0.8");
          r.setAttribute("height", String(hgt));
          r.setAttribute("fill", color(p.color) ?? "var(--accent)");
          g.append(r);
        });
        el.replaceChildren(g);
        break;
      }
      case "path": {
        const g = el.firstElementChild as SVGSVGElement;
        const path = g.firstElementChild as SVGPathElement;
        if (typeof p.d === "string") path.setAttribute("d", p.d);
        if (Array.isArray(p.view_box)) g.setAttribute("viewBox", (p.view_box as number[]).join(" "));
        else g.removeAttribute("viewBox");
        const stroke = color(p.stroke);
        const fill = p.fill === "none" || (stroke && p.fill === undefined) ? "none" : (color(p.fill) ?? "currentColor");
        path.setAttribute("fill", fill);
        path.setAttribute("fill-rule", String(p.fill_rule ?? "nonzero"));
        if (stroke) {
          path.setAttribute("stroke", stroke);
          path.setAttribute("stroke-width", String(p.stroke_width ?? 1));
          path.setAttribute("stroke-linecap", String(p.stroke_cap ?? "butt"));
          path.setAttribute("stroke-linejoin", String(p.stroke_join ?? "miter"));
          if (Array.isArray(p.stroke_dash)) path.setAttribute("stroke-dasharray", (p.stroke_dash as number[]).join(" "));
        } else path.removeAttribute("stroke");
        if (p.w === undefined && p.h === undefined && Array.isArray(p.view_box)) {
          const vb = p.view_box as number[];
          el.style.width = `${vb[2]}px`;
          el.style.height = `${vb[3]}px`;
        }
        break;
      }
      case "canvas": {
        const v = this.view(n);
        const page = p.page as [number, number] | null | undefined;
        el.style.cursor = p.pan === true ? "grab" : "";
        if (page) {
          const scale = Math.min(el.clientWidth / page[0], el.clientHeight / page[1]) || 1;
          box.style.width = `${page[0]}px`;
          box.style.height = `${page[1]}px`;
          box.style.transform = `translate(${(el.clientWidth - page[0] * scale) / 2}px, ${(el.clientHeight - page[1] * scale) / 2}px) scale(${scale})`;
          box.style.overflow = "hidden";
        } else box.style.transform = `scale(${v.zoom}) translate(${-v.x}px, ${-v.y}px)`;
        if (changed.includes("reveal") && Array.isArray(p.reveal)) {
          const [x, y, w, h] = p.reveal as [number, number, number, number];
          const keep = (at: number, from: number, size: number, shown: number) => Math.min(Math.max(at, from + size - shown), from);
          this.look(n, { x: keep(v.x, x, w, el.clientWidth / v.zoom), y: keep(v.y, y, h, el.clientHeight / v.zoom), zoom: v.zoom });
        }
        break;
      }
      case "html":
        if (has("doc")) el.replaceChildren(...htmlBlocks(p.doc));
        break;
      case "terminal":
      case "surface":
      case "shader":
      case "magnifier":
        el.textContent = n.kind === "terminal" ? "Terminal" : n.kind === "surface" ? `${String(p.service ?? "surface")}` : n.kind === "magnifier" ? "Magnifier" : `${String(p.effect ?? "shader")} effect`;
        break;
    }
  }

  private renderList(n: Node, changed: string[]) {
    const p = n.props;
    const rh = Number(p.row_height) || 24;
    const count = Number(p.count ?? 0);
    const cols = p.columns as { key: string; title: string; width: number; grow?: number; align?: string; sortable?: boolean }[] | undefined;
    let head = n.el.querySelector<HTMLElement>(":scope > .table-header");
    if (cols) {
      if (!head) {
        head = h("div", { class: "table-header" });
        n.el.prepend(head);
      }
      head.style.setProperty("--columns", columnsCss(cols));
      const sort = p.sort as { key: string; dir: string } | undefined;
      head.replaceChildren(
        ...cols.map((c) => {
          const cell = h(c.sortable ? "button" : "span", { class: "table-title" });
          cell.textContent = c.title + (sort?.key === c.key ? (sort.dir === "asc" ? " ▲" : " ▼") : "");
          cell.style.textAlign = c.align ?? "left";
          if (c.sortable) cell.addEventListener("click", () => this.event(n.id, "sort", c.key));
          return cell;
        }),
      );
    } else head?.remove();
    n.box.style.height = `${count * rh}px`;
    // Rows wider than the list scroll sideways.
    n.box.style.minWidth = typeof p.content_width === "number" ? `${p.content_width}px` : "";
    if (changed.includes("selected") || changed.includes("striped") || changed.length === 0) {
      const sel = new Set(this.selectedRows(n));
      for (const c of n.children) {
        const row = this.nodes.get(c);
        if (!row) continue;
        const i = Number(row.props.index ?? 0);
        row.el.toggleAttribute("data-selected", sel.has(i));
        row.el.toggleAttribute("data-odd", p.striped === true && i % 2 === 1);
      }
      if (changed.includes("selected") && sel.size > 0 && !changed.includes("scroll_to_row")) this.scrollToRow(n, Math.min(...sel), true);
    }
    if (changed.includes("scroll_to_row") && typeof p.scroll_to_row === "number") {
      const row = p.scroll_to_row;
      requestAnimationFrame(() => this.scrollToRow(n, row, false));
    }
    if (changed.includes("focus") && p.focus) setTimeout(() => n.el.focus());
    // Rows change with count and size: say what shows (after layout).
    requestAnimationFrame(() => this.range(n));
  }

  /** A field bound to a document's text field: shows it, and follows it. */
  private bind(n: Node, input: HTMLInputElement | HTMLTextAreaElement) {
    n.cleanup?.();
    n.cleanup = undefined;
    const bind = n.props.bind as { doc?: string; path?: string } | undefined;
    if (!bind?.doc || !bind.path) return;
    const path = bind.path;
    const show = (docs: { data: Record<string, unknown> }[]) => {
      const v = docs[0] ? getPathValue(docs[0].data, path) : "";
      const text = typeof v === "string" ? v : "";
      if (input.value !== text) input.value = text;
    };
    // `watch` on just this document: its type isn't known here, so query by id over every type.
    const doc = this.db.docs.get(bind.doc);
    if (!doc) return;
    n.cleanup = this.db.watch({ type: doc.type, where: { $id: bind.doc } }, (part) => show((part as { docs: { data: Record<string, unknown> }[] }).docs));
  }

  /** A node's own `style`: a sheet for it and what's inside it. */
  private nodeStyle(n: Node) {
    const css = n.props.style;
    if (typeof css !== "string" || css === "") {
      n.sheet?.remove();
      n.sheet = undefined;
      return;
    }
    if (!n.sheet) {
      n.sheet = document.createElement("style");
      document.head.append(n.sheet);
    }
    n.sheet.textContent = `@layer app {\n${toCss(css, `[data-window="${this.id}"] [data-id="${n.id}"]`, theme)}\n}`;
  }
}

let zTop = 10;

function h(tag: string, attrs: Record<string, string> = {}): HTMLElement {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v);
  return el;
}

function svg(tag: string): SVGElement {
  return document.createElementNS("http://www.w3.org/2000/svg", tag);
}

/** A Lucide icon, as a character of the icon font. `$name` is the icon a sheet's
 * `--name` variable holds (`$disclosure-icon`), read where `at` is. */
function iconEl(name: string, at?: HTMLElement): HTMLElement {
  const span = h("span", { class: "icon", "aria-hidden": "true" });
  let icon = name;
  if (name.startsWith("$")) {
    const v = getComputedStyle(at?.isConnected ? at : document.documentElement).getPropertyValue(`--${name.slice(1)}`).trim();
    icon = v || (name.endsWith("-open") ? "chevron-down" : "chevron-right");
  }
  const cp = icons[icon];
  span.textContent = cp === undefined ? "" : String.fromCodePoint(cp);
  return span;
}

/** Table columns as a grid's columns: fixed widths, and growers sharing the rest. */
function columnsCss(cols: { width: number; grow?: number }[]): string {
  return cols.map((c) => (c.grow ? `minmax(${c.width}px, ${c.grow}fr)` : `${c.width}px`)).join(" ");
}

/** Row indexes as sorted, merged `[first, last]` ranges, as the SDK sends them. */
function toRanges(rows: number[]): [number, number][] {
  const sorted = [...new Set(rows)].sort((a, b) => a - b);
  const out: [number, number][] = [];
  for (const r of sorted) {
    const last = out[out.length - 1];
    if (last && r === last[1] + 1) last[1] = r;
    else out.push([r, r]);
  }
  return out;
}

function getPathValue(data: unknown, path: string): unknown {
  let v = data;
  for (const k of path.split(".")) v = v !== null && typeof v === "object" ? (v as Record<string, unknown>)[k] : undefined;
  return v;
}

function pathPatch(path: string, value: unknown): Record<string, unknown> {
  return path
    .split(".")
    .reverse()
    .reduce<unknown>((inner, k) => ({ [k]: inner }), value) as Record<string, unknown>;
}

/** An `html` node's tree, roughly: its text, a paragraph per block. The real one
 * is laid out by the compositor from simplehtml's tree; this shows what it says. */
function htmlBlocks(doc: unknown): HTMLElement[] {
  const out: HTMLElement[] = [];
  let line: string[] = [];
  const flush = () => {
    const text = line.join("").replace(/\s+/g, " ").trim();
    if (text) {
      const para = h("p");
      para.textContent = text;
      out.push(para);
    }
    line = [];
  };
  const walk = (v: unknown, key = "") => {
    if (typeof v === "string") {
      if (key === "text") line.push(v);
      return;
    }
    if (Array.isArray(v)) return v.forEach((x) => walk(x, key));
    if (v && typeof v === "object") {
      const o = v as Record<string, unknown>;
      const block = "block" in o || "children" in o || "items" in o;
      for (const [k, x] of Object.entries(o)) walk(x, k);
      if (block) flush();
    }
  };
  walk(doc);
  flush();
  return out;
}

/** Drag a window by its title bar. */
function dragWindow(bar: HTMLElement, frame: HTMLElement) {
  bar.addEventListener("pointerdown", (e) => {
    if ((e.target as HTMLElement).closest("button")) return;
    bar.setPointerCapture(e.pointerId);
    const x0 = e.clientX - frame.offsetLeft;
    const y0 = e.clientY - frame.offsetTop;
    const move = (m: PointerEvent) => {
      frame.style.left = `${m.clientX - x0}px`;
      frame.style.top = `${Math.max(0, m.clientY - y0)}px`;
    };
    bar.addEventListener("pointermove", move);
    bar.addEventListener("pointerup", () => bar.removeEventListener("pointermove", move), { once: true });
  });
}

type Item = { label: string; value: string | { action: string }; enabled: boolean };

/** A menu at (`x`, `y`) of `items`; `chosen` hears the one picked. */
function popup(x: number, y: number, items: Item[], chosen: (value: string | { action: string }) => void) {
  document.querySelector(".menu-surface")?.remove();
  const menu = h("div", { class: "menu-surface", role: "menu" });
  menu.style.left = `${x}px`;
  menu.style.top = `${y}px`;
  const close = () => {
    menu.remove();
    document.removeEventListener("pointerdown", outside, true);
  };
  const outside = (e: Event) => {
    if (!menu.contains(e.target as globalThis.Node)) close();
  };
  for (const item of items) {
    const b = h("button", { type: "button", role: "menuitem", class: "menu-item" }) as HTMLButtonElement;
    b.textContent = item.label;
    b.disabled = !item.enabled;
    b.addEventListener("click", () => {
      close();
      chosen(item.value);
    });
    menu.append(b);
  }
  menu.addEventListener("keydown", (e) => {
    const buttons = [...menu.querySelectorAll<HTMLButtonElement>("button:not(:disabled)")];
    const at = buttons.indexOf(document.activeElement as HTMLButtonElement);
    if (e.key === "Escape") close();
    else if (e.key === "ArrowDown") buttons[(at + 1) % buttons.length]?.focus();
    else if (e.key === "ArrowUp") buttons[(at - 1 + buttons.length) % buttons.length]?.focus();
    else return;
    e.preventDefault();
  });
  document.body.append(menu);
  menu.querySelector<HTMLButtonElement>("button:not(:disabled)")?.focus();
  setTimeout(() => document.addEventListener("pointerdown", outside, true));
}
