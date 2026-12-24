// The gradient editor: its kind, angle and middle, the colour space it blends
// in, and a bar of its stops. Press the bar to add one, drag them along it, and
// choose one to change its colour and place.

import { button, group, hstack, icon, label, layers, rect, select, signal, toggle, vstack, type UiNode } from "@idealos/sdk";
import { colorField, named, numberField } from "./fields.ts";
import {
  addHandle, angleOf, centreOf, colorAt, flipped, type Handle, handleAt, handles, isCircle, MOST_STOPS, moveHandle, removeHandle, type Rgba,
  type Span, spanOf, stretches, turned, withAngle, withCentre, withCircle, withHandles, withKind,
} from "./gradients.ts";
import type { Pickers } from "./pickers.ts";
import { type Color, type Gradient, parseColor, rgbaColor } from "./values.ts";

const KINDS = { Linear: "linear", Radial: "radial", Conic: "conic" } as const;
const SPACES: Record<string, string> = { sRGB: "", Oklab: "oklab", Oklch: "oklch" };
const nameIn = <T>(of: Record<string, T>, v: T) => Object.keys(of).find((k) => of[k] === v) ?? Object.keys(of)[0]!;

/** The bar's width, and the room at each end for half a stop. */
const BAR = 280;
const EDGE = 7;
const LINE = BAR - 2 * EDGE;
/** How near a press is to a stop to take hold of it, in px. */
const REACH = 8;
const DIAL = 46;

const hex = ([r, g, b, a]: Rgba) => {
  const c = rgbaColor(r, g, b, a);
  return c.type === "literal" ? c.text : "";
};

/** A written colour's bytes, its variables followed. */
export function bytesOf(pickers: Pickers): (c: Color) => Rgba {
  return (c) => {
    const s = pickers.shown(c);
    const is = s && parseColor(s.rgb + s.alpha);
    return is?.type === "literal" ? is.rgba : [128, 128, 128, 255];
  };
}

/** A gradient's colours in a strip `w` wide, left to right. `once`: one that
 * repeats fills it with what it repeats. */
export function strip(g: () => Gradient, w: number, h: number, pickers: Pickers, once = false): UiNode {
  const bytes = bytesOf(pickers);
  const all = () => {
    const span = spanOf(g());
    if (!span) return [];
    const hs = handles(g(), span);
    const end = (once && g().repeating && hs.at(-1)!.place) || span.to;
    // (Whole pixels, so two side by side leave no seam.)
    const px = (n: number) => Math.round((Math.min(n, end) / end) * w);
    return stretches(g(), hs, span, bytes)
      .filter((s) => px(s.to) > px(s.from))
      .map((s, i) => ({ i, x: px(s.from), w: px(s.to) - px(s.from), colors: s.colors.map(hex) }));
  };
  return layers(
    all,
    (s) => String(s.i),
    (s) => rect({ x: () => s().x, y: 0, w: () => s().w, h, gradient_angle: 90, gradient: () => s().colors }),
    { w, h, clip: true },
  );
}

/** A dial for an angle, up for 0: press or drag round it, or the arrow keys. */
function dial(angle: () => number, set: (deg: number) => void): UiNode {
  let before = 0;
  const at = () => {
    const a = (angle() / 180) * Math.PI;
    const far = DIAL / 2 - 8;
    return { x: DIAL / 2 + Math.sin(a) * far, y: DIAL / 2 - Math.cos(a) * far };
  };
  return group(
    {
      w: DIAL,
      h: DIAL,
      focusable: true,
      onTrack: (e) => {
        if (e.phase === "start") before = angle();
        if (e.phase === "cancel") return set(before);
        const deg = turned(Math.round((Math.atan2(e.x - e.w / 2, e.h / 2 - e.y) * 180) / Math.PI));
        // The eighths are easy to land on.
        const eighth = Math.round(deg / 45) * 45;
        set(turned(Math.abs(deg - eighth) <= 3 ? eighth : deg));
      },
      onKey: (e) => {
        const by = { ArrowUp: 1, ArrowRight: 1, ArrowDown: -1, ArrowLeft: -1 }[e.key];
        if (by) set(turned(angle() + by * (e.mods.shift ? 15 : 1)));
      },
    },
    rect({ x: 0, y: 0, w: DIAL, h: DIAL, radius: DIAL / 2, color: "$control", border_color: "$control-border", border_width: 1 }),
    rect({ x: DIAL / 2 - 1.5, y: DIAL / 2 - 1.5, w: 3, h: 3, radius: 1.5, color: "$muted" }),
    rect({ x: () => at().x - 4, y: () => at().y - 4, w: 8, h: 8, radius: 4, color: "$accent" }),
  );
}

export function gradientEditor(
  value: () => Gradient, write: (g: Gradient, dragging?: boolean) => Promise<boolean>, pickers: Pickers,
): UiNode {
  const bytes = bytesOf(pickers);
  // What's dragged is worked out from here, as the sheet follows a moment later.
  const [live, setLive] = signal<Gradient | null>(null);
  // The bar's scale stays put while a stop is dragged along it.
  const [scale, setScale] = signal<Span | null>(null);
  const g = () => live() ?? value();
  const span = () => scale() ?? spanOf(g());
  const stops = (): Handle[] => {
    const s = span();
    return s ? handles(g(), s) : [];
  };
  const [chosen, setChosen] = signal(0);
  const current = () => Math.min(chosen(), stops().length - 1);
  const set = (to: Gradient, dragging = false) => void write(to, dragging);
  const put = (hs: readonly Handle[] | null, dragging = false) => {
    const s = span();
    if (hs && s) set(withHandles(g(), hs, s), dragging);
  };
  const paint = (c: Color) => stops().map((h, i) => (i === current() ? { ...h, color: c } : h));

  let before: Gradient | null = null;
  const track = (e: { phase: string; x: number }) => {
    const s = span();
    if (!s) return;
    const done = () => {
      setLive(null);
      setScale(null);
    };
    if (e.phase === "cancel") {
      if (before) set(before, true);
      return done();
    }
    const place = Math.min(s.to, Math.max(0, ((e.x - EDGE) / LINE) * s.to));
    let hs = stops();
    if (e.phase === "start") {
      before = g();
      const found = handleAt(hs, place, (REACH / LINE) * s.to);
      if (found !== null) {
        setChosen(found);
        setScale(s);
        setLive(g());
        return;
      }
      if (hs.length >= MOST_STOPS) return;
      const [r, gr, b, a] = colorAt(stretches(g(), hs, s, bytes), place, g().space);
      const added = addHandle(hs, place, rgbaColor(r, gr, b, a));
      hs = added.handles;
      setChosen(added.index);
      setScale(s);
    } else if (e.phase === "move" && live()) hs = moveHandle(hs, current(), place);
    else return done();
    const to = withHandles(g(), hs, s);
    setLive(to);
    set(to, true);
  };
  const bar = group(
    {
      w: BAR,
      h: 34,
      focusable: true,
      hidden: () => span() === null,
      onTrack: track,
      onKey: (e) => {
        const by = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
        const h = stops()[current()];
        if (by && h) return put(moveHandle(stops(), current(), h.place + by * (e.mods.shift ? 10 : 1)), true);
        if (e.key === "Delete" || e.key === "Backspace") put(removeHandle(stops(), current()));
      },
    },
    group({ x: EDGE, y: 0, w: LINE, h: 20 }, strip(g, LINE, 20, pickers), rect({ x: 0, y: 0, w: LINE, h: 20, color: "transparent", border_color: "$control-border", border_width: 1 })),
    layers(
      () => stops().map((h, i) => ({ ...h, i })),
      (h) => String(h.i),
      (h) =>
        rect({
          x: () => EDGE + (h().place / (span()?.to ?? 1)) * LINE - (h().color ? 6 : 4),
          y: () => (h().color ? 15 : 18),
          w: () => (h().color ? 12 : 8),
          h: () => (h().color ? 17 : 8),
          radius: () => (h().color ? 3 : 4),
          color: () => {
            const c = h().color;
            return c ? hex(bytes(c)) : "$muted";
          },
          border_color: () => (h().i === current() ? "$accent" : "$control-border"),
          border_width: () => (h().i === current() ? 2 : 1),
        }),
      { x: 0, y: 0, w: BAR, h: 34 },
    ),
  );

  const centre = () => centreOf(g());
  const unit = () => ({ "%": "%", px: "px", deg: "°" })[span()?.unit ?? "%"];
  return vstack(
    { gap: 8 },
    hstack(
      { gap: 8, align: "center", wrap: true },
      select({
        options: Object.keys(KINDS),
        value: () => nameIn(KINDS, g().kind),
        onChange: (k) => set(withKind(g(), KINDS[k as keyof typeof KINDS])),
      }),
      hstack(
        { hidden: () => g().kind !== "radial" },
        select({ options: ["Ellipse", "Circle"], value: () => (isCircle(g()) ? "Circle" : "Ellipse"), onChange: (v) => set(withCircle(g(), v === "Circle")) }),
      ),
      named("Blend in", select({ options: Object.keys(SPACES), value: () => nameIn(SPACES, g().space === "srgb" ? "" : g().space), onChange: (v) => set({ ...g(), space: SPACES[v] ?? "" }) })),
      toggle({ label: "Repeat", checked: () => g().repeating, onChange: (repeating) => set({ ...g(), repeating }) }),
    ),
    hstack(
      { gap: 10, align: "center", wrap: true },
      hstack(
        { gap: 8, align: "center", hidden: () => angleOf(g()) === null },
        dial(() => angleOf(g()) ?? 0, (deg) => set(withAngle(g(), deg), true)),
        named(
          "Angle °",
          numberField({ value: () => angleOf(g()) ?? 0, set: (n, dragging) => set(withAngle(g(), n), dragging), step: 1 }),
        ),
      ),
      hstack(
        { gap: 8, align: "center", hidden: () => centre() === null },
        named("Centre X %", numberField({ value: () => centre()?.[0] ?? 50, set: (n, dragging) => set(withCentre(g(), n, centre()?.[1] ?? 50), dragging) })),
        named("Y %", numberField({ value: () => centre()?.[1] ?? 50, set: (n, dragging) => set(withCentre(g(), centre()?.[0] ?? 50, n), dragging) })),
      ),
    ),
    bar,
    label({ text: "Its stops are in units a bar can't show: change them as text.", size: 12, color: "$muted", hidden: () => span() !== null }),
    hstack(
      { gap: 8, align: "center", wrap: true, hidden: () => span() === null },
      hstack(
        { w: 190, hidden: () => stops()[current()]?.color === null },
        colorField({
          name: () => "",
          color: () => stops()[current()]?.color ?? null,
          set: (c, dragging) => put(paint(c), dragging),
          cancel: () => {
            const was = g();
            return () => set(was, true);
          },
          pickers,
        }),
      ),
      label({ text: "Halfway between its neighbours", size: 12, color: "$muted", hidden: () => stops()[current()]?.color !== null }),
      hstack(
        { gap: 4, align: "center" },
        label({ text: () => `At ${unit()}`, size: 11, color: "$muted" }),
        numberField({ value: () => stops()[current()]?.place ?? 0, set: (n, dragging) => put(moveHandle(stops(), current(), n), dragging) }),
      ),
      button({
        icon: "trash-2",
        class: "flat",
        size: 13,
        w: 24,
        h: 24,
        hidden: () => removeHandle(stops(), current()) === null,
        onClick: () => {
          put(removeHandle(stops(), current()));
          setChosen(Math.max(0, current() - 1));
        },
      }),
      button({ label: "Flip", onClick: () => put(flipped(stops())) }),
    ),
    hstack(
      { gap: 6, align: "center", hidden: () => span() === null || stops().length >= MOST_STOPS },
      icon({ name: "mouse-pointer-click", size: 12, color: "$muted" }),
      label({ text: "Press the bar to add a colour; drag one to move it.", size: 11, color: "$muted" }),
    ),
  );
}
