// Links: what addresses there can be, and where in the text one is. A link is part of how
// its words look (`link` in styles.ts), so it's kept, merged, undone and pasted with them.

import { cutRuns, dressed, edit, intern, lengthOf, type Paras, place, startOf } from "./model.ts";
import type { Look } from "./styles.ts";

/** The longest address, in characters. */
const LONGEST = 2000;

/** What's typed or pasted as the address it means, if it's one that's safe to open: a web
 * or mail address, whose `https://` or `mailto:` may be left out. */
export function address(typed: unknown): string | null {
  if (typeof typed !== "string") return null;
  const text = typed.trim();
  // Unseen characters could make it look like another.
  if (text === "" || text.length > LONGEST || /[\s\p{Cc}\p{Cf}]/u.test(text)) return null;
  if (/^https?:\/\/[^/?#]/i.test(text) || /^mailto:[^?]*[^?@]@[^?@]/i.test(text)) return text;
  if (/^[^@/:?#]+@[^@/:?#]+\.[^@/:?#]+$/.test(text)) return `mailto:${text}`;
  // A name with a dot, and maybe a port: "javascript:" and other schemes have none.
  if (/^[\p{L}\p{N}-]+(\.[\p{L}\p{N}-]+)+(:\d{1,5})?([/?#]|$)/u.test(text)) return `https://${text}`;
  return null;
}

/** An address as it's shown: a mail address without its `mailto:`. */
export const shownAddress = (link: string): string => link.replace(/^mailto:/i, "");

export interface Link {
  readonly from: number;
  readonly to: number;
  readonly link: string;
}

/** The link character `at` is in or beside, all of it. */
export function linkAt(paras: Paras, at: number): Link | null {
  const [i, off] = place(paras, at);
  const p = paras[i];
  if (!p) return null;
  const on = (from: number) => (from < 0 ? undefined : cutRuns(p.runs, from, from + 1)[0]?.look.link);
  const link = on(off) ?? on(off - 1);
  if (link === undefined) return null;
  let [from, to] = [off, off];
  while (from > 0 && on(from - 1) === link) from--;
  while (to < lengthOf(p) && on(to) === link) to++;
  const start = startOf(paras, i);
  return { from: start + from, to: start + to, link };
}

/** What's typed over `remove` characters at `at` with `look` really looks like: a link goes
 * on only through what's typed inside it, not after it. */
export function typedLook(paras: Paras, at: number, remove: number, look: Look): Look {
  if (look.link === undefined) return look;
  const linked = (k: number) => {
    const [i, off] = place(paras, k);
    return cutRuns(paras[i]?.runs ?? [], off, off + 1)[0]?.look.link === look.link;
  };
  if (at > 0 && linked(at - 1) && linked(at + remove)) return look;
  return intern({ ...look, link: undefined });
}

/** `paras` with characters `from` to `to` a link to `link`, or none. With none to be one,
 * `text` is put there. Returns where it ends too. */
export function linked(paras: Paras, from: number, to: number, link: string | undefined, text = "", look: Look = {}): [Paras, number] {
  if (from < to || text === "") return [dressed(paras, from, to, { link }), to];
  const one = text.replace(/\s+/g, " ");
  return [edit(paras, { at: from, remove: 0, insert: one }, intern({ ...look, link })), from + Array.from(one).length];
}
