// The timeline: the video's pieces from end to end, and the playhead over them. What's
// kept is filled in; what's taken out is an empty box in its place. Under them a mark
// for each place it can be cut, if that isn't everywhere and there's room for them. Pressing it moves the
// playhead, and dragging takes it along. Covers have a bar each at the
// bottom, and captions under those, to press. Title cards are between the pieces, each as
// long as it's there for.

import { group, label, layers, rect, type UiNode } from "moxonkit";
import { type Film, indexAt, last, nearest, type Pieces } from "./pieces.ts";
import { endOf, fromLine, type Place, span, spots, startOf, type Titles, toLine } from "./titles.ts";

/** Its height, and of that the pieces' and the marks'. */
export const HEIGHT = 70;
const PIECES = 46;
const MARKS = 5;
/** Where covers' and captions' bars are, in place of the marks: they only come without
 * those. A row each, `LANE` apart. */
const BARS = PIECES + 7;
const LANE = 8;
const BAR = 6;
/** The room between pieces, and the least between marks. */
const GAP = 2;
const LEAST = 6;
/** The least of a fade's mark there is to see. */
const SEEN = 14;

/** A bar's frames, and its row. */
export interface Bar {
  readonly id: string;
  readonly from: number;
  readonly to: number;
  readonly lane: 0 | 1;
}

export interface TimelineProps {
  film: Film;
  pieces: () => Pieces;
  titles: () => Titles;
  place: () => Place;
  bars: () => readonly Bar[];
  selected: () => string | null;
  /** A bar's pressed, or anywhere else. */
  onBar: (id: string | null) => void;
  width: () => number;
  /** `passing` while it's dragged: more are to come. */
  onSeek: (to: Place, passing: boolean) => void;
}

export function timeline({ film, pieces, titles, place, bars, selected, onBar, width, onSeek }: TimelineProps): UiNode {
  const all = () => span(film, titles());
  const px = (at: number) => (at / all()) * width();
  /** Where a stretch that starts at a frame does, and one that ends before it. */
  const start = (frame: number) => px(startOf(titles(), frame));
  const end = (frame: number) => px(endOf(titles(), frame));
  const here = () => (place().card ? -1 : indexAt(pieces(), place().frame));
  const playhead = () => px(toLine(titles(), place()));
  const marks = () => (!film.exact && width() / film.points.length >= LEAST ? [...film.points] : []);
  /** What fades, where on the timeline: a piece or a card's start or end. */
  const ends = () => {
    const all = [
      ...pieces().filter((p) => p.kept).map((p) => ({ ...p, id: `p${p.from}`, class: "fade", x: start(p.from), right: end(p.to), speed: p.speed ?? 1 })),
      ...spots(titles()).map((s) => ({ ...s.title, class: "title-fade", x: px(s.from), right: px(s.to), speed: 1 })),
    ];
    return all.flatMap((o) => {
      const wide = (fade: number) => Math.min((o.right - o.x - GAP) / 2, Math.max(SEEN, px(fade * o.speed)));
      const [left, right] = [o.x + GAP / 2, o.right - GAP / 2];
      return [
        ...(o.fadeIn ? [{ id: `${o.id} in`, class: `${o.class}-in`, x: left, w: wide(o.fadeIn) }] : []),
        ...(o.fadeOut ? [{ id: `${o.id} out`, class: `${o.class}-out`, x: right - wide(o.fadeOut), w: wide(o.fadeOut) }] : []),
      ];
    });
  };
  return group(
    { w: width, h: HEIGHT },
    layers(
      () => pieces().map((p, i) => ({ ...p, i })),
      (p) => String(p.i),
      (p) =>
        rect({
          x: () => start(p().from) + (start(p().from) > 0 ? GAP / 2 : 0),
          y: 4,
          w: () => Math.max(1, end(p().to) - start(p().from) - (start(p().from) > 0 ? GAP / 2 : 0) - (end(p().to) < width() ? GAP / 2 : 0)),
          h: PIECES,
          radius: 5,
          class: () => `piece${p().kept ? " kept" : ""}${p().i === here() ? " here" : ""}`,
        }),
      { x: 0, y: 0, w: width, h: HEIGHT },
    ),
    layers(
      () => spots(titles()).map((s) => ({ ...s, id: s.title.id })),
      (s) => s.id,
      (s) => {
        const at = { x: () => px(s().from) + GAP / 2, y: 4, w: () => Math.max(1, px(s().to) - px(s().from) - GAP), h: PIECES };
        return group(
          at,
          rect({ ...at, x: 0, y: 0, radius: 5, class: () => (s().id === selected() ? "title-picked" : "title-card") }),
          label({ x: 4, y: (PIECES - 18) / 2, w: () => Math.max(0, at.w() - 8), h: 18, text: () => s().title.text.trim() || "Title", size: 12, align: "center", truncate: true, class: "title-words", hidden: () => at.w() < 30 }),
        );
      },
      { x: 0, y: 0, w: width, h: HEIGHT },
    ),
    layers(
      ends,
      (e) => e.id,
      (e) => rect({ x: () => e().x, y: 4, w: () => e().w, h: PIECES, radius: 5, class: () => e().class }),
      { x: 0, y: 0, w: width, h: HEIGHT },
    ),
    // How fast, on those that are faster and have the room to say.
    layers(
      () => pieces().map((p, i) => ({ ...p, i })).filter((p) => p.kept && p.speed !== undefined && end(p.to) - start(p.from) > 34),
      (p) => String(p.i),
      (p) => label({ x: () => start(p().from), y: 4 + (PIECES - 18) / 2, w: () => end(p().to) - start(p().from), h: 18, text: () => `${p().speed ?? 1}×`, size: 13, weight: "bold", align: "center", class: "speed" }),
      { x: 0, y: 0, w: width, h: HEIGHT },
    ),
    layers(
      marks,
      String,
      (at) => rect({ x: () => Math.min(width() - 1, start(at())), y: PIECES + 8, w: 1, h: MARKS, color: "$muted" }),
      { x: 0, y: 0, w: width, h: HEIGHT },
    ),
    layers(
      () => [...bars()],
      (c) => c.id,
      (c) => rect({ x: () => start(c().from), y: () => BARS + LANE * c().lane, w: () => Math.max(3, end(c().to) - start(c().from)), h: BAR, radius: 2, class: () => (c().id === selected() ? "span-picked" : "span") }),
      { x: 0, y: 0, w: width, h: HEIGHT },
    ),
    rect({ x: () => Math.min(width() - 2, Math.max(0, playhead() - 1)), y: 0, w: 2, h: PIECES + 8, class: "playhead" }),
    // Over it all, to hear the pointer.
    rect({
      x: 0,
      y: 0,
      w: width,
      h: HEIGHT,
      color: "transparent",
      onTrack: (e) => {
        if (e.phase === "cancel") return;
        const at = Math.max(0, Math.min(1, e.x / Math.max(1, e.w))) * all();
        const there = fromLine(film, titles(), Math.floor(at));
        if (e.phase === "start") {
          const lane = Math.floor((e.y - BARS + 1) / LANE);
          const bar = bars().findLast((b) => b.lane === lane && startOf(titles(), b.from) <= at && at < endOf(titles(), b.to));
          onBar(bar?.id ?? there.card?.id ?? null);
        }
        const to = film.exact ? there : { frame: Math.min(last(film), nearest(film, at)) };
        if (toLine(titles(), to) !== toLine(titles(), place()) || (e.phase === "end" && film.exact)) onSeek(to, e.phase !== "end");
      },
    }),
  );
}
