// Windows and their content. An app builds its UI once; props given as functions
// are reactive, and an effect sends a `set` op whenever one changes. Ops are queued
// and sent as one commit per microtask, so a burst of changes is one message.
//
//   openWindow({ title: "Counter" }, () => {
//     const [count, setCount] = signal(0);
//     return vstack({ padding: 16, gap: 12 },
//       label({ text: () => `Count: ${count()}`, size: 20 }),
//       button({ label: "Add one", onClick: () => setCount((n) => n + 1) }));
//   });
//
// Widgets run in the compositor: typing, sliders, scrolling and menus happen
// there without waiting for the app, which hears the results through `on*`
// handlers (`onChange` with the new value, `onSubmit`, `onCancel`, `onRange`,
// `onReorder`).
// A window lasts as long as its `open_window` request: closing it cancels the
// request, and the compositor removes the window when the app goes away.

import { appId, request, stream } from "./bus.ts";
import { here, origin, sdkCode } from "./debug.ts";
import { logError, logWarn, queueMicrotask } from "./env.ts";
import type { ActionDone, AnswerCloseParams, CheckStyleResult, ExportCanvasParams, ExportCanvasResult, ExportFormat, ExportSheet, ClipFile, ClipImage, Clipboard, CommitResult, FullScreenParams, FullScreenResult, KeepWindowParams, KeptResult, NodeKind, RaiseWindowResult, SceneOp, StyleError, WindowActionsResult, WindowEvent } from "./protocol.ts";
import { effect, onCleanup, root, signal, untrack } from "./signals.ts";
import type { Signal } from "./signals.ts";

/** Where this module starts, so debug names pass over its frames. */
const FROM = here();

/** A prop's value, or a function of signals that gives it (and keeps it current). */
export type Prop<T> = T | (() => T);

/** A node in a window's scene. */
export interface UiNode {
  readonly id: number;
}

/** A key an `onKey` node hears: `key` as the web's `KeyboardEvent.key`
 * ("ArrowLeft", "Enter", " ", "z"), and the modifiers held (`logo` is Command). */
export interface KeyEvent {
  readonly key: string;
  readonly mods: { readonly shift: boolean; readonly ctrl: boolean; readonly alt: boolean; readonly logo: boolean };
}

/** Whether `e` is Command (or Ctrl) with `letter` and nothing else.
 *
 * @deprecated Declare an action (`openWindow`'s `actions`) instead: which keys ask
 * for it is the user's choice, and a menu or a script can ask for it too. */
export function isCommand(e: KeyEvent, letter: string): boolean {
  return e.key.toLowerCase() === letter && (e.mods.logo || e.mods.ctrl) && !e.mods.alt && !e.mods.shift;
}

/**
 * Something the app does, by name: `new-document`, `undo`, `print` (the standard
 * ones are in docs/keymap.md), or one of its own, named `app.name-of-action`
 * (`mail.archive`). The app never hears which key, menu or script asked.
 */
export type AppAction = {
  id: string;
  /** What menus call it. A standard action has a name of its own without one. */
  label?: string;
  /** Whether it can be done now: it's dimmed in menus when it can't. */
  enabled?: boolean;
} & (
  | { run: () => void; hold?: undefined }
  | {
      /**
       * Instead of `run`, for something done as long as its keys are down (a hand
       * tool): called with `true` as they go down and `false` once they're up. The
       * `false` always comes, and once: also when the window stops being the one on
       * top, a dialog or menu opens, or the action's turned off or taken away. A key
       * that repeats doesn't call it again. Only for an action of the app's own, and
       * only keys ask for it, so there's no use putting it in a menu.
       */
      hold: (held: boolean) => void;
      run?: undefined;
    }
);

/** An item of a menu: a label the app hears, or one of its `actions`, shown with
 * its name there and the keys that ask for it. */
export type MenuItem = string | { readonly action: string };

/** A copy or cut heard by `onCopy` or `onCut`: in a selectable list, its
 * selected rows as `[first, last]` ranges. */
export interface CopyEvent {
  readonly rows?: readonly (readonly [number, number])[];
}

/** A paste heard by `onPaste`: what's on the clipboard, in every form it has.
 * `text` is always there; take `html` or `image` if the app understands them. */
export interface PasteEvent {
  readonly text: string;
  readonly doc?: string | null;
  /** The same as styled text: an HTML fragment. */
  readonly html?: string;
  /** A picture, by the blob db holds it in (`{"$blob": image.blob}`). */
  readonly image?: ClipImage;
  /** Files (copied in Files), each by its blob; `text` holds their names. */
  readonly files?: readonly ClipFile[];
}

export type { ClipFile, ClipImage, Clipboard };

/** A node's place among the nodes that can be dragged (see `Common.drag`). */
export interface DragKey {
  readonly group: string;
  readonly rank: number;
}

/** A size: pixels, a percentage of the parent (`"50%"`), or `"fill"` for the free space. */
export type Size = number | `${number}%` | "fill";

/** The node id of a window's content area. */
const CONTENT = 1;

/** Which handler prop each compositor event calls. */
const HANDLERS: Record<string, string> = {
  onClick: "click",
  onChange: "change",
  onSubmit: "submit",
  onCancel: "cancel",
  onRange: "range",
  onNearTop: "near_top",
  onChoose: "choose",
  onSelect: "select",
  onReorder: "reorder",
  onScrub: "scrub",
  onTrack: "track",
  onSecondaryClick: "secondary",
  onHover: "hover",
  onSelectionChange: "selection",
  onActivate: "activate",
  onExpand: "expand",
  onSort: "sort",
  onColumnsChange: "columns",
  onContextMenu: "context",
  onDrop: "drop",
  onKey: "key",
  onDragDrop: "drag_drop",
  onLink: "link",
  onLoadImage: "load_image",
  onFound: "found",
  onCommand: "command",
  onView: "view",
  onObjects: "objects",
  onEdit: "edit",
  onPoints: "points",
  onError: "error",
  onState: "state",
  onCopy: "copy",
  onCut: "cut",
  onPaste: "paste",
  onParagraph: "paragraph",
  onPages: "pages",
  onTable: "table",
  onPlaces: "places",
  onTyping: "typing",
  onTall: "tall",
  onParas: "paras",
  onLost: "lost",
};

/** Handler props that hear one field of their event's value. */
const FIELD: Record<string, string> = { onObjects: "selected", onPoints: "object", onTyping: "object" };

/** SDK prop names the compositor spells differently. */
const RENAMED: Record<string, string> = {
  contextMenu: "context_menu",
  dragOut: "drag_out",
  scrollKeys: "scroll_keys",
  dropTarget: "drop_target",
};

/** Events the compositor sends only to apps that ask (`listen`). */
const LISTENED = new Set(["click", "select", "key", "state", "copy", "cut", "paste", "track", "secondary", "hover"]);

type Handler = (value: unknown) => void;

/**
 * What the modifier keys held ask of a click or a drag. The user's keymap says
 * which key is which, so an app goes by these and never by the keys: the usual
 * ones are given here.
 */
export interface PointerModifiers {
  /** Keep to one direction, a shape or even steps (Shift). */
  readonly constrain: boolean;
  /** Add to what's selected, or take away from it, rather than selecting anew (Shift). */
  readonly add_to_selection: boolean;
  /** Drag a copy, and leave what's dragged where it is (Alt). */
  readonly duplicate: boolean;
}

function pointerModifiers(value: unknown): PointerModifiers {
  const held = (value ?? {}) as Partial<Record<keyof PointerModifiers, unknown>>;
  return { constrain: held.constrain === true, add_to_selection: held.add_to_selection === true, duplicate: held.duplicate === true };
}

/** A click heard by `onClick`. */
export interface ClickEvent extends PointerModifiers {
  /** Mod (Command, or Ctrl on a PC) was held: do more, such as open in a new window. */
  readonly mod: boolean;
}

function clickEvent(value: unknown): ClickEvent {
  return { mod: (value as { mod?: unknown } | null)?.mod === true, ...pointerModifiers(value) };
}

class Win {
  nextId = CONTENT + 1;
  ops: SceneOp[] = [];
  scheduled = false;
  /** How many commits the compositor hasn't answered yet. */
  unanswered = 0;
  closed = false;
  handlers = new Map<number, Map<string, Handler>>();
  /** The window's `details`, in the order they were made. */
  readonly details = new Set<Member>();
  readonly id: number;

  constructor(id: number) {
    this.id = id;
  }

  send(op: SceneOp) {
    if (this.closed) return;
    this.ops.push(op);
    if (!this.scheduled) {
      this.scheduled = true;
      queueMicrotask(() => this.flush());
    }
  }

  /**
   * Send what has gathered as one commit. One is sent at a time: while the
   * compositor hasn't answered the last, later changes gather here and go together
   * when it does. So an app that changes its window faster than the compositor
   * takes the changes sends fewer, larger commits, not a queue of them that only
   * grows (#1430). `now` sends regardless, for a request that must come after
   * these changes.
   */
  flush(now = false) {
    this.scheduled = false;
    if (this.closed || this.ops.length === 0) return;
    if (this.unanswered > 0 && !now) return;
    const ops = this.ops;
    this.ops = [];
    this.unanswered++;
    request<CommitResult | null>("compositor", "commit", { window: this.id, ops })
      .then(
        (r) => r?.style_errors?.forEach((s) => logStyleErrors(s.errors)),
        (e: Error) => logError(`commit to window ${this.id} failed: ${e.message}`),
      )
      .finally(() => {
        this.unanswered--;
        // What gathered meanwhile.
        if (this.unanswered === 0) this.flush();
      });
  }

  on(id: number, event: string, handler: Handler) {
    let byEvent = this.handlers.get(id);
    if (!byEvent) this.handlers.set(id, (byEvent = new Map()));
    byEvent.set(event, handler);
  }
}

/** The window whose content is being built. */
let building: Win | null = null;

function win(): Win {
  if (!building) throw new Error("UI nodes are made inside openWindow's build function (or an each() row)");
  return building;
}

/** Make a node of `kind`. Function-valued props are reactive; `on*` props are handlers. */
export function node(kind: NodeKind, props: Record<string, unknown> = {}, children: UiNode[] = []): UiNode {
  const w = win();
  const id = w.nextId++;
  const fixed: Record<string, unknown> = {};
  const reactive: [string, () => unknown][] = [];
  const handlers: [string, Handler][] = [];
  // Which of the app's functions made the node, and where the call is in the
  // bundle, for the layout inspector (and saving its edits to the source).
  const made = origin();
  const debug = props.debug === undefined ? made.name : props.debug;
  if (typeof debug === "string" && debug !== "") fixed.debug = debug;
  if (made.at !== undefined) fixed.debug_src = made.at;
  for (const [k, v] of Object.entries(props)) {
    if (v === undefined || k === "debug") continue;
    if (k in HANDLERS) {
      if (typeof v === "function") {
        const h = v as Handler;
        const wrapped: Handler = k in FIELD ? (value) => h((value as Record<string, unknown> | null)?.[FIELD[k]]) : k === "onDragDrop" ? (value) => droppedOn(value, h) : k === "onClick" ? (value) => h(clickEvent(value)) : k === "onTrack" ? (value) => h({ ...(value as object), ...pointerModifiers(value) }) : h;
        handlers.push([HANDLERS[k], wrapped]);
      }
      continue;
    }
    const name = RENAMED[k] ?? k;
    if (typeof v === "function") reactive.push([name, v as () => unknown]);
    else fixed[name] = v;
  }
  w.send({ op: "create", id, type: kind, props: fixed });
  // What the reactive ones are to begin with goes in one `set`, and not in the
  // `create`: setting some props (a field's value, a list's selection) does more.
  const first: Record<string, unknown> = {};
  let making = true;
  for (const [k, fn] of reactive) {
    // Only send a value that differs from the last one sent.
    let last: unknown = undefined;
    let sent = false;
    effect(() => {
      const value = fn();
      const seen = typeof value === "object" && value !== null ? JSON.stringify(value) : value;
      if (sent && Object.is(seen, last)) return;
      last = seen;
      sent = true;
      if (making) first[k] = value;
      else w.send({ op: "set", id, props: { [k]: value } });
    });
  }
  making = false;
  if (Object.keys(first).length > 0) w.send({ op: "set", id, props: first });
  for (const [event, handler] of handlers) w.on(id, event, handler);
  // Clicks and selections are only reported to apps that listen; the rest always are.
  const listened = handlers.map(([event]) => event).filter((e) => LISTENED.has(e));
  if (listened.length > 0) w.send({ op: "listen", id, events: listened });
  if (handlers.length > 0) onCleanup(() => w.handlers.delete(id));
  children.forEach((child, index) => w.send({ op: "insert", parent: id, child: child.id, index }));
  return { id };
}

/** Where on a node something happened: see `onSecondaryClick`. */
export interface ClickPlace {
  /** Where, from the node's left. */
  x: number;
  /** Where, from its top. */
  y: number;
  /** The node's width. */
  w: number;
  /** Its height. */
  h: number;
}

/** Where a node is being pressed: see `onTrack`. The modifiers may change while
 * it's held, and it hears a `move` as they do. */
export interface TrackEvent extends PointerModifiers {
  /** Just pressed, dragged since, let go, or taken back with Escape (put back
   * what the drag changed). */
  phase: "start" | "move" | "end" | "cancel";
  /** Where, from the node's left. Dragged off the node, it's past its edges. */
  x: number;
  /** Where, from its top. */
  y: number;
  /** The node's width. */
  w: number;
  /** Its height. */
  h: number;
}

/** A state a style sheet can ask for (`button:hover`). */
export type WidgetState = "hover" | "active" | "focus" | "disabled" | "checked" | "selected" | "odd";

/** Layout props every node takes. */
export interface Common {
  /** Position in the parent, for a node not placed by a stack, grid or split. */
  x?: Prop<number>;
  /** Its place from the parent's top, as `x` is from its left. */
  y?: Prop<number>;
  /** Its width: pixels, a percentage of the parent's (`"50%"`), or `"fill"` for the room left. Left out, what its content needs. */
  w?: Prop<Size>;
  /** Its height, as `w`. */
  h?: Prop<Size>;
  /** Its share of the room its stack has left over (`1` takes it all, or splits it with the other growers). */
  grow?: Prop<number>;
  /** The narrowest it may be laid out. */
  min_w?: Prop<number>;
  /** The shortest it may be laid out. */
  min_h?: Prop<number>;
  /** The widest it may be laid out. */
  max_w?: Prop<number>;
  /** The tallest it may be laid out. */
  max_h?: Prop<number>;
  /** Leave it out: not drawn, and taking no room. */
  hidden?: Prop<boolean>;
  /** Style classes, separated by spaces, for the app's style sheet (`.primary`). */
  class?: Prop<string>;
  /**
   * Draw it as if it were in this state, to show what a style sheet gives it
   * there. Only its style changes: it isn't hovered, pressed or focused, has no
   * focus ring, and works as ever. A check mark is `checked`'s to draw.
   */
  force_state?: Prop<WidgetState | null>;
  /**
   * A style sheet for this node and everything in it, over the window's: its
   * rules win where both match, and colours and fonts start again from its `:root`,
   * as at the top of a window. Null takes it away. Mistakes are left out and logged,
   * as for `openWindow`'s `style`. At most 64 nodes of a window may have one; for
   * the look of one node, a class in the window's sheet does.
   */
  style?: Prop<string | null>;
  /**
   * Props the compositor moves to their new value instead of jumping, with how long
   * in milliseconds and, optionally, an easing: `{ x: 200, color: [150, "ease-in-out"] }`.
   * `x` and `y` (for nodes placed by them, not by a stack), the colour props, and a
   * group's transform props (`rotate`, `scale`, ...).
   */
  transition?: Prop<Partial<Record<"x" | "y" | "color" | "text_color" | "border_color" | "gradient" | "border_gradient" | TransformProp, Transition>>>;
  /**
   * What a secondary click on the node offers (the right button, a two-finger
   * click, Control-click on a Mac): a menu of these at the pointer. On a
   * selectable list the click first selects the row under it, unless it's
   * selected already, so act on the selection in `onContextMenu`. An item that's
   * an action (`{ action: "delete" }`) runs the window's action of that name.
   */
  contextMenu?: Prop<readonly MenuItem[]>;
  /** A label in `contextMenu` was chosen. */
  onContextMenu?: (item: string) => void;
  /**
   * A key the focused widget didn't use: heard by the nearest node with `onKey`
   * that is the focused node or holds it, or with nothing focused, the window's
   * first. Text fields (but for Escape), lists and pressed buttons keep the
   * keys they use, Tab moves the focus, and an open dialog keeps keys from
   * what's behind it.
   */
  onKey?: (e: KeyEvent) => void;
  /**
   * Command-C (Ctrl+C off a Mac) where the focus isn't text: heard by the
   * nearest node with `onCopy` that is the focused node or holds it, or with
   * nothing focused, the window's first, as for `onKey`. Put the selection on
   * the clipboard with `setClipboard`. Text fields, text areas and terminals
   * copy their own text.
   */
  onCopy?: (e: CopyEvent) => void;
  /** Command-X (Ctrl+X), heard as `onCopy` is: copy the selection, then remove it. */
  onCut?: (e: CopyEvent) => void;
  /**
   * Command-V (Ctrl+V), heard as `onCopy` is, with what's on the clipboard.
   * The app needs no `clipboard` capability for this: the user pasted.
   */
  onPaste?: (e: PasteEvent) => void;
  /**
   * The pointer pressed the node and, until it's let go, where it goes: to make
   * a control of your own that's dragged, such as a dial. The node holds the
   * pointer meanwhile, off its edges too. A node over it that takes clicks keeps
   * its own presses, as does a field to type in; other widgets in it don't get theirs. Dragging needs a
   * pointer, so take the arrow keys too (`onKey` with `focusable`: pressing the
   * node focuses it), or offer a field for the same value.
   */
  onTrack?: (e: TrackEvent) => void;
  /**
   * A secondary click on the node (the right button, a two-finger click,
   * Control-click on a Mac), and where: for a quick second thing a click can do,
   * such as putting a flag on a game's board. A node with a `contextMenu` opens
   * that instead, and most apps want one: it says what it offers. Offer the same
   * from the keyboard.
   */
  onSecondaryClick?: (e: ClickPlace) => void;
  /**
   * The pointer came onto the node (true) or left it (false). Of nodes over each
   * other that listen, only the topmost hears. For a widget's own look, a
   * style sheet's `:hover` does, without asking the app.
   */
  onHover?: (over: boolean) => void;
  /** With `onKey`: whether Tab stops at the node, so the keyboard can get back to it. */
  focusable?: Prop<boolean>;
  /**
   * With `onKey`: Tab and Shift-Tab come to it as keys (`"Tab"`) while it, or a text
   * field in it, has the focus, for a grid whose cells they go between. The keymap's
   * other keys for the next control (Ctrl-Tab at first) still leave it.
   */
  tabKey?: Prop<boolean>;
  /**
   * Lets a node that hears clicks (`onClick`) be dragged: pressed and moved, it
   * takes the nodes of its `group` of the same `rank` or higher with it (a card
   * and the cards on it). The compositor moves them under the pointer; Escape
   * puts them back. Null, or left out, for a node that can't be dragged now.
   */
  drag?: Prop<DragKey | null>;
  /**
   * On a canvas with `edit`: this node, with what's in it, is an object the user
   * can select and change, known to `selected` and `onEdit` by this name, its
   * own on the canvas. A `group` with a `w` and `h` moves, scales and turns; any
   * other node moves and is resized.
   */
  object?: Prop<string | null>;
  /** What dropping dragged nodes on this node (or inside it) drops them on. */
  dropTarget?: Prop<string>;
  /**
   * The dragged nodes were let go: on the `dropTarget` named, or null if none.
   * Set their new `x` and `y` to move them; nodes left as they were slide back.
   */
  onDragDrop?: (target: string | null) => void;
  /**
   * The name the layout inspector shows for the node. Left out, it's the app's
   * function that made the node, the nearest named one (`const threadRow = (i) =>
   * hstack(...)` names its nodes `threadRow`); `false` gives it none.
   */
  debug?: string | false;
}

/** A transition's duration in milliseconds, or that and an easing. */
export type Transition = number | [number, "linear" | "ease-in" | "ease-out" | "ease-in-out"];

/** A distance: a number of pixels, or a string with its unit, `"8px"` or
 * `"0.5rem"` (a rem is 16px, as in style sheets). */
export type Length = number | `${number}px` | `${number}rem`;

export interface StackProps extends Common {
  /** Room between children: pixels, or a string such as `"0.5rem"`. */
  gap?: Prop<Length>;
  /** One length, `[vertical, horizontal]`, or `[top, right, bottom, left]`,
   * each pixels or a string such as `"0.5rem"`. */
  padding?: Prop<Length | Length[]>;
  /** Where children sit across the stack (left to right in a column): `stretch` fills it. */
  align?: Prop<"start" | "center" | "end" | "stretch">;
  /** Where children sit along the stack when they don't fill it: `between` spreads them out to the ends. */
  justify?: Prop<"start" | "center" | "end" | "between" | "around">;
  /** Put children that don't fit on further lines, as CSS `flex-wrap: wrap`
   * does (`hstack`, `vstack` and `toolbar`). The lines go where `align` puts
   * children, so a stack that fits on one line looks the same either way. */
  wrap?: Prop<boolean>;
  /** The pointer clicked it (a row of text that opens something). With
   * `focusable: true` too it's one control, as a button is: a Tab stop with a
   * focus ring that Enter and Space press (see `pressable`). Without, it takes
   * no keyboard focus, so offer the same action another way. */
  onClick?: () => void;
}

export interface PressableProps extends StackProps {
  /** It was clicked, or pressed with Enter or Space while it had the focus. */
  onClick: () => void;
  /** Its name, said for it as a button's label is (`"Wednesday, December 2, 3
   * events"`): what its children show may not say what pressing it does. */
  label: Prop<string>;
  /** Its children in a row, not a column. */
  row?: boolean;
}

/**
 * A stack that's one control, with a button's semantics: a whole card, tile or
 * calendar day to click. It's a Tab stop with a focus ring, Enter and Space
 * press it, and other keys go on to a key listener above it (a grid's
 * arrows). Buttons and other controls in it keep their own clicks. Style
 * sheets theme it with `.pressable` (`:hover`, `:pressed`, `:focus`).
 */
export function pressable(props: PressableProps, ...children: UiNode[]): UiNode {
  const { row, ...rest } = props;
  const stack = { ...rest, focusable: true, class: withClass("pressable", rest.class) };
  return row ? hstack(stack, ...children) : vstack(stack, ...children);
}

/** Children in a column. */
export function vstack(props: StackProps, ...children: UiNode[]): UiNode {
  return node("vstack", { ...props }, children);
}

/** Children in a row. */
export function hstack(props: StackProps, ...children: UiNode[]): UiNode {
  return node("hstack", { ...props }, children);
}

/** A row of controls on a bar. */
export function toolbar(props: StackProps, ...children: UiNode[]): UiNode {
  return node("toolbar", { ...props }, children);
}

/**
 * Children in `columns` equal columns, filling row by row. The columns share
 * the grid's width whatever is in them: a child wider than its column is cut
 * to fit (a button's label, or a label with `truncate`, ends in "…").
 */
export function grid(
  props: StackProps & {
    /** How many columns. */
    columns: Prop<number>;
  },
  ...children: UiNode[]
): UiNode {
  return node("grid", { ...props }, children);
}

/** The private hook by which a control learns the node it was given to. */
const ATTACH = Symbol("attach");

export interface ScrollProps extends StackProps {
  /** Scrolls it from the app: see {@link scrollControl}. */
  control?: ScrollControl;
  /**
   * A name for what it shows now, for a view that shows one thing after
   * another (a browser's pages). When it changes, the view remembers how far
   * the old one was scrolled, and goes to where the new one was left, or to
   * its top if it hasn't shown it. Change it together with the content, from
   * the same signal, so the place isn't cut to the old content's length.
   */
  place?: Prop<string>;
  /**
   * Less than a view's height is left above what shows: the time to add what
   * comes before it (a conversation's older messages), after `control`'s
   * `holdPlace`. Called as the view gets there, and again while it's still
   * there each time its content's length changes, so do nothing when there's no
   * more to add, or it's on its way. It isn't called while everything fits the
   * view, so start with enough to fill it.
   */
  onNearTop?: () => void;
}

/** A column that scrolls (wheel, or drag with momentum) when its content is taller. */
export function scroll(props: ScrollProps, ...children: UiNode[]): UiNode {
  const { control, ...rest } = props;
  const n = node("scroll", { ...rest, near_top: rest.onNearTop ? true : undefined }, children);
  if (control instanceof ScrollCtl) control[ATTACH](win(), n.id);
  return n;
}

/**
 * Scrolls the scroll view it's given to as `control`:
 * `const day = scrollControl(); scroll({ control: day }, ...); ... day.scrollTo(480)`.
 * Each call is sent, even when it repeats the last one; one made before the
 * view exists is sent once it does.
 */
export interface ScrollControl {
  /** Scroll so that the point `y` pixels down its content is at the top, or as
   * near as the content's length allows. It's done once the view is laid out,
   * so a view just made or just shown scrolls to it too. */
  scrollTo(y: number): void;
  /** Keep what shows where it is while content is added above it: call it just
   * before the change that adds it. It holds for that change only. */
  holdPlace(): void;
}

class ScrollCtl implements ScrollControl {
  private target: { w: Win; id: number } | null = null;
  private early: number | null = null;
  scrollTo(y: number) {
    if (!Number.isFinite(y)) return;
    if (this.target) this.target.w.send({ op: "set", id: this.target.id, props: { scroll_to_y: Math.max(0, y) } });
    else this.early = y;
  }
  holdPlace() {
    this.target?.w.send({ op: "set", id: this.target.id, props: { scroll_hold: true } });
  }
  [ATTACH](w: Win, id: number) {
    this.target = { w, id };
    if (this.early !== null) this.scrollTo(this.early);
    this.early = null;
  }
}

export function scrollControl(): ScrollControl {
  return new ScrollCtl();
}

export interface SplitProps extends Common {
  /** The first pane's share of the space, 0 to 1 (default 0.5). */
  ratio?: Prop<number>;
  /** Panes above and below each other rather than side by side. */
  vertical?: Prop<boolean>;
  /** The user dragged the divider. */
  onChange?: (ratio: number) => void;
}

/** Two panes with a divider the user can drag. */
export function split(props: SplitProps, first: UiNode, second: UiNode): UiNode {
  return node("split", { ...props }, [first, second]);
}

export interface DialogProps extends StackProps {
  /** Escape was pressed. */
  onCancel?: () => void;
  /** What can be asked for while it's open, as `openWindow`'s `actions`: the
   * window's own wait until it closes. */
  actions?: Prop<readonly AppAction[]>;
}

/** A panel over its window, which takes all of the window's input while shown. */
export function dialog(props: DialogProps, ...children: UiNode[]): UiNode {
  const { actions, ...rest } = props;
  const made = node("dialog", rest, children);
  if (actions !== undefined) declare(win(), made.id, actions);
  return made;
}

/** A run of rich text: its text, and whatever of the label's style it changes. */
export interface TextRun {
  text: string;
  /** A font family by name, such as "Space Grotesk", or "monospace". */
  font?: string;
  size?: number;
  /** "bold", "normal", or a weight from 100 to 900. */
  weight?: "normal" | "bold" | number;
  italic?: boolean;
  /** A colour as CSS writes it or a theme token (`$accent`). */
  color?: string;
}

export interface LabelProps extends Common {
  /** Its text; or give `runs`. */
  text?: Prop<string>;
  /**
   * Rich text: runs of their own font, size, weight, slant and colour, read
   * end to end as one text that wraps together. Each row is as tall as its
   * largest run. Used in place of `text`.
   */
  runs?: Prop<readonly TextRun[]>;
  /** The font size in pixels (14 unless the style sheet says otherwise). */
  size?: Prop<number>;
  /** A colour as CSS writes it (`#rrggbb`, `rgb()`, `tomato`, ...) or a theme token (`$muted`, `$accent`, ...). */
  color?: Prop<string>;
  /** `bold`, or `normal`. */
  weight?: Prop<"normal" | "bold">;
  /** Where each line sits in the label's width. */
  align?: Prop<"left" | "center" | "right">;
  /** One line, ending in "…" where it doesn't fit (a table's cells). */
  truncate?: Prop<boolean>;
  /** Its text can be selected with the pointer (a double click takes a word, a
   * triple click a line) and copied with Command-C. Not with `truncate`. */
  selectable?: Prop<boolean>;
  /** Outlined text: a line round each glyph in this colour, drawn over it
   * (with `color: "transparent"`, the outline alone). */
  stroke?: Prop<string>;
  /** The outline's width in px (default 1). */
  stroke_width?: Prop<number>;
  /** How its corners are drawn: `miter` (the default), `round` or `bevel`. */
  stroke_join?: Prop<"miter" | "round" | "bevel">;
  /** Bands round the glyphs, behind them, innermost first: each `width` px
   * past the one inside it (an old movie poster's title). */
  outlines?: Prop<readonly Outline[]>;
  /** A copy of the glyphs and their outlines under them, moved and blurred: a
   * drop shadow, or with no offset, a glow. */
  shadow?: Prop<Shadow | undefined>;
}

/** One band round a label's glyphs or a path, `width` past the one inside it
 * (px for a label, path units for a path). */
export interface Outline {
  width: number;
  /** `#rrggbb`, `#rrggbbaa` or a theme variable. */
  color: string;
}

/** A shadow under a label or path (px for a label, path units for a path). */
export interface Shadow {
  /** How far it's moved: right and down. */
  dx?: number;
  dy?: number;
  /** How far its edge fades, each way; 0 (the default) is hard. */
  blur?: number;
  /** How much bigger than the shape it is, all round, before it's blurred. */
  spread?: number;
  /** Its colour (default `#00000080`). */
  color?: string;
}

export function label(props: LabelProps): UiNode {
  return node("label", { ...props });
}

/**
 * A Lucide icon's name, as on lucide.dev: `"play"`, `"skip-forward"`,
 * `"list-music"`. An unknown name draws nothing. `"$disclosure-icon"` and
 * `"$disclosure-icon-open"` are the icons the style sheet chooses for what opens
 * a row or a section, and for what closes it.
 */
export type IconName = string;

export interface ButtonProps extends Common {
  /** The text. A button with an `icon` may leave it out to be just the icon. */
  label?: Prop<string>;
  /** An icon drawn before the label. */
  icon?: Prop<IconName>;
  /** It was clicked, or pressed with Space or Return while it had the focus;
   * `mod` says a click had Mod held. */
  onClick?: (e: ClickEvent) => void;
  /** The font size of its label, in pixels. */
  size?: Prop<number>;
  /** Its background, as CSS writes a colour or a theme token: better a class in the style sheet. */
  color?: Prop<string>;
  /** Its label's colour, as `color`. */
  text_color?: Prop<string>;
}

export function button(props: ButtonProps): UiNode {
  return node("button", { ...props });
}

export interface CheckProps extends Common {
  /** The text beside it, which can be clicked too. */
  label?: Prop<string>;
  /** Whether it's on. Setting it replaces what the user chose. */
  checked?: Prop<boolean>;
  /** The user turned it on or off. */
  onChange?: (checked: boolean) => void;
}

export function checkbox(props: CheckProps): UiNode {
  return node("checkbox", { ...props });
}

export function toggle(props: CheckProps): UiNode {
  return node("toggle", { ...props });
}

export interface SliderProps extends Common {
  /** Where the thumb is, from `min` to `max`. */
  value?: Prop<number>;
  /** The value at the left end (0 unless given). */
  min?: Prop<number>;
  /** The value at the right end (100 unless given). */
  max?: Prop<number>;
  /** What the value moves in (1 unless given). */
  step?: Prop<number>;
  /** The user moved it: called as it's dragged. */
  onChange?: (value: number) => void;
}

export function slider(props: SliderProps): UiNode {
  return node("slider", { ...props });
}

/**
 * Buttons joined in a row (a segmented control): one outline round them all,
 * drawn by the group, with a 1px divider between each two. Style sheets theme
 * it: `.segmented` for the group (its border and corners), `.segment` for every
 * button (`.segment-first`, `.segment-last` and `.segment-only` for the ends'
 * corners), and `.segment-divider` for the lines between.
 */
export function buttonGroup(props: StackProps, ...buttons: ButtonProps[]): UiNode {
  const end = (i: number) =>
    buttons.length === 1 ? "segment-only" : i === 0 ? "segment-first" : i === buttons.length - 1 ? "segment-last" : "";
  const children = buttons.flatMap((b, i) => {
    const item = button({ ...b, class: withClass(`segment ${end(i)}`.trim(), b.class) });
    return i === 0 ? [item] : [rect({ w: 1, class: "segment-divider" }), item];
  });
  // The outer stack takes the group's place (so it isn't stretched across a
  // column); the inner one draws the outline, the buttons 1px inside it.
  const { class: own, ...place } = props;
  return hstack(place, hstack({ align: "stretch", gap: 0, padding: 1, class: withClass("segmented", own) }, ...children));
}

/** How big a {@link disclosure} button is, square. */
export const DISCLOSURE = 18;

/** The button that opens and closes something, a `treeTable`'s row or a
 * {@link details}: a chevron, pointing down while it's open. Style sheets theme
 * both as `.disclosure`, and choose the icons: `--disclosure-icon` and
 * `--disclosure-icon-open`. */
export function disclosure(props: Common & { open: () => boolean; onClick: () => void }): UiNode {
  const { open, class: own, ...rest } = props;
  return button({
    icon: () => (open() ? "$disclosure-icon-open" : "$disclosure-icon"),
    size: 12,
    w: DISCLOSURE,
    h: DISCLOSURE,
    ...rest,
    class: withClass("disclosure", own),
  });
}

export interface DetailsProps extends Common {
  /** What's always shown, beside the chevron: text, or a node of your own. */
  summary: Prop<string> | UiNode;
  /** Whether the body shows (closed unless given). The user's clicks change it
   * too; a signal that changes sets it again. */
  open?: Prop<boolean>;
  /**
   * Those of a window with the same name have at most one open: opening one
   * closes the others, and of several already open the first stays. It may
   * follow a signal; undefined for no group.
   */
  name?: Prop<string | undefined>;
  /** It was opened or closed, by the user or by another of its name opening. */
  onToggle?: (open: boolean) => void;
  /** Room between the body's nodes, as a stack's `gap`. */
  gap?: Prop<Length>;
  /** Room round the body, as a stack's `padding`. */
  padding?: Prop<Length | Length[]>;
}

/** A {@link details} as the others of its window see it. */
interface Member {
  name(): string | undefined;
  open(): boolean;
  close(): void;
}

/**
 * A section that opens and closes, as HTML's `<details>` and `<summary>`: a
 * click anywhere on the summary's row does it, and so does its chevron from the
 * keyboard. The body's nodes are there while it's closed too, only hidden; for
 * one that costs a lot, make them in an `each` that's empty until it's open.
 */
export function details(props: DetailsProps, ...body: UiNode[]): UiNode {
  const { summary, open = false, name, onToggle, gap, padding, ...place } = props;
  const group = win().details;
  const [isOpen, setIsOpen] = signal(false);
  const turn = (to: boolean) => {
    if (untrack(isOpen) === to) return;
    setIsOpen(to);
    onToggle?.(to);
  };
  const named = () => (typeof name === "function" ? name() : name);
  const self: Member = { name: named, open: isOpen, close: () => turn(false) };
  group.add(self);
  onCleanup(() => group.delete(self));
  const others = () => {
    const n = named();
    return n === undefined ? [] : [...group].filter((d) => d !== self && d.name() === n && d.open());
  };
  const toggle = () => {
    const to = !untrack(isOpen);
    if (to) for (const d of untrack(others)) d.close();
    turn(to);
  };
  // Follow `open`, quietly: the app knows what it set.
  effect(() => {
    const to = typeof open === "function" ? open() : open;
    untrack(() => {
      if (to && !isOpen()) for (const d of others()) d.close();
      setIsOpen(to);
    });
  });
  // Named alike only now: the first one open stays.
  effect(() => {
    if (named() === undefined) return;
    untrack(() => {
      const order = [...group];
      if (isOpen() && others().some((d) => order.indexOf(d) < order.indexOf(self))) turn(false);
    });
  });
  const title =
    typeof summary === "object" ? summary : label({ text: summary, weight: "bold", grow: 1, truncate: true });
  return vstack(
    { gap: 0, ...place },
    hstack({ align: "center", gap: 4, onClick: toggle }, disclosure({ open: isOpen, onClick: toggle }), title),
    vstack({ gap, padding, hidden: () => !isOpen() }, ...body),
  );
}

/** `base` and then a node's own classes, if it has any, kept reactive if they are. */
function withClass(base: string, own: Prop<string> | undefined): Prop<string> {
  const join = (c: string) => (c === "" ? base : `${base} ${c}`);
  if (own === undefined) return base;
  return typeof own === "function" ? () => join(own()) : join(own);
}

export interface ProgressProps extends Common {
  /**
   * How much is done, from 0 to 1. Leave it out, or set it to null, while
   * there's no telling: the bar shows a soft stripe instead.
   */
  value?: Prop<number | null>;
}

/**
 * A progress bar, drawn by the compositor. Style sheets theme it: `progress`
 * for the track (`background`, `border-radius`, and `height` for its thickness)
 * and `.progress-fill` for the part done. For a request's progress, with its
 * text, see `progressBar`.
 */
export function progress(props: ProgressProps): UiNode {
  return node("progress", { ...props });
}

export interface SelectProps extends Common {
  /** The choices, as their labels. */
  options: Prop<string[]>;
  /** An icon before the chosen option. */
  icon?: Prop<IconName>;
  /** The option chosen. Setting it replaces the user's choice. */
  value?: Prop<string>;
  /** The user chose an option. */
  onChange?: (value: string) => void;
}

/** A button that opens a menu of `options`. */
export function select(props: SelectProps): UiNode {
  return node("select", { ...props });
}

export interface MenuProps extends Common {
  /** The button's text. A menu with an `icon` may leave it out (a ⋯ menu). */
  label?: Prop<string>;
  /** An icon on the button. */
  icon?: Prop<IconName>;
  /** The actions, as their labels. */
  options: Prop<string[]>;
  /** Called with the option chosen. */
  onChoose?: (option: string) => void;
}

/** A button labelled `label` that opens a menu of actions (`options`). Unlike
 * a select it keeps no value: each choice is an action, sent to `onChoose`. */
export function menu(props: MenuProps): UiNode {
  return node("menu", { ...props });
}

export interface TextProps extends Common {
  /** The text. Setting it replaces what the user typed. */
  value?: Prop<string>;
  /** Shown, faded, while it's empty. */
  placeholder?: Prop<string>;
  /** Edit a text field of a document directly: typing goes straight to the
   * database (it's collaborative text there), with no round trip to the app.
   * The field follows the document, so changes made elsewhere show too. */
  bind?: { doc: string; path: string };
  /** The font size in pixels. */
  size?: Prop<number>;
  /** The text changed: each edit, with the whole text. */
  onChange?: (value: string) => void;
  /** Where the caret and selection are, `[anchor, caret]` (equal when nothing is
   * selected), each time they move. Positions count characters (code points, as
   * `Array.from(text)` does), as db's text does. */
  onSelect?: (selection: [number, number]) => void;
  /** Moves this widget's selection and focus from code (see `textControl`). */
  control?: TextControl;
}

/**
 * Selects text in, and focuses, the text widget it's given to as `control`:
 * `const find = textControl(); textArea({ control: find }); ... find.select(4, 9)`.
 * Each call is sent, even when it repeats the last one.
 */
export interface TextControl {
  /** Select from `anchor` to `caret` (characters, as in `onSelect`), scrolled into view. */
  select(anchor: number, caret?: number): void;
  /** Take the keyboard focus (only within the frontmost window). */
  focus(): void;
  /** Take the focus with all the text selected, so typing replaces it. */
  focusAll(): void;
  /** For a bound widget: change sets the app made to its document (`db.splice`
   * and the like), undone together by Command-Z after the widget's own edits. */
  addUndo(changeSets: number[]): void;
}

/** Past the end of any text: the compositor stops a selection at the end. */
const ALL_TEXT = 0x7fffffff;

class Control implements TextControl {
  private target: { w: Win; id: number } | null = null;
  select(anchor: number, caret = anchor) {
    this.send({ selection: [anchor, caret] });
  }
  focus() {
    this.send({ focus: true });
  }
  focusAll() {
    this.focus();
    this.select(0, ALL_TEXT);
  }
  reveal(x: number, y: number, w: number, h: number) {
    this.send({ reveal: [x, y, w, h] });
  }
  addUndo(changeSets: number[]) {
    if (changeSets.length > 0) this.send({ undo_group: changeSets });
  }
  [ATTACH](w: Win, id: number) {
    this.target = { w, id };
  }
  protected send(props: Record<string, unknown>) {
    if (this.target) this.target.w.send({ op: "set", id: this.target.id, props });
  }
}

export function textControl(): TextControl {
  return new Control();
}

/** Focuses and scrolls, from code, the {@link canvas} it's given to as `control`. */
export interface CanvasControl {
  /** Take the keyboard focus (only within the frontmost window). */
  focus(): void;
  /** Scroll as little as shows this part of its document, and those linked to it along
   * with it. Of a part larger than the canvas, its start is shown. */
  reveal(x: number, y: number, w: number, h: number): void;
}

export function canvasControl(): CanvasControl {
  return new Control();
}

/**
 * The standard Find action, for a window with a search field: its keys (Command-F
 * at first) put the keyboard in `field`, with what's there selected to type over.
 * `label` says what it finds ("Find Contact"). `show` is called first, to bring a
 * field that's hidden on screen.
 *
 * `actions: () => [findAction(search, "Find Contact")], menu: [{ action: "find" }]`
 */
export function findAction(field: TextControl, label: string, more: { enabled?: boolean; show?: () => void } = {}): AppAction & { run: () => void } {
  return {
    id: "find",
    label,
    enabled: more.enabled ?? true,
    run: () => {
      more.show?.();
      field.focusAll();
    },
  };
}

function textNode(kind: "text_field" | "text_area", props: TextProps): UiNode {
  const { control, ...rest } = props;
  const n = node(kind, { ...rest });
  if (control instanceof Control) control[ATTACH](win(), n.id);
  return n;
}

/** A number field's range, and how much each step changes it by (1 unless given). */
export interface ScrubRange {
  step?: number;
  min?: number;
  max?: number;
}

/**
 * One line of text. `secret` shows bullets instead (a password), with a button in
 * the field that shows what was typed, and keeps it off the clipboard; `onChange` still hears the text.
 */
export function textField(
  props: TextProps & {
    /** Return was pressed, with the text. */
    onSubmit?: (value: string) => void;
    /**
     * Show bullets instead of the text (a password), and keep it off the clipboard.
     * A button in the field shows the text, and hides it again.
     */
    secret?: boolean;
    /**
     * It searches or filters: Escape clears it (`onChange` hears `""`), before it
     * closes the dialog or floating window the field is in.
     */
    search?: boolean;
    /**
     * Its text is a number, with or without a unit (`12`, `1.5rem`), to change
     * by dragging across it: a step every few pixels, kept within this range.
     * Up and Down step it too while it has the focus (with Shift, ten at a
     * time), and a click edits it as text. Null, or text that isn't a number,
     * makes it a field like any other.
     */
    scrub?: Prop<ScrubRange | null>;
    /** It was dragged or stepped, with the text as it is now: each step, as it's made. */
    onScrub?: (value: string) => void;
  },
): UiNode {
  return textNode("text_field", props);
}

/** The syntaxes a text area can be styled in as it's typed. */
export type Syntax = "markdown" | "rust" | "javascript" | "typescript" | "python" | "json" | "shell" | "css" | "c" | "go";

export interface TextAreaProps extends TextProps {
  /**
   * Style the text as it's typed: Markdown (headings, emphasis, code, links,
   * quotes, lists, and fenced code in its language), or code in a language.
   * The compositor does it, so it keeps up with typing. `null`: plain text.
   */
  syntax?: Prop<Syntax | null>;
  /**
   * Stretches of the text to mark as mistakes, each `[from, to]` in characters
   * (code points, as `onSelect` counts them): tinted and underlined in the
   * theme's `--danger`. A checker sets them as the text changes; `[]` clears.
   */
  marks?: Prop<readonly (readonly [number, number])[]>;
  /**
   * Stretches of the text to point out, as `marks` gives them, tinted in the
   * theme's `--accent`: what something outside the text just changed, say.
   * (A selection shows only while the area has the focus.) `[]` clears.
   */
  highlight?: Prop<readonly (readonly [number, number])[]>;
  /**
   * Number the lines, in a gutter left of the text: each line once, however
   * many rows it wraps onto, the caret's brighter, and a faint band across the
   * caret's row while it has the focus. For code.
   */
  lineNumbers?: Prop<boolean>;
  /**
   * Type indents, for code: what Tab types, a level of indent (`"\t"`, or
   * spaces such as `"    "`; `true` is a tab). Tab and Shift-Tab indent and
   * outdent the selected lines, Enter keeps the line's indent (a level more
   * after `{`, `(`, `[`, or a colon in Python), and Backspace in an indent of
   * spaces goes back a level. The focus then moves on with the keymap's other
   * keys for `next-control` (Sys-Tab). Unset, Tab moves the focus.
   */
  tabs?: Prop<string | boolean>;
  /**
   * A paste with styled text (its `html`, copied from a page, say) goes to
   * `onPaste` here, rather than its plain text into the area: for an app that
   * keeps styles in its text, as the Editor does in Markdown. Text alone still
   * pastes as usual.
   */
  pasteHtml?: Prop<boolean>;
  /**
   * Complete emoji names: a colon and a letter (`:ta`) open a list of the emoji
   * whose names match, which Return, Tab or a click puts in the text. A whole name
   * and a colon (`:tada:`) becomes its emoji at once. For prose, not code.
   */
  emoji?: Prop<boolean>;
  /**
   * Only show the text: it can be selected, copied and scrolled, but typing,
   * pasting and cutting do nothing. The app still sets `value`.
   */
  readOnly?: Prop<boolean>;
}

/** Several lines of editable text. */
export function textArea(props: TextAreaProps): UiNode {
  return textNode("text_area", props);
}

/** How some text of a {@link richText} looks. What it leaves out is as the area's
 * style has it. It may hold keys of the app's own, which come back in `onEdit`. */
export interface TextLook {
  /** A font family, such as `"Liberation Serif"`. */
  readonly font?: string;
  /** Its size in px at zoom 1, 8 to 100. */
  readonly size?: number;
  readonly weight?: "normal" | "bold" | number;
  readonly italic?: boolean;
  readonly underline?: boolean;
  readonly strike?: boolean;
  /** The text's colour, `#rrggbb` or `#rrggbbaa`: a document's own, whatever the theme. */
  readonly color?: string;
  /** The colour behind it, likewise. */
  readonly highlight?: string;
  /** The web or mail address it goes to. It's drawn no differently: say how with the rest. A PDF
   * has it to click, and `onLink` hears of a click on it with Command held. */
  readonly link?: string;
  readonly [key: string]: unknown;
}

/** A paragraph of a {@link richText}: text in runs, each with its look, or a picture. */
export interface RichParagraph {
  readonly runs?: readonly (TextLook & { readonly text: string })[];
  /** What's typed looks like while there's no text to go by. */
  readonly end?: TextLook;
  readonly align?: "left" | "center" | "right" | "justify";
  /** Px in from the left. */
  readonly indent?: number;
  /** Px of space over it, but at the top of a page. */
  readonly before?: number;
  /** Px of space under it. */
  readonly after?: number;
  /** The height of its lines, over what its text needs (1). */
  readonly line?: number;
  /** A list's bullet or number, drawn left of its text. */
  readonly marker?: string;
  /** Keep it on the page of what follows it, as a heading is. */
  readonly keep?: boolean;
  /** Start a page with it. */
  readonly break?: boolean;
  /** Start a page with it, and from there on have pages like this. */
  readonly section?: RichSheet;
  /** A picture in place of text (its text is then the one character U+FFFC). */
  readonly picture?: { readonly blob: string; readonly w: number; readonly h: number };
  /** What a {@link pinned} thing knows it by, to go where it goes. */
  readonly name?: string;
  /** The cell of a table it's in: see {@link RichTable}. */
  readonly cell?: RichCell;
}

/** Which cell of a table a paragraph is in, by ids. A cell's paragraphs come one after the
 * other, and so do a row's, its cells in the order of the columns. Every cell has at least
 * one paragraph. It can't have a `break` or a `section`. */
export interface RichCell {
  readonly table: string;
  readonly row: string;
  readonly column: string;
}

/** How a table in a {@link richText} looks. Its rows and what's in them are paragraphs, each
 * with a `cell`. */
export interface RichTable {
  /** From the left; `w` is each one's share of the text's width (1). */
  readonly columns: readonly { readonly id: string; readonly w?: number }[];
  /** Its first row is a heading: shaded, and again at the top of each page it goes on to. */
  readonly head?: boolean;
  /** Whether there are lines round its cells (true). */
  readonly lines?: boolean;
}

/** An edit the user made to a {@link richText}: at character `at`, `remove` of them
 * went and `insert` came, looking like `look`. `rev` numbers it, and `seen` is how many of
 * the app's changes had been made by then: it's in the text as it was after those. */
export interface RichEdit {
  readonly at: number;
  readonly remove: number;
  readonly insert: string;
  readonly rev: number;
  readonly seen: number;
  readonly look: TextLook;
  /** More of the same edit comes after this one: over cells of a table, it's one in each. */
  readonly more?: boolean;
}

/** The app's change to a {@link richText}: paragraphs `at` to `at + remove` go and
 * `insert` come. `rev` is the last edit the app had heard of: what was typed since is
 * made again over the change, moved along by what that did to the text. */
export interface RichChange {
  readonly rev: number;
  readonly at: number;
  readonly remove: number;
  readonly insert: readonly RichParagraph[];
  /** What to select after, `[anchor, caret]`, scrolled into view. */
  readonly select?: readonly [number, number];
}

/** A key that means something else in a list or at a paragraph's start than in plain
 * text, for the app to do. `at` is the caret. In a table's cell, Tab is `"indent"` and
 * Shift+Tab `"outdent"`. */
export interface ParagraphKey {
  readonly key: "backspace" | "enter" | "indent" | "outdent";
  readonly at: number;
}

/** The paper of a {@link richText}, or of a section of it, in px, 96 to the inch. */
export interface RichSheet {
  readonly w: number;
  readonly h: number;
  /** Top, right, bottom, left. */
  readonly margins: readonly [number, number, number, number];
  /** Print each page's number at its bottom. */
  readonly numbers?: boolean;
  /** Pages face each other, as a book's: the left margin is the inside one, so it's on the
   * right of every second page. */
  readonly facing?: boolean;
}

/** The pages of a {@link richText}. */
export interface RichPages extends RichSheet {
  /** How many pages there are at least, whatever the text needs. */
  readonly least?: number;
  /** There's no text on them, only the things placed there: nothing can be typed, and
   * `onPages` says which page is looked at. */
  readonly bare?: boolean;
}

/** Room on a {@link richText}'s pages that its text goes above and below: `h` tall, and
 * from `y` down from what the thing it's for is pinned to. With `x` (from the paper's left)
 * and `w`, the text goes beside it too, on the side with more room. `object` is that thing's name:
 * where it could be pinned is worked out as if it took no room. */
export interface Avoid {
  readonly object: string;
  readonly on: Pin;
  readonly y: number;
  readonly h: number;
  readonly x?: number;
  readonly w?: number;
}

/** Changes a {@link richText} from code: made by {@link richControl}. */
export interface RichControl {
  /** Change its paragraphs. */
  change(change: RichChange): void;
  /** What's typed next looks like this, until the caret moves or something is typed. */
  typeAs(look: TextLook | null): void;
  /** Select from `anchor` to `caret` (characters), scrolled into view. */
  select(anchor: number, caret?: number): void;
  /** Take the keyboard focus (only within the frontmost window). */
  focus(): void;
}

class Rich extends Control implements RichControl {
  change(rich: RichChange) {
    this.send({ rich });
  }
  typeAs(typing: TextLook | null) {
    this.send({ typing });
  }
}

export function richControl(): RichControl {
  return new Rich();
}

export interface RichTextProps extends Common {
  /** What it holds at first. Later changes go through `control`. */
  paragraphs: readonly RichParagraph[];
  control: RichControl;
  /** Its paper; without, it's one long page as wide as the area. */
  pages?: Prop<RichPages | null>;
  /** How large it's shown, 0.5 to 2 (1). */
  zoom?: Prop<number>;
  /** Stretches of the text to point out, as `[from, to]` characters: what's found, say. */
  highlight?: Prop<readonly (readonly [number, number])[]>;
  /** Mistakes, as `[from, to]` characters: underlined in the theme's `--danger`. What's typed
   * moves them along until they're set again. */
  marks?: Prop<readonly (readonly [number, number])[]>;
  /** A secondary click on one of `marks` selected it and opened the text's menu: what can be
   * done about it, up to 20 labels for the top of that menu. They may take a moment to come. */
  onMark?: (at: readonly [number, number]) => readonly string[] | Promise<readonly string[]>;
  /** One of the labels `onMark` gave was chosen. */
  onMarkMenu?: (item: string, at: readonly [number, number]) => void;
  /** A link was clicked with Command held: its address, as the document has it. Check it
   * before opening it if the document may hold any. */
  onLink?: (address: string) => void;
  /** Never scroll: show all of it, and say by `onTall` how tall to make it. For words in an
   * object on a canvas, which a double click or Enter opens to type in and Escape closes. */
  fits?: Prop<boolean>;
  /** With `fits`: how tall it has to be for its words, in px. */
  onTall?: (h: number) => void;
  /** It can be read, selected and copied but not typed in. */
  readOnly?: Prop<boolean>;
  /** The user edited it. Make the same edit to the app's copy: see {@link RichEdit}. */
  onEdit?: (e: RichEdit) => void;
  /** The selection moved, `[anchor, caret]`. After an edit, it comes after `onEdit`. */
  onSelect?: (selection: [number, number]) => void;
  /** A list's or an indent's key: see {@link ParagraphKey}. */
  onParagraph?: (e: ParagraphKey) => void;
  /** The page the caret is on, from 1, and how many there are. On `bare` ones, the page in
   * the middle of the view, and about how far down it (`y`) that is. */
  onPages?: (e: { page: number; pages: number; y?: number }) => void;
  /** A change of the app's came too late to make: send the whole document again, as
   * a change from this edit. */
  onLost?: (rev: number) => void;
  /** Things placed on its pages: see {@link pinned}. */
  things?: PageThings;
  /** What its text makes room for. */
  avoid?: Prop<readonly Avoid[]>;
  /** How its tables look, by their ids. Paragraphs in one that isn't here are as any others. */
  tables?: Prop<Readonly<Record<string, RichTable>>>;
  /** A line between two columns was dragged: the table's columns as they're to be, `w` in
   * px. They show like that until `tables` has other columns for it. */
  onTable?: (e: { table: string; columns: { id: string; w: number }[] }) => void;
  /** Where the paragraphs that have something pinned to them are, by `name`: the page,
   * and how far down that each starts. */
  onParas?: (at: Readonly<Record<string, { page: number; y: number }>>) => void;
}

/** What a thing on a {@link richText}'s pages is placed from: the top left of a page
 * (from 0), or the paper's left edge and the top of the paragraph with this `name`. */
export type Pin = { readonly page: number } | { readonly para: string };

/** Where a thing on a page could be pinned: the page it's on and the paragraph (its
 * number) it's by. `page_x` and `para_x` are how far across from where it's pinned now the
 * paper of each is, and `page_y` and `para_y` how far down each starts, so its `x` and `y`
 * from there are that much less. */
export interface PlaceOn {
  readonly page: number;
  readonly page_x: number;
  readonly page_y: number;
  readonly para: number;
  readonly para_x: number;
  readonly para_y: number;
}

/**
 * Things on a {@link richText}'s pages, behind its words and in front: each a
 * {@link canvas} or {@link canvasEach} with `edit`, whose children are {@link pinned}.
 * They scroll and zoom with the pages, snap to them, and are in what's exported. A
 * press where there's nothing on them goes to the text, and so does one on words over
 * a thing that isn't selected.
 */
export interface PageThings {
  readonly behind: UiNode;
  readonly front: UiNode;
}

/**
 * A document of styled paragraphs, lists and pictures, laid out on pages: what a word
 * processor edits. The user's typing shows at once and is told to the app by `onEdit`,
 * which keeps a copy, and changes looks and paragraphs through `control`.
 *
 * It keeps no undo and doesn't use the clipboard: offer the `undo` and `redo` actions
 * and hear `onCopy`, `onCut` and `onPaste`. The window's `exportCanvas` takes it too,
 * and writes a PDF with a page for each of its own.
 */
export function richText(props: RichTextProps): UiNode {
  const { control, paragraphs, things, onMark, onMarkMenu, ...rest } = props;
  const n = node("text_area", { ...rest, ...(onMark ? { mark_menu: true } : {}), rich: { rev: 0, at: 0, remove: 0, insert: paragraphs } }, things ? [things.behind, things.front] : []);
  const w = win();
  if (control instanceof Control) control[ATTACH](w, n.id);
  if (onMark) {
    w.on(n.id, "mark", (value) => {
      const at = value as [number, number];
      const answer = (items: readonly string[]) => w.send({ op: "set", id: n.id, props: { mark_menu: { at, items } } });
      Promise.resolve(onMark(at)).then(answer, () => answer([]));
    });
    w.on(n.id, "mark_menu", (value) => {
      const { at, item } = value as { at: [number, number]; item: string };
      onMarkMenu?.(item, at);
    });
    onCleanup(() => w.handlers.delete(n.id));
  }
  return n;
}

export interface IconProps extends Common {
  /** The icon, by its name on lucide.dev (`"play"`, `"book-open"`). */
  name: Prop<IconName>;
  /** Its size in pixels (default: the text size). */
  size?: Prop<number>;
  /** A colour as CSS writes it (`#rrggbb`, `rgb()`, `tomato`, ...) or a theme token (`$muted`, `$accent`, ...); the text colour by default. */
  color?: Prop<string>;
}

/** A Lucide icon, drawn by the compositor like a character of text. */
export function icon(props: IconProps): UiNode {
  return node("icon", { ...props });
}

export interface RectProps extends Common {
  /** Its fill, as CSS writes a colour or a theme token (`$accent`); with `gradient`, where the gradient starts. */
  color?: Prop<string>;
  /** Its corners' radius in pixels. */
  radius?: Prop<number>;
  /** Its border's colour; it has none without `border_width`. */
  border_color?: Prop<string>;
  /** Its border's width in pixels, drawn inside it. */
  border_width?: Prop<number>;
  /**
   * Fill with a gradient (linear unless `gradient_shape` says otherwise): from
   * `color` to one colour, or through a list of
   * two to eight colours (any past the eighth are left out). Colours blend as in
   * CSS, in premultiplied sRGB: red to blue is purple halfway, and a fade to
   * `transparent` keeps its hue. With a border, it's laid out across the inside
   * of the border and repeats out under it, the border's colour over it, as CSS
   * draws a background.
   */
  gradient?: Prop<string | string[]>;
  /**
   * Where each colour of a `gradient` list sits along it, 0 (start) to 1 (end), one
   * number per colour; spread evenly without. As in CSS, a position may be past
   * either end, and one before the stop ahead of it moves up to it, making a hard
   * edge.
   */
  gradient_stops?: Prop<number[]>;
  /** A linear gradient's direction in CSS degrees: 0 up, 90 right, 180 (the default) down. */
  gradient_angle?: Prop<number>;
  /**
   * The gradient's shape: straight bands (`"linear"`, the default), or rings round
   * `gradient_center` as in CSS's `radial-gradient()`, `"circle"` or
   * `"ellipse"`. Its stops are then placed out from the centre: 0 at it, 1 at
   * `gradient_size`.
   */
  gradient_shape?: Prop<"linear" | "circle" | "ellipse">;
  /**
   * A radial gradient's centre, `[x, y]` as fractions of the rect: `[0.5, 0.5]`,
   * its middle, by default. Outside the rect is allowed.
   */
  gradient_center?: Prop<[number, number]>;
  /**
   * How far a radial gradient reaches, as in CSS: to the closest or farthest side
   * or corner of the rect (`"farthest-corner"` by default), a radius in px, or
   * for an ellipse its `[x, y]` radii in px. An ellipse sized to a corner keeps the
   * shape the side would give it.
   */
  gradient_size?: Prop<"closest-side" | "farthest-side" | "closest-corner" | "farthest-corner" | number | [number, number]>;
  /**
   * Still, film-like grain over its fill, 0 (none) to 1 (the most): a flat
   * `color` or a gradient. It moves with the rect. Beats a style sheet's
   * `background-grain`.
   */
  gradient_grain?: Prop<number>;
  /**
   * Shade the border (`border_width` wide) with a gradient instead of
   * `border_color`: from `border_color` to one colour, or through a list, as
   * `gradient` does. It's laid out across the whole rect, as CSS lays out a
   * `border-box` background, and lies under the fill, which covers it inside the
   * border: a translucent fill shows it through, and a fill's `gradient` is laid
   * out across the inside of the border. The other `border_gradient_` props are
   * as the fill's. A style sheet's `border-image` or gradient-border background
   * gives one too; a rect's own beats it.
   */
  border_gradient?: Prop<string | string[]>;
  /** Where each of `border_gradient`'s colours is, 0 to 1, as `gradient_stops`. */
  border_gradient_stops?: Prop<number[]>;
  /** `border_gradient`'s angle, as `gradient_angle`. */
  border_gradient_angle?: Prop<number>;
  /** `border_gradient`'s shape, as `gradient_shape`. */
  border_gradient_shape?: Prop<"linear" | "circle" | "ellipse">;
  /** A radial `border_gradient`'s centre, as `gradient_center`. */
  border_gradient_center?: Prop<[number, number]>;
  /** A radial `border_gradient`'s size, as `gradient_size`. */
  border_gradient_size?: Prop<
    "closest-side" | "farthest-side" | "closest-corner" | "farthest-corner" | number | [number, number]
  >;
  /**
   * Draw `border_gradient` as CSS's `border-image` does: sliced this many px in
   * from each edge, the corners stretched to the border's corners and the edges
   * along it, over the fill. Its corners are square whatever `radius` is (the fill
   * keeps it), as browsers draw it.
   */
  border_gradient_slice?: Prop<number>;
  /** The pointer clicked it. A rect takes no keyboard focus, so offer the same
   * action another way too. */
  onClick?: () => void;
}

export function rect(props: RectProps): UiNode {
  return node("rect", { ...props });
}

/** A link followed in an `html` page: its address, and which of the page's links it is. */
export interface HtmlLink {
  readonly href: string;
  readonly index: number;
}

/** A first-party page's button with a custom command was chosen:
 * `<button command="--copy" commandfor="ex">`. */
export interface HtmlCommand {
  /** The command, with its `--`. */
  readonly command: string;
  /** The `id` of the element it's for (its `commandfor`), if any. */
  readonly for?: string;
  /** That element's text, its blocks on lines of their own (code keeps its
   * indents), if there is one. */
  readonly text?: string;
}

export interface HtmlProps extends Common {
  /** The page as a simple HTML tree, made from HTML by a sandboxed worker
   * (the `simplehtml` crate's `Doc`, as JSON): an email's body or a help page. */
  doc: Prop<unknown>;
  /** A page whose tree a service holds for the compositor, in place of `doc`
   * (which is then null): `weblite`'s `page` asked for with `held` gives the
   * `id` as `htmlHeld`. The compositor takes the tree from the service, so a
   * long page's megabyte of JSON doesn't pass through the app. The page shown
   * stays until the new one has come. If the service doesn't hold it any
   * more, `onError` hears, and the page is to be asked for again. */
  docFrom?: Prop<{ service: string; id: string } | null>;
  /** The page of `docFrom` couldn't be had. */
  onError?: (error: { message: string }) => void;
  /** The pictures the page names by `cid:` (an email's inline parts), by a
   * relative path (a help page's) or by web URL (an article's or email's
   * pictures a service fetched safely and kept as blobs): blob hashes by
   * Content-ID, path or URL, matched ignoring case. The node fetches nothing
   * itself; others draw as boxes. */
  images?: Prop<Record<string, string>>;
  /** Pictures by web URL that are too big to have been fetched unasked: what
   * the button on each one's box says, such as "Load picture (19 MB)", or
   * while it loads, its label and how far along it is (0 to 1), which fills
   * the button as a bar. Its box is a fixed size until the picture is in
   * `images`. */
  largeImages?: Prop<Record<string, string | { label: string; progress: number }>>;
  /** The button on a `largeImages` picture's box was pressed: fetch it (by its
   * URL, as `largeImages` gives it) and put it in `images`. */
  onLoadImage?: (picture: { src: string }) => void;
  /** A link was clicked, or Enter pressed on the one Tab moved to. Links to a
   * `#name` in the page scroll there instead; the app decides what to do with
   * the rest (open a browser, ask first). */
  onLink?: (link: HtmlLink) => void;
  /** Where the page came from, such as `mail 1234` for a message: named in the
   * compositor's log if the page can't be laid out (it panicked, ran out of
   * layout fuel or went too deep), so a bad page can be found again. */
  source?: Prop<string>;
  /** The page comes with the app (its help, made by `helpPage`), so it may use
   * what first-party pages may: see simplehtml's `Profile`. Without it, every
   * page is taken as untrusted, whatever made it says. Never set it for mail,
   * feed items or anything else from outside the app. */
  firstParty?: boolean;
  /** The page is a website's, shown as a page of its own (Web Lite), made by
   * simplehtml's `normalize_web`: it's laid out with flexbox, grid and
   * positioning too. Without it, such a page is laid out as mail is. It gets
   * nothing else that first-party pages do, and wins over `firstParty`. */
  webPage?: boolean;
  /** The page from outside the app follows the theme anyway: in a dark one
   * its colours are turned dark, as a help page's are, instead of it being
   * shown on white as a browser would. For pages that are mostly plain text
   * (Feeds' articles), not for ones styled for a white page (mail). It
   * changes only colours, never what the page may do. */
  followTheme?: boolean;
  /** How big the page's text is, as a share of the size it asks for (default
   * 1, from 0.5 to 3). Its boxes and pictures keep their sizes, so the text
   * wraps again in them. */
  textScale?: Prop<number>;
  /** Find in page: every match of `text` (ignoring case; a space matches
   * any space or line break) is highlighted, match `at` (from 0) more
   * strongly and scrolled into view. `null` or an empty `text` stops. */
  find?: Prop<HtmlFind | null>;
  /** How many matches `find` found, and which is current (past the last is
   * the last); told again when the page changes or is laid out anew. */
  onFound?: (found: HtmlFound) => void;
  /** A button with a custom command (`command="--name"`) was chosen, in a
   * `firstParty` page only: the app carries it out. */
  onCommand?: (command: HtmlCommand) => void;
  /** What's selected in the page, once the selection settles (the pointer
   * let go, Command-A, Shift and an arrow key), or `null` when it's dropped.
   * Told only when it changes. */
  onSelect?: (selection: HtmlSelection | null) => void;
  /** The app's own widgets for the page's host elements (`data-host="name"`,
   * in a `firstParty` page only), by name: each is placed in its host's box,
   * which the page lays out, and the page's own content there isn't drawn.
   * Several widgets for a name go in its hosts in the page's order. */
  hosts?: Record<string, UiNode | UiNode[]>;
  /** A form in the page was sent: its submit button was chosen, in a
   * `firstParty` page only. Given this, the page's forms' fields, boxes and
   * selects are drawn as the app's own widgets, starting as the page's markup
   * does, and what the user changes in them is sent here, not to `onCommand`.
   * The page's `doc` should be fixed, not a signal. */
  onSubmit?: (form: HtmlSubmit) => void;
  /** A web page's forms (`webPage`), as `weblite`'s `page` gives them
   * (`forms`), or null for a page with none: with `onSubmit`, their fields,
   * boxes, selects and submit buttons are drawn as widgets where the page
   * has them, and follow this as the page changes. Choosing a button, or
   * Return in a field, tells `onSubmit` where the page would send the form
   * and what; nothing is sent unless the app does. */
  forms?: Prop<unknown>;
}

/** What an `html` node's `onSubmit` is told when a form is sent. */
export interface HtmlSubmit {
  /** The form's `action`: in a first-party page, the command its submit
   * button sends (`--review`); in a web page, the address it would go to. */
  readonly action: string;
  /** How a web page's form is sent: its values in the address's query
   * (`get`), or in the request's body (`post`). */
  readonly method?: "get" | "post";
  /** Each value sent, as a browser sends them: by name, in the page's order,
   * hidden inputs first, none for a box that's off, and a select's chosen
   * option's value. */
  readonly values: readonly (readonly [name: string, value: string])[];
}

/** What an `html` node's `onSelect` is told is selected. */
export interface HtmlSelection {
  /** The selected text, as Command-C would copy it. */
  text: string;
}

/** The version of the `html` node's embedding API this SDK is written for
 * (docs/html-embedding.md). `html()` sends it; a compositor with an older
 * version shows the page as plain text. */
export const HTML_API = 1;

/** What an `html` node's `find` looks for. */
export interface HtmlFind {
  text: string;
  at: number;
}

/** What an `html` node's `find` found: `count` matches, `at` the current one. */
export interface HtmlFound {
  count: number;
  at: number;
}

/** An HTML email or help page, laid out at the node's width and drawn by the
 * compositor. It's as tall as the page, so put it in a `scroll`. Tab moves
 * through its links. Its text can be selected with the pointer, or with Shift
 * and the arrow keys (Alt for words) from where a click left the caret or the
 * top of the page, and copied with Command-C (or the menu a secondary click
 * opens). */
export function html(props: HtmlProps): UiNode {
  const { hosts, onSubmit, forms: webForms, ...rest } = props;
  const children: UiNode[] = [];
  for (const [name, widgets] of Object.entries(hosts ?? {})) {
    for (const widget of Array.isArray(widgets) ? widgets : [widgets]) children.push(node("hstack", { host: name }, [widget]));
  }
  let onCommand = rest.onCommand;
  if (onSubmit && rest.firstParty && typeof rest.doc !== "function") {
    const forms = pageForms(rest.doc);
    children.push(...forms.widgets);
    onCommand = (c) => {
      const values = forms.send(c.command);
      if (values) onSubmit({ action: c.command, values });
      else rest.onCommand?.(c);
    };
  }
  const page = node("html", { ...rest, ...(onCommand ? { onCommand } : {}), api: HTML_API, ...(props.onSelect ? { selectEvents: true } : {}) }, children);
  if (!onSubmit || !rest.webPage || webForms === undefined) return page;
  // A web page's controls, which change with the page: a widget for each,
  // kept while the page's forms are the same ones.
  const now = typeof webForms === "function" ? (webForms as () => unknown) : () => webForms;
  const ids = new WeakMap<object, { id: number; state: FormState }>();
  let next = 0;
  const items = (): { key: string; state: FormState; at: number }[] => {
    const forms = now();
    if (typeof forms !== "object" || forms === null) return [];
    let known = ids.get(forms);
    if (!known) ids.set(forms, (known = { id: next++, state: formState(forms) }));
    const { id, state } = known;
    return state.controls.map((_, at) => ({ key: `${id}:${at}`, state, at }));
  };
  return keyed(
    page,
    items,
    (item) => item.key,
    (item) => {
      const { state, at } = untrack(item);
      const send = (button?: number) => {
        const c = state.controls[at];
        const form = state.forms.find((f) => f.node === c.form);
        if (form) onSubmit({ action: form.action, method: form.method ?? "get", values: formValues(state, form, button) });
      };
      return controlWidget(state, at, send);
    },
  );
}

/** A page's form as its `doc` gives it (simplehtml's `Form`). */
interface PageForm {
  node: number;
  action: string;
  method?: "get" | "post";
  hidden?: [string, string][];
}

/** A form's control as its `doc` gives it (simplehtml's `Control`). */
interface PageControl {
  node: number;
  form: number;
  kind: "text" | "search" | "email" | "number" | "checkbox" | "radio" | "text_area" | "select" | "submit" | "button";
  name?: string;
  value?: string;
  checked?: boolean;
  placeholder?: string;
  options?: { value: string; label: string; selected: boolean }[];
}

/** The host each kind of control is drawn in (simplehtml's `ControlKind::host_name`). */
const CONTROL_HOSTS: Record<PageControl["kind"], string | null> = {
  text: "text",
  search: "search",
  email: "email",
  number: "number",
  checkbox: "checkbox",
  radio: "radio",
  text_area: "textarea",
  select: "select",
  submit: null,
  button: "submit",
};

/** A page's forms and what its controls hold now, changed as the user
 * changes them. */
interface FormState {
  forms: PageForm[];
  /** The controls that have a widget. */
  controls: PageControl[];
  /** What each sends, by its index in `controls`. */
  now: string[];
  /** Whether each checkbox is on. */
  on: boolean[];
  /** A form's radios of a name: one is on, so each group's choice is a signal. */
  radios: Map<string, Signal<number>>;
}

function formState(doc: unknown): FormState {
  const page = (doc ?? {}) as { forms?: PageForm[]; controls?: PageControl[] };
  const forms = page.forms ?? [];
  const controls = (page.controls ?? []).filter((c) => CONTROL_HOSTS[c.kind] !== null);
  const now = controls.map((c) => {
    if (c.kind === "select") return c.options?.find((o) => o.selected)?.value ?? c.options?.[0]?.value ?? "";
    return c.value ?? "";
  });
  const on = controls.map((c) => c.checked === true);
  const radios = new Map<string, Signal<number>>();
  controls.forEach((c, i) => {
    const key = `${c.form} ${c.name ?? ""}`;
    if (c.kind !== "radio" || radios.has(key)) return;
    const first = controls.findIndex((o, j) => j >= i && o.kind === "radio" && `${o.form} ${o.name ?? ""}` === key && o.checked);
    radios.set(key, signal(first));
  });
  return { forms, controls, now, on, radios };
}

/** The widget for control `i`, in its host. Each has a class an app's sheet
 * can style it by, for a page that doesn't follow the theme: `page-field` (a
 * text field or area), `page-button` (a button or select) or `page-check` (a
 * checkbox or radio). `send`, for a web page's form,
 * sends it: with the button chosen, or from a field Return was pressed in. */
function controlWidget(state: FormState, i: number, send?: (button?: number) => void): UiNode {
  const { controls, now, on, radios } = state;
  const c = controls[i];
  let widget: UiNode;
  switch (c.kind) {
    case "checkbox":
      widget = checkbox({ class: "page-check", checked: on[i], onChange: (v) => (on[i] = v) });
      break;
    case "radio": {
      const [chosen, choose] = radios.get(`${c.form} ${c.name ?? ""}`) as Signal<number>;
      widget = checkbox({ class: "page-check", checked: () => chosen() === i, onChange: () => choose(i) });
      break;
    }
    case "select": {
      const options = c.options ?? [];
      const label = options.find((o) => o.value === now[i])?.label ?? "";
      widget = select({
        class: "page-button",
        options: options.map((o) => o.label),
        value: label,
        w: "100%",
        onChange: (l) => (now[i] = options.find((o) => o.label === l)?.value ?? ""),
      });
      break;
    }
    case "text_area":
      // The page's box, not the widget's own size, which is bigger than most.
      widget = textArea({ class: "page-field", value: now[i], placeholder: c.placeholder, w: "100%", h: "100%", onChange: (v) => (now[i] = v) });
      break;
    case "button":
      widget = button({ class: "page-button", label: c.placeholder ?? "Submit", w: "100%", onClick: () => send?.(i) });
      break;
    default:
      widget = textField({
        class: "page-field",
        search: c.kind === "search",
        value: now[i],
        placeholder: c.placeholder,
        w: "100%",
        onChange: (v) => (now[i] = v),
        ...(send ? { onSubmit: () => send() } : {}),
      });
  }
  return node("hstack", { host: CONTROL_HOSTS[c.kind] }, [widget]);
}

/** What `form` sends now, as a browser would: its hidden inputs, then each
 * named control's value in the page's order. A web page's submit button is
 * sent only when it's the one chosen (`button`); with none chosen (Return in
 * a field), the form's first one is, as a browser does. */
function formValues(state: FormState, form: PageForm, button?: number): [string, string][] {
  const { controls, now, on, radios } = state;
  const chosen = button ?? controls.findIndex((c) => c.form === form.node && c.kind === "button");
  const values: [string, string][] = [...(form.hidden ?? [])];
  controls.forEach((c, i) => {
    if (c.form !== form.node || !c.name) return;
    if (c.kind === "radio") {
      const [which] = radios.get(`${c.form} ${c.name}`) as Signal<number>;
      if (untrack(which) === i) values.push([c.name, c.value || "on"]);
    } else if (c.kind === "checkbox") {
      if (on[i]) values.push([c.name, c.value || "on"]);
    } else if (c.kind === "button") {
      if (i === chosen) values.push([c.name, c.value ?? ""]);
    } else {
      values.push([c.name, now[i]]);
    }
  });
  return values;
}

/** Widgets for `doc`'s forms' controls, each in its host, and what each form
 * sends: `send(action)` gives the values of the form with that action, or
 * null if there's none. */
function pageForms(doc: unknown): { widgets: UiNode[]; send: (action: string) => [string, string][] | null } {
  const state = formState(doc);
  const widgets = state.controls.map((_, i) => controlWidget(state, i));
  const send = (action: string): [string, string][] | null => {
    const form = state.forms.find((f) => f.action === action);
    return form ? formValues(state, form) : null;
  };
  return { widgets, send };
}

export interface GraphProps extends Common {
  /** One bar per number, each 0 to 1 (clamped), oldest first. */
  values: Prop<readonly number[]>;
  /** Slots across the graph; the bars fill them from the right. Defaults to `values.length`. */
  count?: Prop<number>;
  /** The bars' colour, such as `$accent` or `#22c55e`. Defaults to the accent. */
  color?: Prop<string>;
  /** The bars' corners' radius in pixels. */
  radius?: Prop<number>;
}

/** A history graph: a bar per value, newest on the right, drawn by the compositor.
 * Keep `count` fixed and pass the newest `count` values, and it scrolls left as
 * values are added. */
export function graph(props: GraphProps): UiNode {
  return node("graph", { ...props });
}

export interface ImageProps extends Common {
  /** The blob holding the image (a PNG or JPEG), by its SHA-256. */
  blob: Prop<string>;
  /** Its corners' radius in pixels: the picture is clipped to them. */
  radius?: Prop<number>;
  /** How the picture fills a box of another shape (given `w` and `h`):
   * `cover` fills the box and crops what overflows, `contain` fits all of it
   * inside, centred. Left out, it's stretched to the box. */
  fit?: Prop<"cover" | "contain">;
  /** Quarter turns clockwise to draw it turned by (`1` is a quarter turn right,
   * `-1` or `3` left); its own size turns with it. The blob is unchanged. */
  turn?: Prop<number>;
  /** The pointer clicked it. An image takes no keyboard focus, so offer the
   * same action another way too (a button, or a list's Enter). */
  onClick?: () => void;
  /** Its picture is drawn (`shown`), or can't be (`failed`: not there, or
   * not a picture). Until then it's a placeholder box; a big photo takes a
   * moment to read and decode. Told again for each new `blob`. */
  onState?: (state: "shown" | "failed") => void;
}

/** An image from a blob; its natural size unless given `w` and `h`. The
 * compositor decodes it no bigger than it's shown. */
export function image(props: ImageProps): UiNode {
  return node("image", { ...props });
}

export interface PathProps extends Common {
  /** SVG path data (`M`, `L`, `H`, `V`, `C`, `S`, `Q`, `T`, `A`, `Z`, and their
   * relative forms), at most 256 KB. Data that isn't valid, or makes more than
   * 50,000 curves, is refused: the commit fails, saying why. */
  d?: Prop<string>;
  /** For big artwork instead of `d`: a blob of SVG path data (at most 4 MB),
   * by its SHA-256. If it isn't valid, `onError` hears why. */
  blob?: Prop<string>;
  /** The part of path space to show, `[x, y, w, h]`, scaled to fit the node
   * keeping its shape, and centred, as SVG's `viewBox` does. Without it, a path
   * unit is a px from the node's top left. */
  view_box?: Prop<readonly [number, number, number, number]>;
  /** Its colour: `#rrggbb`, `#rrggbbaa` or a theme variable (default: the text
   * colour), or `none`. A path with a `stroke` and no `fill` is only stroked.
   * Or a CSS gradient, `linear-gradient(45deg, red, var(--accent))`, or
   * `radial-`, `conic-` or `repeating-` ones, laid out across the shape's own
   * box, its px path units; one that isn't valid is refused, as `d` is. */
  fill?: Prop<string>;
  /** Which parts of a shape that crosses itself, or has holes, are inside:
   * `nonzero` (the default) or `evenodd`. */
  fill_rule?: Prop<"nonzero" | "evenodd">;
  /** An outline along it, in this colour, or a gradient as `fill` takes, across
   * the same box. */
  stroke?: Prop<string>;
  /** The outline's width, in path units (px without a view box); 1 unless set. 0 is a hairline: one device pixel wide at any zoom. */
  stroke_width?: Prop<number>;
  /** How open ends finish: `butt` (the default), `round` or `square`. */
  stroke_cap?: Prop<"butt" | "round" | "square">;
  /** How corners are drawn: `miter` (the default), `round` or `bevel`. */
  stroke_join?: Prop<"miter" | "round" | "bevel">;
  /** How far a miter may reach, in stroke widths, before the corner is bevelled instead (default 4). */
  stroke_miter?: Prop<number>;
  /** Dashes: on and off lengths, in path units (an odd list goes round twice). */
  stroke_dash?: Prop<readonly number[]>;
  /** How far into the dash pattern the line starts. */
  stroke_dash_offset?: Prop<number>;
  /** Bands round it, behind it, innermost first: each `width` path units past
   * the one inside it. */
  outlines?: Prop<readonly Outline[]>;
  /** A copy of it and its outlines under it, moved and blurred. */
  shadow?: Prop<Shadow | undefined>;
  /** Its blob's path data couldn't be used. */
  onError?: (error: { message: string }) => void;
}

/** A vector shape, filled, drawn by the GPU straight from its curves: sharp at
 * any size, zoom or turn. Its size is its `view_box`'s, or the path's, unless
 * given `w` and `h`. */
export function path(props: PathProps): UiNode {
  return node("path", { ...props });
}

/** A `shader` param's value: a number, a bool, or a colour (`#rrggbb`, or
 * `[r, g, b]` / `[r, g, b, a]` in 0 to 1), picked in sRGB. */
export type ShaderValue = number | boolean | string | readonly number[];

export interface ShaderProps extends Common {
  /**
   * Which of the compositor's built-in effects: Shader Lab's library
   * (github.com/joshmarinacci/shader-lab), by file name, as `"frosted"`,
   * `"shadow"`, `"liquid_glass"` or `"crt"` (crates/ui/src/effects).
   * One it doesn't have draws nothing.
   */
  effect: Prop<string>;
  /** The source picture (a PNG or JPEG blob, by its SHA-256), stretched over the node. */
  blob: Prop<string>;
  /** What's beneath, for `bg()` and the glass effects: the source when left out. */
  backdrop?: Prop<string>;
  /** The effect's parameters (its `// @param` lines), by key; one left out takes its default. */
  params?: Prop<Readonly<Record<string, ShaderValue>>>;
  /** How far a transition effect (zoom, dissolve) has got, 0 to 1 (default 1: shown). */
  progress?: Prop<number>;
  /** Room left round the picture for shadows and glows, in px (default 0). */
  padding?: Prop<number>;
  /** Redraw every frame, for effects that move with time (default false: they hold still). */
  animate?: Prop<boolean>;
  /** Its corners' radius in pixels. */
  radius?: Prop<number>;
}

/**
 * One of the compositor's built-in effects over a picture, run on the GPU.
 * Effects that follow the pointer (the magnifier, the click ripple) follow it
 * over the node.
 */
export function shader(props: ShaderProps): UiNode {
  return node("shader", { ...props });
}

export interface MagnifierProps extends Common {
  /** How many of the screen's pixels each one shown is across: a whole number, 1 to 32 (default 8). */
  zoom?: Prop<number>;
}

/**
 * What's under the window on the screen, enlarged with hard-edged pixels: the
 * middle of it shows what's right under its middle. The app can't read what it
 * shows. Open its window with `onTop`, so it stays over what's looked at.
 */
export function magnifier(props: MagnifierProps = {}): UiNode {
  return node("magnifier", { ...props });
}

export interface TerminalProps extends Common {
  /** The pty session to show, from `pty.open`. */
  pty: string;
  /** Type size of the cells (default 14). */
  size?: number;
}

/**
 * A terminal showing a pty session the app opened. The compositor draws its
 * screen and sends it what's typed; the app never sees the output. Dragging
 * selects cells (a double click a word, a triple click a row, Command-A the
 * screen) and Command-C or Ctrl+Shift+C copies them; Command-V or Ctrl+Shift+V
 * pastes.
 */
export function terminal(props: TerminalProps): UiNode {
  return node("terminal", { ...props });
}

export interface SurfaceProps extends Common {
  /** The service drawing it (`"web"`). None if the app draws it itself (`ownSurface`). */
  service?: string;
  /** The app's session there (a page's id, from `web.open`), or its own surface's name. */
  id: string;
  /**
   * `false` for pixels to look at only, such as a PDF page: the pointer, the
   * wheel and the keys go to what's under it (the list of pages, which then
   * scrolls) instead of to the service, and Tab passes it by.
   */
  input?: boolean;
}

/**
 * Pixels a service draws: a web page, say. The compositor shows the service's
 * frames at the node's size and sends it the pointer and keys; the app sees none
 * of it. Without a `service`, pixels the app draws itself: see `ownSurface`.
 */
export function surface(props: SurfaceProps): UiNode {
  return node("surface", { ...props });
}

export interface VirtualListProps extends Common {
  /** How many rows there are. */
  count: Prop<number>;
  /** Every row's height. Changing it keeps the list scrolled by the same
   * pixels; scroll to a row with `control` to stay on it. */
  rowHeight: Prop<number>;
  /** The rows on screen changed: the first and last, partly shown or not, and
   * whether the list is scrolled to its end (so the last row is the one read,
   * though the one before it starts higher up). */
  onVisibleRows?: (first: number, last: number, atEnd: boolean) => void;
  /** How wide the rows are, when wider than the list: it scrolls sideways
   * then too (the wheel, Left and Right, a thumb along the bottom), as a
   * table does when its columns don't fit. */
  contentWidth?: Prop<number>;
  /**
   * For a list without a selection, such as a document's pages: clicking it
   * gives it the keyboard, and the arrows, Page Up and Down, Space, Home and End
   * scroll it.
   */
  scrollKeys?: boolean;
  /** Scrolls the list and focuses it from code (see `listControl`). */
  control?: ListControl;
  /**
   * Lets the user select rows: one, or several (Shift-click for a range,
   * Command-click to add or take away one, Shift-arrows, Command-A). The
   * compositor draws the selection and moves it with clicks and the keyboard;
   * the app hears each change in `onSelectionChange`.
   */
  selectable?: "single" | "multiple";
  /** The rows selected, by index. Setting it replaces the user's selection, and
   * scrolls the list just enough to show its first row (unless `control` scrolls
   * it to a row at the same time). */
  selected?: Prop<readonly number[]>;
  /** The selected rows changed, by click or key: every selected index, in order. */
  onSelectionChange?: (rows: number[]) => void;
  /** A row was double-clicked, or Enter pressed on it (a song to play). */
  onActivate?: (row: number) => void;
  /**
   * Makes it a tree's list: Left and Right on the row the keyboard is on call
   * `onExpand` instead of scrolling sideways (`treeTable` is built on it).
   */
  tree?: Prop<boolean>;
  /** Left (`open` false) or Right (`open` true) was pressed on row `row` of a `tree` list. */
  onExpand?: (row: number, open: boolean) => void;
  /** Every other row shaded, as a table's are. */
  striped?: Prop<boolean>;
  /** Rows to keep beyond the visible ones, so scrolling doesn't show gaps. */
  overscan?: number;
  /**
   * Makes the rows draggable to new places. The compositor runs the drag (a line
   * shows where the row would go, the list scrolls near its edges, Escape
   * cancels) and calls this once, when a row is dropped somewhere new: the row
   * at `from` belongs at index `to`, as removing it and inserting it at `to`
   * would put it. The list doesn't move rows itself; change what `count` and
   * the rows show. Dragging needs a pointer, so offer the same moves another way
   * too (Move up and Move down in a row's menu).
   */
  onReorder?: (from: number, to: number) => void;
  /** With `onReorder`: whether rows can be dragged now (yes by default). A
   * sorted playlist turns it off, since its rows aren't in their own order. */
  reorderable?: Prop<boolean>;
  /**
   * Lets the selection be dragged onto another list in the window that takes
   * drops (`onDrop`). Pressing inside a selection of several rows keeps it,
   * so all of it can be dragged; letting go without dragging selects just the
   * row pressed. The other list hears which list it came from, and reads what
   * was dragged from that list's selection.
   */
  dragOut?: Prop<boolean>;
  /** Which rows take drops from a `dragOut` list: all (`true`, the default
   * with `onDrop`), or these. */
  dropRows?: Prop<boolean | readonly number[]>;
  /** Rows were dropped on row `row`, dragged from the list whose node id is
   * `source` (compare it with the `id` of the list's node). */
  onDrop?: (row: number, source: number) => void;
}

/** One column of a `table`. */
export interface Column {
  /** What `onSort`, `sort` and `onColumnsChange` call it. */
  key: string;
  title: string;
  /** Its width in pixels; with `grow`, the least it takes. */
  width: number;
  /** The narrowest the user can drag it (at least 24). */
  minWidth?: number;
  /** Takes this share of the room left over (a title column: 1). */
  grow?: number;
  /** How its title sits; give its cells' labels the same `align`. */
  align?: "left" | "center" | "right";
  /** Its title can be clicked to sort by it (`onSort`). */
  sortable?: boolean;
}

/** Which column a table is sorted by, and which way: the header shows an arrow. */
export interface Sort {
  key: string;
  dir: "asc" | "desc";
}

export interface TableProps extends VirtualListProps {
  /** The columns, left to right: each row's children go into them in order. */
  columns: Prop<readonly Column[]>;
  /** Which column it's sorted by, and which way: shown as an arrow in its title. */
  sort?: Prop<Sort | undefined>;
  /** A sortable column's title was clicked: the app sorts its rows (`nextSort` helps). */
  onSort?: (key: string) => void;
  /** The user finished dragging a column's edge: every column's width, by key. */
  onColumnsChange?: (widths: Record<string, number>) => void;
}

/** A prop's value now. */
function read<T>(p: Prop<T>): T {
  return typeof p === "function" ? (p as () => T)() : p;
}

/** Row indexes as the sorted, merged `[first, last]` ranges the compositor takes. */
export function toRanges(rows: readonly number[]): [number, number][] {
  const sorted = [...new Set(rows.filter((r) => Number.isInteger(r) && r >= 0))].sort((a, b) => a - b);
  const out: [number, number][] = [];
  for (const r of sorted) {
    const last = out[out.length - 1];
    if (last && r === last[1] + 1) last[1] = r;
    else out.push([r, r]);
  }
  return out;
}

/** The row indexes in ranges from the compositor, in order (malformed ones left out). */
export function fromRanges(value: unknown): number[] {
  if (!Array.isArray(value)) return [];
  const rows: number[] = [];
  for (const r of value) {
    if (!Array.isArray(r) || r.length !== 2 || !r.every((n) => Number.isInteger(n) && n >= 0) || r[0] > r[1]) continue;
    for (let i = r[0] as number; i <= (r[1] as number); i++) rows.push(i);
  }
  return rows;
}

/** The sort after clicking column `key`: the other way if it's sorted by it already, else ascending. */
export function nextSort(now: Sort | undefined, key: string): Sort {
  return now?.key === key ? { key, dir: now.dir === "asc" ? "desc" : "asc" } : { key, dir: "asc" };
}

/** A `reorder` event's `[from, to]`, passed on if it's two row indexes. */
function reordered(value: unknown, onReorder: (from: number, to: number) => void) {
  if (!Array.isArray(value) || value.length !== 2 || !value.every((n) => Number.isInteger(n) && n >= 0)) {
    logError("a reorder event without [from, to]:", value);
    return;
  }
  onReorder(value[0] as number, value[1] as number);
}

/** An `expand` event's `[row, open]`, passed on if it's that. */
function expanded(value: unknown, onExpand: (row: number, open: boolean) => void) {
  if (!Array.isArray(value) || value.length !== 2 || !Number.isInteger(value[0]) || value[0] < 0 || typeof value[1] !== "boolean") {
    logError("an expand event without [row, open]:", value);
    return;
  }
  onExpand(value[0] as number, value[1]);
}

/** A `drag_drop` event's `{target}`, passed on if it's a name or null. */
function droppedOn(value: unknown, onDragDrop: (target: string | null) => void) {
  const target = typeof value === "object" && value !== null && "target" in value ? value.target : undefined;
  if (target !== null && typeof target !== "string") {
    logError("a drag_drop event without {target}:", value);
    return;
  }
  onDragDrop(target);
}

/** A `drop` event's `{row, source}`, passed on if it's that. */
function dropped(value: unknown, onDrop: (row: number, source: number) => void) {
  const v = value as { row?: unknown; source?: unknown } | null;
  if (typeof v !== "object" || v === null || !Number.isInteger(v.row) || !Number.isInteger(v.source)) {
    logError("a drop event without {row, source}:", value);
    return;
  }
  onDrop(v.row as number, v.source as number);
}

/**
 * A long list that only has nodes for the rows on screen: the compositor says
 * which rows are visible as the user scrolls, and `render(index)` makes each one
 * as it appears; rows that scroll away are destroyed.
 */
/**
 * Scrolls, and focuses, the virtual list it's given to as `control`:
 * `const pages = listControl(); virtualList({ control: pages, ... }); ... pages.scrollTo(4)`.
 * Each call is sent, even when it repeats the last one. Calls made before the
 * list exists are kept (the last scroll, and focus) and sent once it does.
 */
export interface ListControl {
  /** Scroll so that row `row` is at the top, or as near as the list's length
   * allows. It's done once the list is laid out, so a list just made, or given a
   * new row height, scrolls to it too. The rows it shows are made in the same
   * commit, so the list doesn't show blank while the compositor says which. */
  scrollTo(row: number): void;
  /** Take the keyboard focus (a list with a selection or `scrollKeys`, in the
   * frontmost window). */
  focus(): void;
}

class ListCtl implements ListControl {
  private target: { w: Win; id: number; ahead: (row: number) => void } | null = null;
  // Asked for before the list existed (an effect above it in the same view,
  // say): the latest scroll and focus, sent when it's attached.
  private early: Record<string, unknown> = {};
  scrollTo(row: number) {
    if (!Number.isInteger(row) || row < 0) return;
    this.send({ scroll_to_row: row });
    this.target?.ahead(row);
  }
  focus() {
    this.send({ focus: true });
  }
  [ATTACH](w: Win, id: number, ahead: (row: number) => void) {
    this.target = { w, id, ahead };
    const early = this.early;
    this.early = {};
    if (Object.keys(early).length > 0) this.send(early);
  }
  private send(props: Record<string, unknown>) {
    if (this.target) this.target.w.send({ op: "set", id: this.target.id, props });
    else Object.assign(this.early, props);
  }
}

export function listControl(): ListControl {
  return new ListCtl();
}

export function virtualList(props: VirtualListProps, render: (index: number) => UiNode): UiNode {
  const w = win();
  const { rowHeight, overscan = 3, onReorder, reorderable = true, selected, onSelectionChange, onActivate, onExpand, onDrop, dropRows, onVisibleRows, control, contentWidth, ...rest } = props;
  const { columns, onColumnsChange, onSort, ...others } = rest as Partial<TableProps>;
  type Row = { node: UiNode; dispose: () => void };
  const rows = new Map<number, Row>();
  /** The selection the compositor shows, as JSON ranges ("" until known). */
  let shown = "";
  const list = node("vlist", {
    ...others,
    row_height: rowHeight,
    ...(contentWidth !== undefined ? { content_width: contentWidth } : {}),
    ...(onReorder ? { reorder: reorderable, onReorder: (value: unknown) => reordered(value, onReorder) } : {}),
    ...(onDrop ? { drop_rows: dropRows ?? true, onDrop: (value: unknown) => dropped(value, onDrop) } : {}),
    // Selection events always come, so what the compositor shows is known.
    onSelectionChange: (value: unknown) => {
      const rows = fromRanges(value);
      shown = JSON.stringify(toRanges(rows));
      onSelectionChange?.(rows);
    },
    ...(onActivate
      ? { onActivate: (value: unknown) => (Number.isInteger(value) && (value as number) >= 0 ? onActivate(value as number) : logError("an activate event without a row:", value)) }
      : {}),
    ...(onExpand ? { onExpand: (value: unknown) => expanded(value, onExpand) } : {}),
    ...(columns !== undefined
      ? {
          columns: () =>
            read(columns).map(({ minWidth, ...c }) => (minWidth === undefined ? c : { ...c, min_width: minWidth })),
        }
      : {}),
    ...(onSort
      ? { onSort: (value: unknown) => (typeof value === "string" ? onSort(value) : logError("a sort event without a column:", value)) }
      : {}),
    ...(onColumnsChange
      ? {
          onColumnsChange: (value: unknown) => {
            if (typeof value !== "object" || value === null) return logError("a columns event without widths:", value);
            const widths = Object.fromEntries(Object.entries(value).filter(([, v]) => typeof v === "number"));
            onColumnsChange(widths as Record<string, number>);
          },
        }
      : {}),
    onRange: (value: unknown) => {
      const [first, last, atEnd] = value as [number, number, boolean?];
      shows = last - first;
      onVisibleRows?.(first, last, atEnd === true);
      make(first - overscan, last + overscan, true);
    },
  });
  /** How many rows past the first the list last showed, or -1 before it said. */
  let shows = -1;
  /** Make rows `from` to `to` that aren't made yet, and with `drop`, destroy the rest. */
  function make(from: number, to: number, drop: boolean) {
    const count = untrack(() => (typeof props.count === "function" ? props.count() : props.count));
    from = Math.max(0, from);
    to = Math.min(count - 1, to);
    const previous = building;
    building = w;
    try {
      if (drop) {
        for (const [i, row] of rows) {
          if (i < from || i > to) {
            row.dispose();
            w.send({ op: "destroy", id: row.node.id });
            rows.delete(i);
          }
        }
      }
      for (let i = from; i <= to; i++) {
        if (rows.has(i)) continue;
        const row = root((dispose) => ({ node: render(i), dispose }));
        w.send({ op: "set", id: row.node.id, props: { index: i } });
        w.send({ op: "insert", parent: list.id, child: row.node.id, index: 0 });
        rows.set(i, row);
      }
    } finally {
      building = previous;
    }
  }
  /** Scrolled to `row` from code: make the rows it will show (as many as last
   * showed; near the end, the list stops short of putting `row` at the top).
   * Rows that leave the view go when the compositor says which show. */
  const ahead = (row: number) => {
    if (shows < 0) return;
    const count = untrack(() => (typeof props.count === "function" ? props.count() : props.count));
    const top = Math.max(0, Math.min(row, count - 1 - shows));
    make(top - overscan, top + shows + overscan, false);
  };
  // The app's selection goes to the compositor when it differs from what's
  // shown there: an app setting the rows it was just told sends nothing, and
  // one that puts the selection back to what it was sends it again.
  if (selected !== undefined) {
    effect(() => {
      const ranges = toRanges(read(selected));
      const json = JSON.stringify(ranges);
      if (json === shown) return;
      shown = json;
      w.send({ op: "set", id: list.id, props: { selected: ranges } });
    });
  }
  if (control instanceof ListCtl) control[ATTACH](w, list.id, ahead);
  // Rows are roots of their own, so they go with the list: their effects would
  // otherwise go on updating nodes destroyed along with it.
  onCleanup(() => {
    for (const row of rows.values()) row.dispose();
    rows.clear();
  });
  return list;
}

export interface ListStatusProps extends StackProps {
  /** The list's rows are on their way, such as a live query's first result
   * (`db.live(...).loading`): it says "Loading…". */
  loading: Prop<boolean>;
  /** Once loaded, why the list has no rows ("No mail yet."), or "" while it
   * has some. */
  empty?: Prop<string>;
}

/**
 * What a list shows in place of rows: "Loading…" while they're on their way,
 * then why there are none, so a list still waiting for its query doesn't look
 * empty. Put it beside the list. It hides itself when there's nothing to say,
 * so give `empty` as a function that gives "" while the list has rows.
 */
export function listStatus(props: ListStatusProps): UiNode {
  const { loading, empty = "", hidden, ...rest } = props;
  const text = () => (read(loading) ? "Loading…" : read(empty));
  // In a stack of its own, so it can be padded to line up with the rows.
  return hstack(
    { ...rest, hidden: () => text() === "" || (hidden !== undefined && read(hidden)) },
    label({ text, color: "$muted" }),
  );
}

/**
 * A table: a virtual list with a header of columns. The compositor draws the
 * header, lays each row's children out into the columns in order (render a
 * row as an `hstack` of one node per column), lets the user drag a column's
 * edge to resize it, and reports clicks on sortable titles in `onSort`.
 */
export function table(props: TableProps, render: (index: number) => UiNode): UiNode {
  return virtualList(props, render);
}

/**
 * A column with one row per item, kept in step with `items`: rows are matched by
 * `key`, so an item that stays keeps its row (its accessor gives the new value),
 * new items get new rows, and rows for items that left are destroyed along with
 * their effects.
 */
/** The props of a group's transform, which a `transition` can move, as it can its `opacity`. */
export type TransformProp = "rotate" | "scale" | "scale_x" | "scale_y" | "skew_x" | "skew_y" | "origin_x" | "origin_y" | "opacity";

export interface GroupProps extends Common {
  /** Clip the children to the group's box. */
  clip?: Prop<boolean>;
  /**
   * Turn the group and everything in it, in degrees clockwise, about its
   * `origin_x`, `origin_y`. Layout doesn't see transforms: the group takes the
   * room it would upright, as with CSS transforms. Text in a transformed group
   * is drawn from its glyphs' outlines, so it stays sharp at any angle or scale.
   */
  rotate?: Prop<number>;
  /** Scale the group and everything in it, both ways; `scale_x` and `scale_y` on top of it. */
  scale?: Prop<number>;
  /** Scale it across, on top of `scale`. */
  scale_x?: Prop<number>;
  /** Scale it up and down, on top of `scale`. */
  scale_y?: Prop<number>;
  /** Slant the group, in degrees: `skew_x` leans its verticals, `skew_y` its horizontals. */
  skew_x?: Prop<number>;
  /** Slant its horizontals, in degrees. */
  skew_y?: Prop<number>;
  /** The point it turns and scales about, as a fraction of its size: the middle (0.5) unless set. */
  origin_x?: Prop<number>;
  /** The point it turns and scales about, down from its top, as a fraction of its height (0.5 unless set). */
  origin_y?: Prop<number>;
  /**
   * Fade the group, 0 to 1, as one thing: what overlaps in it doesn't show
   * through itself. A group with this or any effect below is drawn into a
   * texture first, kept until something in it changes.
   */
  opacity?: Prop<number>;
  /** Show the group only inside this shape: SVG path data, from the group's top left. */
  clip_path?: Prop<string | null>;
  /** What's inside a `clip_path` that crosses itself: `nonzero` unless set. */
  clip_rule?: Prop<"nonzero" | "evenodd">;
  /**
   * Make the group's first child its mask, which isn't drawn: the rest show as
   * much as it's opaque (`alpha`), or as it's light (`luminance`).
   */
  mask?: Prop<"none" | "alpha" | "luminance">;
  /**
   * Mix the group's colours with what's under it, as CSS's `mix-blend-mode`:
   * with what's drawn before it in the nearest group with an effect, canvas or
   * window. That's drawn into a texture too, so a canvas is cheaper to blend in
   * than a whole window.
   */
  blend?: Prop<"normal" | "multiply" | "screen" | "overlay" | "darken" | "lighten">;
  /** With `object`: a corner's handle keeps its shape, unless the key that constrains a drag is held. */
  keep_shape?: Prop<boolean>;
}

/** Children placed by their own `x` and `y` (from the group's top left), drawn
 * in order: later ones on top. */
export function group(props: GroupProps, ...children: UiNode[]): UiNode {
  return node("group", { ...props }, children);
}

/** `thing`, an object with an `object` name, placed on a {@link richText}'s pages from
 * `to`: its own `x` and `y` are from there. Pinned to a paragraph, it goes where that does. */
export function pinned(to: Prop<Pin>, thing: UiNode): UiNode {
  return node("group", { anchor: to }, [thing]);
}

/** Where a canvas looks: the document point at its top left, and the zoom. */
export interface CanvasView {
  x: number;
  y: number;
  zoom: number;
}

/** How a canvas with `edit` is edited. */
export interface CanvasEdit {
  /** Edges snap to lines this far apart, in document units, and arrow keys go by it. */
  readonly grid?: number;
  /** Lines to snap to, shown over the canvas: down at each `x`, across at each `y`. */
  readonly guides?: { readonly x?: readonly number[]; readonly y?: readonly number[] };
  /** Whether objects snap to each other's edges and centres (they do unless this is false). */
  readonly snap?: boolean;
  /** Hear a drag as it goes too, at most every 50 ms, as `onEdit` with `phase: "move"`. */
  readonly live?: boolean;
}

/** An object's props an edit changed, with their new values: only those that did. */
export interface ObjectChange {
  /** Its `object` name. */
  readonly object: string;
  readonly x?: number;
  readonly y?: number;
  readonly w?: number;
  readonly h?: number;
  readonly scale_x?: number;
  readonly scale_y?: number;
  readonly rotate?: number;
  /** Path data: its path's points were moved (the object's own, or the first path in it). */
  readonly d?: string;
  /** On a {@link richText}'s pages, where it could be pinned now. */
  readonly on?: PlaceOn;
}

/** The user changed objects on a canvas. */
export interface CanvasEditEvent {
  /** `end`: it's done. With `live`, `move` while a drag goes on, and `cancel` if it's put back. */
  readonly phase: "end" | "move" | "cancel";
  readonly by: "move" | "scale" | "rotate" | "points";
  /** Copies were dragged (Alt, unless the user's keymap says otherwise): make a
   * new object of each in `changes`, with these props, and leave the ones named
   * as they are. Select the copies, as the user goes on with them. */
  readonly duplicate?: boolean;
  readonly changes: readonly ObjectChange[];
}

export interface CanvasProps extends Common {
  /**
   * Let the user edit what's on it: the children with an `object` name. A click
   * selects one by its true shape (Shift adds to them), and a drag moves what's
   * selected or, by its handles, scales or turns it. Shift constrains a drag and
   * Alt drags a copy, unless the user's keymap has other keys for them. A double click on a path, or
   * Enter, shows its points to drag. The keyboard does the same: Tab goes from one
   * to the next, arrows move (Shift further), Alt and arrows resize, `[` and `]`
   * turn, and Escape cancels a drag or lets go. The compositor does it all, so it
   * keeps up with the pointer, and `onEdit` hears each finished change once.
   */
  edit?: Prop<boolean | CanvasEdit>;
  /** The names of the objects selected. The user changes them without asking, and `onObjects` hears. */
  selected?: Prop<readonly string[]>;
  /** The name of the object whose path's points are shown to edit, if any; `onPoints` hears the user change it. */
  points?: Prop<string | null>;
  /** The user selected other objects: these. */
  onObjects?: (selected: string[]) => void;
  /**
   * The user changed objects. Set these props on them, in the order heard: until
   * the app does, what's shown is only the compositor's, and goes back. Each
   * `end` is one step to undo.
   */
  onEdit?: (e: CanvasEditEvent) => void;
  /** On a {@link richText}'s pages: where each object selected could be pinned, by name. */
  onPlaces?: (places: Readonly<Record<string, PlaceOn>>) => void;
  /** The words of object `name`, a {@link richText} in it, were opened to type in, or
   * closed (null). They're still open while a toolbar is used. */
  onTyping?: (name: string | null) => void;
  /** The user opened object `name`'s path to edit its points, or closed it (null). */
  onPoints?: (name: string | null) => void;
  /**
   * Where it looks. Setting it moves the view there; the pointer moves it on
   * from there without asking, and `onView` hears where to.
   */
  view?: Prop<CanvasView>;
  /** How far it zooms out and in: 0.1 and 32 unless set. */
  zoom_min?: Prop<number>;
  /** How far it zooms in (32 unless set). */
  zoom_max?: Prop<number>;
  /**
   * How large what's on it is, `[w, h]` from its origin: it scrolls as far as the edges
   * of that and no further.
   */
  bounds?: Prop<readonly [number, number]>;
  /**
   * Canvases in a window with the same `link_x` scroll sideways as one, whichever the
   * pointer's over: a spreadsheet's column letters over its cells. Each hears its own
   * `onView`. A `view` the app sets moves only the canvas it's set on.
   */
  link_x?: Prop<string>;
  /** As `link_x`, up and down: row numbers beside cells. */
  link_y?: Prop<string>;
  /**
   * The hand tool: a drag anywhere on it moves the view, and nothing on it hears the
   * press, or is selected by it with `edit`. Turned off mid-drag, the drag ends. For
   * a key that pans while it's held, turn it on and off from an action's `hold`.
   */
  pan?: Prop<boolean>;
  /**
   * A page `[w, h]` in document units, shown scaled to fit and centred (a
   * slide), clipped to it. A canvas with a page doesn't pan or zoom; `null`
   * takes the page away.
   */
  page?: Prop<readonly [number, number] | null>;
  /** The view moved: scrolled, pinched or Ctrl+scrolled. */
  onView?: (view: CanvasView) => void;
  /** Focuses and scrolls it from code: a {@link canvasControl}. */
  control?: Pick<CanvasControl, "focus">;
}

/** A pannable, zoomable area with document coordinates of its own, for
 * drawings and slides. Children aren't laid out: each places itself with `x`
 * and `y` in the document (logical px at zoom 1), and may be a transformed
 * group. Scrolling pans it; pinching and Ctrl+scroll zoom about the pointer.
 * The compositor does both, so they stay smooth whatever the app is doing.
 * Text in it is drawn from its glyphs' outlines when zoomed, so it stays sharp. */
export function canvas(props: CanvasProps, ...children: UiNode[]): UiNode {
  const { control, ...rest } = props;
  const n = node("canvas", rest, children);
  if (control instanceof Control) control[ATTACH](win(), n.id);
  return n;
}

/** A column with a row for each item, made by `render` and kept by `key`: an
 * item whose key stays keeps its row (its signal follows the item), new keys
 * get new rows, and rows of gone keys are destroyed. */
export function each<T>(
  items: () => T[],
  key: (item: T) => string,
  render: (item: () => T) => UiNode,
  props: StackProps = {},
): UiNode {
  return keyed(vstack(props), items, key, render);
}

/** A row with a child for each item, as {@link each} keeps them: tags, say, or
 * with `wrap: true` as many lines of them as they need. */
export function eachInRow<T>(
  items: () => T[],
  key: (item: T) => string,
  render: (item: () => T) => UiNode,
  props: StackProps = {},
): UiNode {
  return keyed(hstack(props), items, key, render);
}

/** A group with a child for each item, as {@link each} keeps them, drawn in the
 * items' order: a later item's node is on top. Moving an item later in the list
 * raises its node, which keeps its id, props and any transition under way (a
 * card raised as it slides to a new pile). Each child places itself with `x`
 * and `y`. */
export function layers<T>(
  items: () => T[],
  key: (item: T) => string,
  render: (item: () => T) => UiNode,
  props: GroupProps = {},
): UiNode {
  return keyed(group(props), items, key, render);
}

/** A canvas with a child for each item, as {@link layers} keeps them: a later
 * item's node is on top, and each places itself in the document. Use it, not a
 * group of `layers` in a {@link canvas}, for a drawing of many things: the canvas
 * draws, and finds under the pointer, only those of its own children that are in
 * view, so a group in it has to say how far what it holds reaches. */
export function canvasEach<T>(
  items: () => T[],
  key: (item: T) => string,
  render: (item: () => T) => UiNode,
  props: CanvasProps = {},
): UiNode {
  return keyed(canvas(props), items, key, render);
}

function keyed<T>(list: UiNode, items: () => T[], key: (item: T) => string, render: (item: () => T) => UiNode): UiNode {
  const w = win();
  type Row = { node: UiNode; set: (item: T) => void; dispose: () => void };
  const rows = new Map<string, Row>();
  let order: string[] = [];
  effect(() => {
    const now = items();
    untrack(() => {
      const previous = building;
      building = w;
      try {
        const keys = now.map(key);
        now.forEach((item, i) => {
          const row = rows.get(keys[i]);
          if (row) row.set(item);
          else
            rows.set(
              keys[i],
              root((dispose) => {
                const [get, set] = signal(item, () => false);
                return { node: render(get), set, dispose };
              }),
            );
        });
        const keep = new Set(keys);
        for (const [k, row] of rows) {
          if (keep.has(k)) continue;
          row.dispose();
          w.send({ op: "destroy", id: row.node.id });
          rows.delete(k);
        }
        // Those that stay are where they were, unless they've changed places. Then the
        // new ones go in between, first to last, so each is put where it ends up. If
        // any changed places, every row is inserted in order (insert moves a node).
        const had = new Set(order);
        const stayed = order.filter((k) => keep.has(k));
        let i = 0;
        const placed = keys.every((k) => !had.has(k) || k === stayed[i++]);
        keys.forEach((k, index) => {
          if (!placed || !had.has(k)) w.send({ op: "insert", parent: list.id, child: rows.get(k)!.node.id, index });
        });
        order = keys;
      } finally {
        building = previous;
      }
    });
  });
  return list;
}

export interface WindowOptions {
  /** What the title bar and lists of windows call it. A function makes it follow
   * signals (the document it shows, say). */
  title: Prop<string>;
  /** Content size in logical pixels. */
  width?: number;
  height?: number;
  /**
   * The app's style sheet: CSS-like rules for colours and fonts, over the system's,
   * inside this window. Import it from a file: `import style from "./style.css"`.
   * As in a browser, a mistake leaves out only what it's in (a declaration, or a
   * rule with a bad selector) and the rest applies; each is logged as a warning,
   * saying where it is.
   *
   * A function of signals restyles the window whenever it changes, as if it had
   * opened with the new sheet: a tight or comfortable spacing setting, say, that
   * adds `:root { --control-pad-x: 6px; --control-pad-y: 2px }`.
   */
  style?: string | (() => string);
  /**
   * Called when the user closes the window (its button, or the keys for it) or
   * quits the app, which asks every window. Return nothing to let it close;
   * `false` to hold on to it while you see to something (ask about unsaved
   * changes, say), then `close()` it yourself if it's to close; or `"refuse"` to
   * keep it. An app that doesn't answer within a second (the setting
   * `window.close_grace_ms`) has its window closed for it, so don't do slow work
   * here: hold on, and do it after.
   */
  onClose?: () => boolean | "refuse" | void;
  /**
   * The app's own items in the menu behind the button at the title bar's right
   * end, after the About item every window has (which shows the app's version,
   * from its package.json). A function makes them follow signals.
   */
  menu?: Prop<readonly MenuItem[]>;
  /** Called with a label in `menu` when the user chooses it. */
  onMenu?: (item: string) => void;
  /**
   * What the app does, by name. The system asks for one when its keys are pressed,
   * wherever the focus is, and when it's chosen from a menu; `undo`, `copy` and the
   * other editing actions go to the focused text field first, and come here if it
   * has no use for them. A function makes them follow signals (`enabled`, say).
   */
  actions?: Prop<readonly AppAction[]>;
  /**
   * A floating window: no title bar, centred near the top, above the others,
   * and hidden until it's shown. Only the assistant's is shown, by the launch
   * key (Command-Space), with its first text field focused; Escape, the key
   * again or a press elsewhere hides it. `onShown` and `onHidden` hear both.
   */
  floating?: boolean;
  /**
   * Keep the window above every other, under the top bar, menus and prompts: a
   * magnifier, say. It's never the active window, so keys, and what acts on the
   * active window, go to the topmost of the others: give it buttons, not
   * shortcuts or text fields.
   */
  onTop?: boolean;
  /** The window was shown again: a floating one by the launch key, or one restored. */
  onShown?: () => void;
  /** The window was hidden: a floating one put away, or one minimized. */
  onHidden?: () => void;
  /**
   * A desktop widget: no title bar or edges, on the desktop under every other
   * window and on every workspace, dragged by any part that isn't a control.
   * It opens at `x`, `y` if given (kept on the screen), else where the system
   * puts new widgets; `onMoved` hears where it is then, and after each drag.
   * Most apps don't open these themselves: `widgetHost` does it for them.
   */
  widget?: { x?: number; y?: number };
  /**
   * What the window is showing (a document's id, a page's address), as JSON the
   * app can show it from again, or undefined for nothing. When the desktop or the
   * device restarts, the app is started again and gets it from `windowsKept`.
   * It's called again as the signals it reads change. At most 8 KB; not for
   * anything secret, as it's written to disk.
   */
  keep?: () => unknown;
  /**
   * The window fills the screen now, or no longer does: the app asked
   * (`AppWindow.setFullScreen`), or the user pressed Escape or went to something else.
   */
  onFullScreen?: (on: boolean) => void;
  /**
   * While the window fills the screen: the pointer hid, having lain still for a
   * few seconds, or is back. Hide and show controls with it.
   */
  onPointer?: (shown: boolean) => void;
  /** A widget's top left corner, as it opened and whenever it's dragged. */
  onMoved?: (x: number, y: number) => void;
}

export interface AppWindow {
  /** The compositor's id for the window. */
  readonly id: number;
  /** The content area's size, following resizes. */
  size(): { width: number; height: number };
  /** Close the window and stop its effects. */
  close(): void;
  /** Resolves when the window has closed, by either side. */
  readonly closed: Promise<void>;
  /**
   * Bring the window forward, with the keyboard (a document opened again that it
   * already shows, say). Only while one of the app's windows is on top, or just
   * after the user pressed a key or clicked, so an app behind can't take the
   * keyboard: resolves to whether it was raised.
   */
  raise(): Promise<boolean>;
  /**
   * Have the window fill the whole screen, with no title bar or top bar, or put it
   * back. Only while it's on top and just after the user pressed a key or clicked in
   * it. The user leaves with Escape, which the app doesn't hear; `onFullScreen` hears
   * each change. Resolves to whether it fills the screen (false on a system that can't).
   */
  setFullScreen(on: boolean): Promise<boolean>;
  /**
   * Restyle the window with `css` in place of its sheet (null for the system's
   * alone). Resolves to the sheet's mistakes, each also logged as a warning.
   * A function `style` option does this for you as it changes.
   */
  setStyle(css: string | null): Promise<StyleError[]>;
  /**
   * Write `canvas`, one of this window's, as an SVG, PDF, JPEG or PNG file drawn as it is on
   * screen: its `page` if it has one, else all that's on it, whatever its view
   * shows and even if it's hidden. Several make a PDF with a page each, and a
   * `richText` one with all its pages. The file
   * is a blob in db for a document to refer to (`{"$blob": blob}`, which keeps
   * it); `left_out` says what it couldn't hold.
   *
   * With `sheets`, a PDF has those instead of a page each: the pages, by number from
   * 0, are placed on them at their own size, turned by quarters, as often as you like.
   * That's how to print ten business cards to a sheet, or a card that folds.
   *
   * A JPEG or a PNG has a pixel for each of the canvas's own, at most 4096 each way: give it a
   * `page` the size the picture is to be.
   */
  exportCanvas(canvas: UiNode | readonly UiNode[], options: { format: ExportFormat; title?: string; sheets?: readonly ExportSheet[] }): Promise<ExportCanvasResult>;
}

function logStyleErrors(errors: readonly StyleError[]) {
  for (const e of errors) logWarn(`style: left out line ${e.line}, column ${e.col}: ${e.message}`);
}

/** Restyle a window with `style` each time it changes from `sent`. */
function followStyle(style: () => string, sent: string, setStyle: (css: string) => Promise<unknown>) {
  let last = sent;
  effect(() => {
    const css = style();
    if (css === last) return;
    last = css;
    setStyle(css).catch((e: Error) => logError("set_style failed:", e));
  });
}

/** Retitle window `w` each time `title` changes from `sent`. */
function followTitle(w: Win, title: () => string, sent: string) {
  let last = sent;
  effect(() => {
    const now = title();
    if (now === last) return;
    last = now;
    w.send({ op: "set", id: CONTENT, props: { title: now } });
  });
}

/** Keep what `keep` returns with window `w`, each time it changes. */
function followKeep(w: Win, keep: () => unknown) {
  let last: string | null = null;
  effect(() => {
    const state = JSON.stringify(keep()) ?? null;
    if (state === last) return;
    last = state;
    const params: KeepWindowParams = { window: w.id, state };
    // Refused (too long, or by an older system), it isn't there after a restart.
    request("compositor", "keep_window", params).catch(() => {});
  });
}

/**
 * What the app's windows were showing (`WindowOptions.keep`) before a restart of
 * the desktop or the device, in the order they were opened, with undefined for one
 * that kept nothing. Empty when the user starts the app, and the second time it's
 * asked. Windows go back to their places in the order they open, so open them in
 * this one. The app needs `service:session`.
 */
export async function windowsKept(): Promise<unknown[]> {
  try {
    const { windows } = await request<KeptResult>("session", "kept");
    return windows.map((state) => (state == null ? undefined : (JSON.parse(state) as unknown)));
  } catch {
    // No session (run by hand), or an older one: it starts afresh.
    return [];
  }
}

/** Say what actions node `id` does, following them if they're a function, and run
 * each as it's asked for. */
function declare(w: Win, id: number, actions: Prop<readonly AppAction[]>) {
  let now: readonly AppAction[] = [];
  let last = "";
  // What's held now, by its action's name, as it was when it began: it ends though
  // the action is off, or gone, by then.
  const held = new Map<string, (held: boolean) => void>();
  const letGo = (id: string) => {
    const hold = held.get(id);
    held.delete(id);
    hold?.(false);
  };
  w.on(id, "action", (value) => {
    const { id: asked, phase } = (value ?? {}) as { id?: unknown; phase?: unknown };
    if (phase === "end") return letGo(String(asked));
    const action = now.find((a) => a.id === asked);
    // One turned off since it was asked for isn't run.
    if (!action || action.enabled === false) return;
    if (action.run) return action.run();
    if (phase !== "begin" || held.has(action.id)) return;
    held.set(action.id, action.hold);
    action.hold(true);
  });
  // The dialog or window went, so no more events come.
  onCleanup(() => [...held.keys()].forEach(letGo));
  effect(() => {
    now = typeof actions === "function" ? actions() : actions;
    const shown = now.map(({ id, label, enabled, hold }) => ({ id, label, enabled, held: hold ? true : undefined }));
    const seen = JSON.stringify(shown);
    if (seen === last) return;
    last = seen;
    w.send({ op: "set", id, props: { actions: JSON.parse(seen) } });
  });
}

/** Put `options.menu` in window `w`'s app menu, following it if it's a function. */
function appMenu(w: Win, options: WindowOptions) {
  const { menu, onMenu } = options;
  if (onMenu) w.on(CONTENT, "menu", (item) => onMenu(String(item)));
  if (menu === undefined) return;
  let last = "";
  effect(() => {
    const items = typeof menu === "function" ? menu() : menu;
    const seen = JSON.stringify(items);
    if (seen === last) return;
    last = seen;
    w.send({ op: "set", id: CONTENT, props: { app_menu: items } });
  });
}

/** `open_window`'s params for a widget opened at `at`. */
function widgetParams(at: WindowOptions["widget"]): { widget?: true; x?: number; y?: number } {
  if (!at) return {};
  const whole = (n: number | undefined) => (n === undefined || !Number.isFinite(n) ? undefined : Math.round(n));
  const x = whole(at.x);
  const y = whole(at.y);
  return { widget: true, ...(x === undefined ? {} : { x }), ...(y === undefined ? {} : { y }) };
}

/** Open a window and build its content with `build`, once. */
export function openWindow(options: WindowOptions, build: () => UiNode): Promise<AppWindow> {
  return new Promise((resolve, reject) => {
    let w: Win | undefined;
    let dispose = () => {};
    let ended = () => {};
    const closed = new Promise<void>((r) => (ended = r));
    const [size, setSize] = signal({ width: options.width ?? 0, height: options.height ?? 0 });
    const { style, title } = options;
    const firstTitle = typeof title === "function" ? untrack(title) : title;
    const firstStyle = typeof style === "function" ? untrack(style) : style;
    const finish = () => {
      if (w) w.closed = true;
      dispose();
      ended();
    };
    const cancel = stream<WindowEvent>(
      "compositor",
      "open_window",
      { title: firstTitle, width: options.width, height: options.height, ...(firstStyle === undefined ? {} : { style: firstStyle }), ...(appId() === undefined ? {} : { app: appId() }), ...(options.floating ? { floating: true } : {}), ...(options.onTop ? { on_top: true } : {}), ...widgetParams(options.widget) },
      (event) => {
        if (event.kind === "opened") {
          logStyleErrors(event.style_errors ?? []);
          const opened = new Win(event.window);
          const setStyle = (css: string | null): Promise<StyleError[]> =>
            request<CheckStyleResult>("compositor", "set_style", { window: event.window, style: css }).then((r) => {
              const errors = r.errors ?? [];
              logStyleErrors(errors);
              return errors;
            });
          w = opened;
          setSize({ width: event.width, height: event.height });
          root((d) => {
            dispose = d;
            const previous = building;
            building = opened;
            try {
              const top = build();
              opened.send({ op: "insert", parent: CONTENT, child: top.id, index: 0 });
              if (options.actions !== undefined) declare(opened, CONTENT, options.actions);
              appMenu(opened, options);
              if (options.keep) followKeep(opened, options.keep);
              if (typeof title === "function") followTitle(opened, title, firstTitle);
              if (typeof style === "function") followStyle(style, firstStyle ?? "", setStyle);
            } finally {
              building = previous;
            }
          });
          const raise = () =>
            request<RaiseWindowResult>("compositor", "raise_window", { window: event.window }).then((r) => r.raised);
          const setFullScreen = (on: boolean) => {
            const params: FullScreenParams = { window: event.window, on };
            return request<FullScreenResult>("compositor", "full_screen", params).then(
              (r) => r.full_screen,
              () => false,
            );
          };
          const exportCanvas = (canvas: UiNode | readonly UiNode[], { format, title, sheets }: { format: ExportFormat; title?: string; sheets?: readonly ExportSheet[] }) => {
            // As it is now, with what was just changed: sent before the export is asked
            // for, even with a commit unanswered.
            opened.flush(true);
            const canvases = (Array.isArray(canvas) ? canvas : [canvas]).map((c: UiNode) => c.id);
            const params: ExportCanvasParams = { window: event.window, canvases, format, ...(title === undefined ? {} : { title }), ...(sheets?.length ? { sheets: [...sheets] } : {}) };
            return request<ExportCanvasResult>("compositor", "export_canvas", params, { timeoutMs: 120_000 });
          };
          resolve({ id: event.window, size, close, closed, setStyle, raise, setFullScreen, exportCanvas });
        } else if (event.kind === "event") {
          try {
            w?.handlers.get(event.node)?.get(event.event)?.(event.value);
          } catch (e) {
            logError(`a ${event.event} handler threw:`, e);
          }
        } else if (event.kind === "resized") {
          setSize({ width: event.width, height: event.height });
        } else if (event.kind === "shown") {
          options.onShown?.();
        } else if (event.kind === "hidden") {
          options.onHidden?.();
        } else if (event.kind === "moved") {
          options.onMoved?.(event.x, event.y);
        } else if (event.kind === "fullscreen") {
          options.onFullScreen?.(event.on);
        } else if (event.kind === "pointer") {
          options.onPointer?.(event.shown);
        } else if (event.kind === "close") {
          const answer = options.onClose?.();
          if (answer !== false && answer !== "refuse") return close();
          const params: AnswerCloseParams = { window: w!.id, answer: answer === false ? "holding" : "refuse" };
          // It's gone already if the answer came too late.
          request("compositor", "answer_close", params).catch((e) => logError("close:", e));
        }
      },
      (error) => {
        finish();
        if (!w) reject(error ?? new Error("the window closed before it opened"));
      },
    );
    function close() {
      finish();
      cancel();
    }
  });
}

/** Bring app `app` forward (its window raised, or the app launched if it has
 * none open) and hide the asking app's floating window. Only the assistant may. */
export function activateApp(app: string): Promise<void> {
  return request("compositor", "activate", { app }).then(() => undefined);
}

/** What the app of the window behind the asking app's floating one says it does
 * there. Only the assistant may ask. */
export function windowActions(): Promise<WindowActionsResult> {
  return request<WindowActionsResult>("compositor", "window_actions");
}

/** Hide the asking app's floating window and have window `window`'s app do
 * `action`, one of its {@link windowActions}. Only the assistant may. */
export function runAction(window: number, action: string): Promise<ActionDone> {
  return request<ActionDone>("compositor", "run_action", { window, action });
}

/** What's on the compositor's clipboard: its text, the document it came from,
 * and its other forms (`html`, `image`) if it has them. Needs `clipboard`. */
export function clipboard(): Promise<Clipboard> {
  return request("compositor", "get_clipboard");
}

/** Copy `text` (from document `doc`, if given), or an item in several forms:
 * `{text, html?, image?, doc?}`. A picture goes by a blob db already holds. */
export function setClipboard(item: string | Clipboard, doc?: string): Promise<void> {
  const params = typeof item === "string" ? (doc ? { text: item, doc } : { text: item }) : item;
  return request("compositor", "set_clipboard", params).then(() => undefined);
}

sdkCode(FROM, here());
