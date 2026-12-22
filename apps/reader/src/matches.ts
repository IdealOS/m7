// Finding words in a document: every place a search comes in its pages' stored
// text (the DocumentTexts import wrote), each with its page and a little of the
// text around it. Compared as finding a link's text is (selection.ts): letters
// and digits only, case aside, so a line break or a curly quote doesn't hide a
// match, and the nth match on a page here is the nth on the page drawn. Apart
// from the UI so it can be tested.

import { countText, numberText } from "../../../sdk/src/count.ts";
import { fold, folded, occurrences } from "./selection.ts";

/** The most matches listed. */
export const MAX_MATCHES = 1000;
/** About how much text is shown before a match, and after it. */
const BEFORE = 20;
const AFTER = 60;

/** A page's text, as a DocumentText holds it. */
export interface PageText {
  /** From 1. */
  page: number;
  text: string;
}

/** A page made ready to search: its text folded, and where each folded unit
 * came from in the text (its index in `chars`). */
export interface IndexedPage {
  page: number;
  chars: string[];
  folded: string;
  at: number[];
}

/** One place a search comes. */
export interface Match {
  /** From 1. */
  page: number;
  /** Which on its page, from 0. */
  nth: number;
  /** The text just before it, the match as the page has it, and just after. */
  before: string;
  hit: string;
  after: string;
}

/** Pages ready to search, in page order. */
export function indexPages(pages: readonly PageText[]): IndexedPage[] {
  return [...pages]
    .sort((a, b) => a.page - b.page)
    .map(({ page, text }) => {
      const chars = Array.from(text);
      let f = "";
      const at: number[] = [];
      chars.forEach((c, i) => {
        const u = fold(c);
        f += u;
        // One place for each UTF-16 unit, as indexOf counts.
        for (let k = 0; k < u.length; k++) at.push(i);
      });
      return { page, chars, folded: f, at };
    });
}

/** Every place `query` comes in `pages`, in order, at most `most`. None for a
 * query with no letters or digits. */
export function matchesIn(pages: readonly IndexedPage[], query: string, most = MAX_MATCHES): Match[] {
  const wanted = folded(query);
  const out: Match[] = [];
  if (!wanted) return out;
  for (const p of pages) {
    const found = occurrences(p.folded, wanted);
    for (let nth = 0; nth < found.length; nth++) {
      if (out.length >= most) return out;
      const from = p.at[found[nth]];
      const to = p.at[found[nth] + wanted.length - 1] + 1;
      out.push({ page: p.page, nth, ...snippet(p.chars, from, to) });
    }
  }
  return out;
}

/** The text of `chars` around characters `from` to `to`, on one line. */
function snippet(chars: readonly string[], from: number, to: number): { before: string; hit: string; after: string } {
  const start = Math.max(0, from - BEFORE);
  const end = Math.min(chars.length, to + AFTER);
  let before = oneLine(chars.slice(start, from).join("")).trimStart();
  let after = oneLine(chars.slice(to, end).join("")).trimEnd();
  // Cut at a space rather than in a word, where there's one to cut at.
  if (start > 0) before = "…" + before.replace(/^\S*\s/, "");
  if (end < chars.length) after = after.replace(/\s\S*$/, "") + "…";
  return { before, hit: oneLine(chars.slice(from, to).join("")), after };
}

/** Line breaks and runs of spaces as one space. */
function oneLine(text: string): string {
  return text.replace(/\s+/g, " ");
}

/** A match's text around it, as one line. */
export function snippetText(m: Match | undefined): string {
  return m ? m.before + m.hit + m.after : "";
}

/** What the list's heading says about the matches. */
export function matchesSummary(matches: readonly Match[], most = MAX_MATCHES, locale?: string): string {
  if (matches.length === 0) return "No matches";
  const pages = new Set(matches.map((m) => m.page)).size;
  const count = matches.length >= most ? `The first ${numberText(most, locale)} matches` : countText(matches.length, "match", "matches", locale);
  return `${count} on ${countText(pages, "page", "pages", locale)}`;
}
