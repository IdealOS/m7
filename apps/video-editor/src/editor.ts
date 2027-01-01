// One video being edited: its picture, the timeline under it, and what can be done.

import { type AppAction, type AppWindow, button, buttonGroup, each, effect, group, hstack, image, label, onCleanup, rect, signal, surface, textControl, textField, toolbar, untrack, vstack, type UiNode } from "moxonkit";
import { newId } from "../../../sdk/src/shapes.ts";
import { fitted } from "../../videos/src/videos.ts";
import { type Caption, captioned, LETTERS, MOST as MOST_CAPTIONS, said } from "./captions.ts";
import { captionAt, captionlay, exported, sheets } from "./captionlay.ts";
import { changed, type Cover, endingAt, MOST, over, placed, startingAt } from "./covers.ts";
import { coverlay } from "./coverlay.ts";
import { clock, endHere, faded, type Film, indexAt, last, nearest, second, type Pieces, SPEEDS, sped, split, startHere, step, toggled, untouched } from "./pieces.ts";
import { player } from "./player.ts";
import { saving } from "./save.ts";
import type { Store } from "./store.ts";
import { type Bar, HEIGHT, timeline } from "./timeline.ts";
import { cards, exported as exportedCards, titlelay } from "./titlelay.ts";
import { fromLine, length, level, type Place, plan, reel, span, spots, startOf, toLine } from "./titles.ts";
import { titling } from "./titling.ts";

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
  /** The window it's in. */
  window: () => AppWindow | null;
}

export interface Editor {
  node: UiNode;
  actions: () => AppAction[];
}

export function editor({ doc, film, store, title, poster, size, window }: EditorProps): Editor {
  const { pieces, covers, captions, titles } = store;
  const p = player(doc, film, pieces, titles);
  /** What the new video will be. */
  const items = () => reel(pieces(), titles());
  onCleanup(() => {
    p.close();
    store.close();
  });
  effect(() => {
    pieces();
    titles();
    untrack(p.changed);
  });
  /** The video's own size: captions and titles are drawn for it, and there are none without it. */
  const own = () => {
    const s = p.session();
    return s ? { w: s.width, h: s.height } : { w: 1920, h: 1080 };
  };
  const [exporting, setExporting] = signal(false);
  const made = new Map<string, UiNode>();
  /** What's drawn on the video, the captions and titles as pictures. */
  const drawn = async () => {
    const [w, words, on, between] = untrack(() => [window(), said(captions()), covers(), plan(items()).cards] as const);
    if (words.length === 0 && between.length === 0) return { covers: on, overlays: [], cards: [] };
    if (!w || !untrack(p.session)) throw new Error("there's no picture, so it isn't known how big captions and titles are to be.");
    setExporting(true);
    try {
      const overlays = await exported(w, words, untrack(own), made);
      const cards = await exportedCards(w, between, made);
      await store.hold([...overlays, ...cards].map((o) => o.blob));
      return { covers: on, overlays, cards };
    } finally {
      setExporting(false);
      made.clear();
    }
  };
  const save = saving(doc, film, title, items, drawn, p);

  const here = () => pieces()[indexAt(pieces(), p.frame())];
  /** The place nearest the playhead that it can be cut at. */
  const at = () => nearest(film, p.frame());
  const inside = () => at() > 0 && at() < film.frames;
  const splits = () => split(pieces(), at()) !== pieces();
  const edit = (now: Pieces) => store.edit(now);
  /** Where the playhead is, and how far along the timeline. */
  const place = (): Place => ({ frame: p.frame(), card: p.card() ?? undefined });
  const along = () => toLine(titles(), place());
  const goTo = ({ frame, card }: Place, passing?: boolean) => p.seek(frame, passing, card);
  const goAlong = (to: number) => goTo(fromLine(film, titles(), Math.max(0, Math.min(span(film, titles()) - 1, to))));
  /** To the start of the piece or card before the playhead's, or after. */
  const piece = (by: 1 | -1) => {
    const starts = [...pieces().map((q) => startOf(titles(), q.from)), ...spots(titles()).map((s) => s.from)].sort((a, b) => a - b);
    const to = by > 0 ? starts.find((f) => f > along()) : starts.findLast((f) => f < along());
    if (film.exact) goAlong(to ?? (by > 0 ? Infinity : 0));
    else p.seek(to ?? (by > 0 ? last(film) : 0));
  };
  /** On by a frame or a second, or back. */
  const stepBy = (by: 1 | -1) => (film.exact ? goAlong(along() + by) : p.seek(step(film, p.frame(), by)));
  const secondBy = (by: 1 | -1) => (film.exact ? goAlong(along() + by * Math.round(film.frameRate)) : p.seek(second(film, p.frame(), by)));
  const [picked, pick] = signal<string | null>(null);
  /** The cover selected, if it's still there. */
  const cover = () => covers().find((c) => c.id === picked());
  const recover = (change: Partial<Cover>) => {
    const c = cover();
    if (c) store.cover(changed(covers(), c.id, change));
  };
  /** To the picture, if a card's shown in its place: to draw on that. */
  const offCard = () => p.card() && p.seek(p.frame());
  const addCover = () => {
    if (!film.exact || covers().length >= MOST) return;
    offCard();
    const c = placed(film, p.frame(), newId());
    store.cover([...covers(), c]);
    pick(c.id);
  };
  const uncover = () => store.cover(covers().filter((c) => c.id !== picked()));
  /** The caption selected, if that's what is. */
  const caption = () => captions().find((c) => c.id === picked());
  const recaption = (change: Partial<Caption>, run?: string) => {
    const c = caption();
    if (c) store.caption(changed(captions(), c.id, change), run);
  };
  const words = textControl();
  const addCaption = () => {
    if (!film.exact || p.session() === null || captions().length >= MOST_CAPTIONS) return;
    offCard();
    const c = captioned(film, captions(), p.frame(), newId());
    store.caption([...captions(), c]);
    pick(c.id);
    words.focus();
  };
  const uncaption = () => store.caption(captions().filter((c) => c.id !== picked()));
  const naming = titling(film, store, p, { picked, free: () => !cover() && !caption(), pick });
  /** A cover or a caption's selected, and it starts or ends at the playhead. */
  const chosenOne = () => cover() ?? caption();
  const respan = (span: { from: number; to: number }) => (cover() ? recover(span) : recaption(span));
  const remove = () => edit(toggled(pieces(), indexAt(pieces(), p.frame())));

  const speed = () => here()?.speed ?? 1;
  const speedUp = (to: number) => film.exact && edit(sped(pieces(), indexAt(pieces(), p.frame()), to));

  const fade = (end: "fadeIn" | "fadeOut") => film.exact && (naming.title() ? naming.fade(end) : here()?.kept && edit(faded(film, pieces(), indexAt(pieces(), p.frame()), end)));
  const fading = (end: "fadeIn" | "fadeOut") => (naming.title() ?? here())?.[end] !== undefined;

  /** How much there is to see where it fades. A title that isn't playing is there to read. */
  const bright = () => (p.card() && !p.playing() ? 1 : level(items(), { ...place(), frame: p.closely() }));
  /** Over the picture: all black behind a title, which isn't to show it as it fades. */
  const dark = () => `#000000${Math.round(255 * (p.card() ? 1 : 1 - bright())).toString(16).padStart(2, "0")}`;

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
            ? [
                rect({ x: 0, y: 0, w: () => shown().w, h: () => shown().h, color: dark }),
                // Words are drawn over every rect there is, so they're dimmed themselves.
                group(
                  { x: 0, y: 0, w: () => shown().w, h: () => shown().h, opacity: bright },
                  captionlay(() => (p.card() ? [] : over(captions(), p.frame())), own, shown),
                  titlelay(() => titles().find((t) => t.id === p.card()?.id), own, shown),
                ),
                coverlay({
                covers: () => (p.card() ? [] : covers()),
                frame: p.frame,
                size: shown,
                selected: () => cover()?.id ?? null,
                select: pick,
                onChange: (c) => store.cover(changed(covers(), c.id, c)),
                onPress: (x, y) => {
                  const c = p.card() ? undefined : captionAt(over(captions(), p.frame()), own(), shown(), x, y);
                  if (c) pick(c.id);
                  else p.toggle();
                },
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
    label({ text: () => p.problem() || "Opening…", class: "note", hidden: () => p.session() !== null || p.resting() }),
  );
  const bars = (): Bar[] => [...covers().map((c) => ({ id: c.id, from: c.from, to: c.to, lane: 0 as const })), ...captions().map((c) => ({ id: c.id, from: c.from, to: c.to, lane: 1 as const }))];
  const line = hstack({ padding: [PAD, PAD, 0, PAD] }, timeline({ film, pieces, titles, place, bars, selected: () => (chosenOne() ?? naming.title())?.id ?? null, onBar: pick, width: () => box().w, onSeek: goTo }));
  const flat = (icon: string, run: () => void, on: () => boolean = () => true) => button({ icon, class: () => (on() ? "flat" : "flat spent"), onClick: run });
  const bar = toolbar(
    { align: "center", h: BAR },
    flat("skip-back", () => piece(-1)),
    button({ icon: () => (p.playing() ? "pause" : "play"), class: "flat", onClick: p.toggle, hidden: () => p.session() === null }),
    flat("skip-forward", () => piece(1)),
    label({ text: () => clock((film.exact ? along() : p.frame()) / film.frameRate), class: "time", min_w: 70 }),
    button({ icon: "scissors", label: "Split", onClick: () => edit(split(pieces(), at())) }),
    button({ label: "Start Here", onClick: () => edit(startHere(pieces(), at())) }),
    button({ label: "End Here", onClick: () => edit(endHere(pieces(), at())) }),
    button({
      icon: () => (naming.title() || here()?.kept ? "trash-2" : "undo-2"),
      label: () => (naming.title() ? "Remove Title" : here()?.kept ? "Remove Piece" : "Put Back"),
      onClick: () => (naming.title() ? naming.remove() : remove()),
    }),
    flat("undo-2", store.undo, store.canUndo),
    flat("redo-2", store.redo, store.canRedo),
    label({
      text: () => (untouched(pieces()) && titles().length === 0 ? (film.exact ? "" : "Cuts go at the marks") : `${clock(length(items()) / film.frameRate)} from ${clock(film.frames / film.frameRate)}`),
      color: "$muted",
      grow: 1,
      align: "right",
      truncate: true,
    }),
  );
  /** What can be done with the cover or caption selected, and ways to add one.
   * And with the title. */
  const chosen = { hidden: () => cover() === undefined };
  const saying = { hidden: () => caption() === undefined };
  const either = { hidden: () => chosenOne() === undefined };
  const nothing = { hidden: () => chosenOne() !== undefined || naming.title() !== undefined || !here()?.kept };
  const hiding = toolbar(
    { align: "center", h: BAR, hidden: !film.exact },
    button({ icon: "eye-off", label: "Hide an Area", onClick: addCover, hidden: () => naming.title() !== undefined }),
    button({ icon: "captions", label: "Add Caption", onClick: addCaption, hidden: () => naming.title() !== undefined }),
    button({ icon: "type", label: "Add Title", onClick: naming.add }),
    label({ text: "Speed of this piece", color: "$muted", ...nothing }),
    buttonGroup(nothing, ...SPEEDS.map((s) => ({ label: `${s}×`, class: () => (speed() === s ? "on" : ""), onClick: () => speedUp(s) }))),
    buttonGroup(
      { hidden: () => chosenOne() !== undefined || (!naming.title() && !here()?.kept) },
      { label: "Fade In", class: () => (fading("fadeIn") ? "on" : ""), onClick: () => fade("fadeIn") },
      { label: "Fade Out", class: () => (fading("fadeOut") ? "on" : ""), onClick: () => fade("fadeOut") },
    ),
    label({ text: () => (speed() > 1 ? "Saved with no sound" : ""), color: "$muted", ...nothing }),
    each(
      () => (caption() ? [caption()!.id] : []),
      (id) => id,
      (id) => textField({ grow: 1, value: () => caption()?.text ?? "", placeholder: "What it says", control: words, onChange: (text) => recaption({ text: text.slice(0, LETTERS) }, `words ${id()}`) }),
      { grow: 1, ...saying },
    ),
    ...naming.tools,
    buttonGroup(
      saying,
      { label: "Bottom", class: () => (caption()?.at === "bottom" ? "on" : ""), onClick: () => recaption({ at: "bottom" }) },
      { label: "Top", class: () => (caption()?.at === "top" ? "on" : ""), onClick: () => recaption({ at: "top" }) },
    ),
    buttonGroup(
      chosen,
      { label: "Fill", class: () => (cover()?.kind === "fill" ? "on" : ""), onClick: () => recover({ kind: "fill" }) },
      { label: "Blur", class: () => (cover()?.kind === "blur" ? "on" : ""), onClick: () => recover({ kind: "blur" }) },
    ),
    button({ label: "From Here", ...either, onClick: () => respan(startingAt(chosenOne()!, p.frame(), film)) }),
    button({ label: "Until Here", ...either, onClick: () => respan(endingAt(chosenOne()!, p.frame())) }),
    button({ icon: "trash-2", label: () => (caption() ? "Remove" : "Remove Cover"), ...either, onClick: () => (caption() ? uncaption() : uncover()) }),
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
      hidden: () => caption() !== undefined || naming.title() !== undefined,
    }),
  );
  const head = toolbar(
    { align: "center", h: BAR },
    label({ text: title, weight: "bold", truncate: true, grow: 1 }),
    button({ label: "Save as New Video…", class: "primary", onClick: save.ask, hidden: () => pieces().every((q) => !q.kept) }),
  );

  return {
    node: vstack({ grow: 1, gap: 0 }, head, picture, line, bar, hiding, save.node, group({ x: 0, y: 0, w: 0, h: 0, clip: true, hidden: () => !exporting() }, sheets(() => (exporting() ? said(captions()) : []), own, made), cards(() => (exporting() ? titles() : []), own, made))),
    actions: () => [
      { id: "undo", enabled: store.canUndo(), run: store.undo },
      { id: "redo", enabled: store.canRedo(), run: store.redo },
      { id: "videos-editor.play-pause", label: "Play or Pause", enabled: p.session() !== null, run: p.toggle },
      { id: "videos-editor.back", label: "Back", run: () => stepBy(-1) },
      { id: "videos-editor.forward", label: "Forward", run: () => stepBy(1) },
      { id: "videos-editor.back-second", label: "Back a Second", run: () => secondBy(-1) },
      { id: "videos-editor.forward-second", label: "Forward a Second", run: () => secondBy(1) },
      { id: "videos-editor.previous-piece", label: "Previous Piece", run: () => piece(-1) },
      { id: "videos-editor.next-piece", label: "Next Piece", run: () => piece(1) },
      { id: "videos-editor.to-start", label: "Go to Start", run: () => (film.exact ? goAlong(0) : p.seek(0)) },
      { id: "videos-editor.to-end", label: "Go to End", run: () => (film.exact ? goAlong(Infinity) : p.seek(last(film))) },
      { id: "videos-editor.split", label: "Split", enabled: splits(), run: () => edit(split(pieces(), at())) },
      { id: "videos-editor.start-here", label: "Start Here", enabled: inside(), run: () => edit(startHere(pieces(), at())) },
      { id: "videos-editor.end-here", label: "End Here", enabled: inside(), run: () => edit(endHere(pieces(), at())) },
      cover()
        ? { id: "videos-editor.remove", label: "Remove Cover", run: uncover }
        : caption()
          ? { id: "videos-editor.remove", label: "Remove Caption", run: uncaption }
          : naming.title()
          ? { id: "videos-editor.remove", label: "Remove Title", run: naming.remove }
          : { id: "videos-editor.remove", label: here()?.kept ? "Remove Piece" : "Put Piece Back", run: remove },
      { id: "videos-editor.hide-area", label: "Hide an Area", enabled: film.exact, run: addCover },
      { id: "videos-editor.caption", label: "Add Caption", enabled: film.exact && p.session() !== null, run: addCaption },
      { id: "videos-editor.title", label: "Add Title", enabled: film.exact && p.session() !== null, run: naming.add },
      { id: "videos-editor.fade-in", label: "Fade In", enabled: film.exact, run: () => fade("fadeIn") },
      { id: "videos-editor.fade-out", label: "Fade Out", enabled: film.exact, run: () => fade("fadeOut") },
      { id: "videos-editor.faster", label: "Faster", enabled: film.exact && here()?.kept === true && speed() < SPEEDS.at(-1)!, run: () => speedUp(SPEEDS[SPEEDS.indexOf(speed()) + 1] ?? speed()) },
      { id: "videos-editor.slower", label: "Slower", enabled: film.exact && here()?.kept === true && speed() > 1, run: () => speedUp(SPEEDS[SPEEDS.indexOf(speed()) - 1] ?? 1) },
      { id: "videos-editor.save", label: "Save as New Video…", enabled: pieces().some((q) => q.kept), run: save.ask },
    ],
  };
}
