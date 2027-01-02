import { useRef } from "react";
import type { KeyboardEvent, PointerEvent, RefObject } from "react";

/** The narrowest and widest a panel goes, in pixels. styles.css keeps it to part of the window too. */
const LEAST = 240;
const MOST = 720;
/** How far an arrow key moves the edge. */
const STEP = 20;

interface Props {
  /** What's resized, in a sentence: "the to-do". */
  name: string;
  /** The panel, on the right of this edge. Its width is `--panel-width`. */
  panel: RefObject<HTMLElement | null>;
  width: number | null;
  /** The edge was let go; null for the usual width. */
  onResize(width: number | null): void;
}

const within = (w: number) => Math.round(Math.min(MOST, Math.max(LEAST, w)));

/** The edge of a side panel, to drag, or to move with the arrow keys. A double click puts it back. */
export function PanelResizer({ name, panel, width, onResize }: Props) {
  const drag = useRef<{ x: number; width: number; now: number | null } | null>(null);
  const show = (w: number | null) => {
    if (w === null) panel.current?.style.removeProperty("--panel-width");
    else panel.current?.style.setProperty("--panel-width", `${w}px`);
  };
  const actual = () => panel.current?.getBoundingClientRect().width ?? LEAST;
  const cancel = () => {
    if (drag.current) show(width);
    drag.current = null;
  };
  const start = (e: PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    drag.current = { x: e.clientX, width: actual(), now: null };
  };
  const move = (e: PointerEvent) => {
    const d = drag.current;
    if (!d) return;
    d.now = within(d.width + d.x - e.clientX);
    show(d.now);
  };
  const end = () => {
    const d = drag.current;
    drag.current = null;
    // The window may be too small for all of it.
    if (d && d.now !== null) onResize(within(actual()));
  };
  const press = (e: KeyboardEvent) => {
    if (e.key === "Escape") return cancel();
    const by = e.key === "ArrowLeft" ? STEP : e.key === "ArrowRight" ? -STEP : 0;
    if (by === 0) return;
    e.preventDefault();
    onResize(within(actual() + by));
  };
  return (
    <div
      className="panel-resizer"
      role="separator"
      aria-orientation="vertical"
      aria-label={`Resize ${name}`}
      aria-valuemin={LEAST}
      aria-valuemax={MOST}
      aria-valuenow={width ?? undefined}
      tabIndex={0}
      onPointerDown={start}
      onPointerMove={move}
      onPointerUp={end}
      onPointerCancel={cancel}
      onKeyDown={press}
      onDoubleClick={() => onResize(null)}
    />
  );
}
