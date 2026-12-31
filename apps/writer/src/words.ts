// One text area and the paragraphs it shows, kept the same: the page's text, or a text
// box's. The text area does the typing and tells of each edit, which is made to the
// paragraphs too, and what's changed in them here is told back.

import { richControl, type RichControl, type RichEdit, type RichParagraph } from "moxonkit";
import { typedLook } from "./links.ts";
import { changeTo, type Drawn, heardLook, ownOf, told } from "./mirror.ts";
import { chars, crossed, edit, listTyped, type Paras, place, type Shift, splice, startOf } from "./model.ts";

export type Selection = readonly [number, number];

export interface Words {
  control: RichControl;
  /** For the `richText` that shows them. */
  props: { paragraphs: readonly RichParagraph[]; control: RichControl; onEdit: (e: RichEdit) => void; onLost: (since: number) => void };
  /** What to select once the text area has the next change. */
  want: (to: Selection) => void;
  /** Tell the text area what's changed, and what's wanted. */
  sync: () => void;
}

export interface WordsOptions {
  paras: () => Paras;
  /** Them as the text area is to have them. */
  drawn: () => readonly Drawn[];
  selection: () => Selection;
  /** The user made them `now`. `run` is as an edit's (see `edited`). */
  onEdit: (now: Paras, to: Selection, run?: string) => void;
}

export function words(o: WordsOptions): Words {
  const control = richControl();
  let mirror = o.drawn();
  /** The last edit it told of. */
  let rev = 0;
  /** How many changes it's been sent, and those it hadn't made at that edit: what they did
   * to the text. */
  let sent = 0;
  let unseen: { n: number; shift: Shift }[] = [];
  let wanted: Selection | null = null;
  /** The paragraphs with the first of several edits that are one made to them. */
  let part: Paras | null = null;

  const sync = () => {
    const want = o.drawn();
    const change = changeTo(mirror, want);
    mirror = want;
    const to = wanted;
    wanted = null;
    if (change) {
      control.change({ rev, ...change.change, ...(to ? { select: to } : {}) });
      sent++;
      if (change.shift) unseen.push({ n: sent, shift: change.shift });
    } else if (to) control.select(...to);
  };

  const onEdit = (heard: RichEdit) => {
    rev = heard.rev;
    const look = heardLook(heard.look);
    // It's where it would be had the text area made the changes on their way to it.
    let e = heard;
    unseen = unseen.filter((u) => u.n > heard.seen).map((u) => {
      const [now, shift] = crossed(e, u.shift);
      e = now;
      return { n: u.n, shift };
    });
    mirror = splice(mirror, e, look);
    const was = part ?? o.paras();
    const several = part !== null;
    const caret = e.at + chars(e.insert);
    const now = edit(was, e, typedLook(was, e.at, e.remove, ownOf(look)));
    part = heard.more ? now : null;
    if (part) return;
    if (now === was) wanted = [caret, caret];
    o.onEdit(now, [caret, caret], several || e.insert === "\n" ? undefined : e.insert ? "type" : "delete");
    sync();
    const list = e.insert === " " ? listTyped(now, caret) : null;
    if (list) {
      const start = startOf(list, place(now, caret)[0]);
      wanted = [start, start];
      o.onEdit(list, wanted);
      sync();
    }
  };
  const onLost = (since: number) => {
    rev = since;
    part = null;
    mirror = o.drawn();
    sent++;
    unseen = [];
    control.change({ rev, at: 0, remove: Number.MAX_SAFE_INTEGER, insert: mirror.map(told), select: o.selection() });
  };

  return {
    control,
    props: { paragraphs: mirror.map(told), control, onEdit, onLost },
    want: (to) => {
      wanted = to;
    },
    sync,
  };
}
