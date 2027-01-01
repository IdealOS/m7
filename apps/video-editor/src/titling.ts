// Title cards' part of the editor: adding one, and what can be done with the one chosen.

import { buttonGroup, each, hstack, textControl, textField, type UiNode } from "moxonkit";
import { newId } from "../../../sdk/src/shapes.ts";
import { changed } from "./covers.ts";
import { FADE, type Film } from "./pieces.ts";
import type { Player } from "./player.ts";
import type { Store } from "./store.ts";
import { LENGTHS, LETTERS, MOST, placeFor, type Title, titled } from "./titles.ts";

export interface Titling {
  /** The one chosen, if one is. */
  title: () => Title | undefined;
  add: () => void;
  remove: () => void;
  /** Have it fade at one end, or not any more. */
  fade: (end: "fadeIn" | "fadeOut") => void;
  /** What can be done with it, hidden while none is. */
  tools: UiNode[];
}

/** What's selected: `free` if it isn't something other than a title. */
export interface Choice {
  picked: () => string | null;
  free: () => boolean;
  pick: (id: string) => void;
}

export function titling(film: Film, store: Store, p: Player, choice: Choice): Titling {
  const { pieces, titles } = store;
  /** The title selected, or, with the playhead left on it, the one that's shown. */
  const titleCard = () => {
    if (!choice.free()) return undefined;
    const id = p.playing() ? choice.picked() : (p.card()?.id ?? choice.picked());
    return titles().find((t) => t.id === id);
  };
  const retitle = (change: Partial<Title>, run?: string) => {
    const t = titleCard();
    if (t) store.entitle(changed(titles(), t.id, change), run);
  };
  const fade = (end: "fadeIn" | "fadeOut") => {
    const t = titleCard();
    if (!t) return;
    const { [end]: was, ...rest } = t;
    store.entitle(titles().map((o) => (o.id === t.id ? (was === undefined ? { ...t, [end]: Math.round(FADE * film.frameRate) } : rest) : o)));
  };
  const heading = textControl();
  const addTitle = () => {
    if (!film.exact || p.session() === null || titles().length >= MOST) return;
    const [id, frame] = [newId(), p.frame()];
    const at = placeFor(pieces(), frame);
    store.entitle(titled(film, titles(), at, id));
    p.seek(Math.min(at, film.frames - 1), false, { id, into: 0 });
    choice.pick(id);
    heading.focus();
  };
  const untitle = () => {
    const t = titleCard();
    if (t) store.entitle(titles().filter((o) => o.id !== t.id));
  };
  const unchosen = { hidden: () => titleCard() === undefined };
  const tools = [
    each(
      () => (titleCard() ? [titleCard()!.id] : []),
      (id) => id,
      (id) =>
        hstack(
          { gap: 8, align: "center" },
          textField({ grow: 3, value: () => titleCard()?.text ?? "", placeholder: "Title", control: heading, onChange: (text) => retitle({ text: text.slice(0, LETTERS) }, `title ${id()}`) }),
          textField({ grow: 2, value: () => titleCard()?.more ?? "", placeholder: "Smaller line", onChange: (more) => retitle({ more: more.slice(0, LETTERS) }, `more ${id()}`) }),
        ),
      { grow: 1, ...unchosen },
    ),
    buttonGroup(unchosen, ...LENGTHS.map((s) => ({ label: `${s} s`, class: () => (titleCard()?.frames === Math.round(s * film.frameRate) ? "on" : ""), onClick: () => retitle({ frames: Math.round(s * film.frameRate) }) }))),
  ];
  return { title: titleCard, add: addTitle, remove: untitle, fade, tools };
}
