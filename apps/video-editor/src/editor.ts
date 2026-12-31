// One video being edited: its picture, the timeline under it, and what can be done.

import { type AppAction, button, buttonGroup, each, effect, group, hstack, image, label, onCleanup, signal, surface, toolbar, vstack, type UiNode } from "moxonkit";
import { newId } from "../../../sdk/src/shapes.ts";
import { fitted } from "../../videos/src/videos.ts";
import { changed, type Cover, endingAt, MOST, placed, startingAt } from "./covers.ts";
import { coverlay } from "./coverlay.ts";
import { clock, endHere, type Film, indexAt, last, length, nearest, second, type Pieces, split, startHere, step, toggled, untouched } from "./pieces.ts";
import { player } from "./player.ts";
import { saving } from "./save.ts";
import type { Store } from "./store.ts";
import { HEIGHT, timeline } from "./timeline.ts";

/** Room round the timeline, and what's under and over it. */
const PAD = 16;
const BAR = 48;

export interface EditorProps {
  doc: string;
  film: Film;
  store: Store;
  title: () => string;
  /** Its poster's blob, shown when there's no picture. */
  poster: () => string | undefined;
  size: () => { w: number; h: number };
}

export interface Editor {
  node: UiNode;
  actions: () => AppAction[];
}

export function editor({ doc, film, store, title, poster, size }: EditorProps): Editor {
  const { pieces, covers } = store;
  const p = player(doc, film, pieces);
  onCleanup(() => {
    p.close();
    store.close();
  });
  effect(() => {
    pieces();
    p.changed();
  });
  const save = saving(doc, film, title, pieces, covers);

  const here = () => pieces()[indexAt(pieces(), p.frame())];
  /** The place nearest the playhead that it can be cut at. */
  const at = () => nearest(film, p.frame());
  const inside = () => at() > 0 && at() < film.frames;
  const splits = () => split(pieces(), at()) !== pieces();
  const edit = (now: Pieces) => store.edit(now);
  /** To the start of the piece before the playhead's, or after. */
  const piece = (by: 1 | -1) => {
    const starts = pieces().map((q) => q.from);
    const to = by > 0 ? starts.find((f) => f > p.frame()) : starts.findLast((f) => f < p.frame());
    p.seek(to ?? (by > 0 ? last(film) : 0));
  };
  const [picked, pick] = signal<string | null>(null);
  /** The cover selected, if it's still there. */
  const cover = () => covers().find((c) => c.id === picked());
  const recover = (change: Partial<Cover>) => {
    const c = cover();
    if (c) store.cover(changed(covers(), c.id, change));
  };
  const addCover = () => {
    if (!film.exact || covers().length >= MOST) return;
    const c = placed(film, p.frame(), newId());
    store.cover([...covers(), c]);
    pick(c.id);
  };
  const uncover = () => store.cover(covers().filter((c) => c.id !== picked()));
  const remove = () => edit(toggled(pieces(), indexAt(pieces(), p.frame())));

  const box = () => ({ w: Math.max(1, size().w - 2 * PAD), h: Math.max(1, size().h - HEIGHT - (film.exact ? 3 : 2) * BAR - 3 * PAD) });
  const shown = () => {
    const s = p.session();
    return s ? fitted(box().w, box().h, s.width, s.height) : box();
  };
  const picture = vstack(
    { grow: 1, align: "center", justify: "center", class: "stage", gap: 12, onClick: film.exact ? undefined : p.toggle },
    each(
      () => (p.session() ? [p.session()!.id] : []),
      (id) => id,
      (id) =>
        group(
          { w: () => shown().w, h: () => shown().h },
          surface({ service: "video", id: id(), x: 0, y: 0, w: () => shown().w, h: () => shown().h, input: false }),
          ...(film.exact
            ? [coverlay({
                covers,
                frame: p.frame,
                size: shown,
                selected: () => cover()?.id ?? null,
                select: pick,
                onChange: (c) => store.cover(changed(covers(), c.id, c)),
                onPress: p.toggle,
              })]
            : []),
        ),
      { hidden: () => p.session() === null },
    ),
    each(
      () => (p.problem() !== "" && poster() ? [poster()!] : []),
      (hash) => hash,
      (hash) => image({ blob: hash(), w: () => Math.min(640, box().w), h: () => Math.min(360, box().h - 40), fit: "contain" }),
      { hidden: () => p.problem() === "" || !poster() },
    ),
    label({ text: () => p.problem() || "Opening…", class: "note", hidden: () => p.session() !== null }),
  );
  const line = hstack({ padding: [PAD, PAD, 0, PAD] }, timeline({ film, pieces, frame: p.frame, covers, selected: () => cover()?.id ?? null, onCover: pick, width: () => box().w, onSeek: p.seek }));
  const flat = (icon: string, run: () => void, on: () => boolean = () => true) => button({ icon, class: () => (on() ? "flat" : "flat spent"), onClick: run });
  const bar = toolbar(
    { align: "center", h: BAR },
    flat("skip-back", () => piece(-1)),
    button({ icon: () => (p.playing() ? "pause" : "play"), class: "flat", onClick: p.toggle, hidden: () => p.session() === null }),
    flat("skip-forward", () => piece(1)),
    label({ text: () => clock(p.frame() / film.frameRate), class: "time", min_w: 70 }),
    button({ icon: "scissors", label: "Split", onClick: () => edit(split(pieces(), at())) }),
    button({ label: "Start Here", onClick: () => edit(startHere(pieces(), at())) }),
    button({ label: "End Here", onClick: () => edit(endHere(pieces(), at())) }),
    button({ icon: () => (here()?.kept ? "trash-2" : "undo-2"), label: () => (here()?.kept ? "Remove Piece" : "Put Back"), onClick: remove }),
    flat("undo-2", store.undo, store.canUndo),
    flat("redo-2", store.redo, store.canRedo),
    label({
      text: () => (untouched(pieces()) ? (film.exact ? "" : "Cuts go at the marks") : `${clock(length(pieces()) / film.frameRate)} of ${clock(film.frames / film.frameRate)} kept`),
      color: "$muted",
      grow: 1,
      align: "right",
      truncate: true,
    }),
  );
  /** What can be done with the cover selected, or a way to add one. */
  const chosen = { hidden: () => cover() === undefined };
  const hiding = toolbar(
    { align: "center", h: BAR, hidden: !film.exact },
    button({ icon: "eye-off", label: "Hide an Area", onClick: addCover }),
    buttonGroup(
      chosen,
      { label: "Fill", class: () => (cover()?.kind === "fill" ? "on" : ""), onClick: () => recover({ kind: "fill" }) },
      { label: "Blur", class: () => (cover()?.kind === "blur" ? "on" : ""), onClick: () => recover({ kind: "blur" }) },
    ),
    button({ label: "Hide From Here", ...chosen, onClick: () => recover(startingAt(cover()!, p.frame(), film)) }),
    button({ label: "Hide Until Here", ...chosen, onClick: () => recover(endingAt(cover()!, p.frame())) }),
    button({ icon: "trash-2", label: "Remove Cover", ...chosen, onClick: uncover }),
    label({
      text: () => {
        const c = cover();
        if (!c) return "";
        const when = `${clock(c.from / film.frameRate)} to ${clock(c.to / film.frameRate)}`;
        return c.kind === "blur" ? `${when}. For anything secret, Fill is safer.` : when;
      },
      color: "$muted",
      grow: 1,
      truncate: true,
    }),
  );
  const head = toolbar(
    { align: "center", h: BAR },
    label({ text: title, weight: "bold", truncate: true, grow: 1 }),
    button({ label: "Save as New Video…", class: "primary", onClick: save.ask, hidden: () => length(pieces()) === 0 }),
  );

  return {
    node: vstack({ grow: 1, gap: 0 }, head, picture, line, bar, hiding, save.node),
    actions: () => [
      { id: "undo", enabled: store.canUndo(), run: store.undo },
      { id: "redo", enabled: store.canRedo(), run: store.redo },
      { id: "videos-editor.play-pause", label: "Play or Pause", enabled: p.session() !== null, run: p.toggle },
      { id: "videos-editor.back", label: "Back", run: () => p.seek(step(film, p.frame(), -1)) },
      { id: "videos-editor.forward", label: "Forward", run: () => p.seek(step(film, p.frame(), 1)) },
      { id: "videos-editor.back-second", label: "Back a Second", run: () => p.seek(second(film, p.frame(), -1)) },
      { id: "videos-editor.forward-second", label: "Forward a Second", run: () => p.seek(second(film, p.frame(), 1)) },
      { id: "videos-editor.previous-piece", label: "Previous Piece", run: () => piece(-1) },
      { id: "videos-editor.next-piece", label: "Next Piece", run: () => piece(1) },
      { id: "videos-editor.to-start", label: "Go to Start", run: () => p.seek(0) },
      { id: "videos-editor.to-end", label: "Go to End", run: () => p.seek(last(film)) },
      { id: "videos-editor.split", label: "Split", enabled: splits(), run: () => edit(split(pieces(), at())) },
      { id: "videos-editor.start-here", label: "Start Here", enabled: inside(), run: () => edit(startHere(pieces(), at())) },
      { id: "videos-editor.end-here", label: "End Here", enabled: inside(), run: () => edit(endHere(pieces(), at())) },
      cover()
        ? { id: "videos-editor.remove", label: "Remove Cover", run: uncover }
        : { id: "videos-editor.remove", label: here()?.kept ? "Remove Piece" : "Put Piece Back", run: remove },
      { id: "videos-editor.hide-area", label: "Hide an Area", enabled: film.exact, run: addCover },
      { id: "videos-editor.save", label: "Save as New Video…", enabled: length(pieces()) > 0, run: save.ask },
    ],
  };
}
