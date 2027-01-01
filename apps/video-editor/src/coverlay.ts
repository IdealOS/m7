// The covers over the picture: each shown in its place while the playhead's in it, to
// press, drag and pull at its edges. Pressed anywhere else, the picture plays or pauses.

import { group, layers, rect, signal, type TrackEvent, type UiNode, untrack } from "moxonkit";
import type { Hold } from "../../markup/src/edit.ts";
import { boxIn, type Cover, type Covers, dragged, heldAt, over } from "./covers.ts";

/** How near an edge takes hold of it, and how far a press goes before it's a drag. */
const NEAR = 8;
const STILL = 3;

export interface CoverlayProps {
  covers: () => Covers;
  frame: () => number;
  size: () => { w: number; h: number };
  selected: () => string | null;
  select: (id: string | null) => void;
  /** Dragged, and let go. */
  onChange: (c: Cover) => void;
  /** Pressed where there's none, with none selected. */
  onPress: (x: number, y: number) => void;
}

export function coverlay({ covers, frame, size, selected, select, onChange, onPress }: CoverlayProps): UiNode {
  const [draft, setDraft] = signal<Cover | null>(null);
  let held: { cover: Cover; hold: Hold; from: readonly [number, number]; moved: boolean } | null = null;
  const shown = (): Cover[] => over(covers(), frame()).map((c) => (draft()?.id === c.id ? draft()! : c));

  const onTrack = (e: TrackEvent) => {
    const at = [e.x, e.y] as const;
    if (e.phase === "start") {
      const found = heldAt(untrack(shown), e.x, e.y, untrack(size), NEAR);
      held = found && { ...found, from: at, moved: false };
      // With one selected, a press beside it is to let go of it.
      if (!found && untrack(selected) === null) return onPress(e.x, e.y);
      return select(found?.cover.id ?? null);
    }
    if (!held) return;
    held.moved ||= Math.hypot(at[0] - held.from[0], at[1] - held.from[1]) >= STILL;
    if (e.phase === "move") {
      if (held.moved) setDraft(dragged(held.cover, held.hold, held.from, at, untrack(size)));
      return;
    }
    const now = untrack(draft);
    held = null;
    setDraft(null);
    if (now && e.phase === "end") onChange(now);
  };

  return group(
    { w: () => size().w, h: () => size().h },
    layers(
      shown,
      (c) => c.id,
      (c) => {
        const b = () => boxIn(c(), size());
        return rect({
          x: () => b().x,
          y: () => b().y,
          w: () => b().w,
          h: () => b().h,
          class: () => `cover ${c().kind}${c().id === selected() ? " picked" : ""}`,
        });
      },
      { x: 0, y: 0, w: () => size().w, h: () => size().h },
    ),
    rect({ x: 0, y: 0, w: () => size().w, h: () => size().h, color: "transparent", onTrack }),
  );
}
