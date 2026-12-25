// Finding words in the document, beside its pages: a search field and the
// matches, each with its page and the text around it. Choosing one (a click, the
// arrows, Return in the field, Find Next) goes to its page with it selected.
// The text searched is the DocumentTexts import stored, read when Find is first
// opened, so a document imported before this needs nothing more.

import { db, label, listStatus, memo, signal, textControl, textField, virtualList, vstack, type UiNode } from "@idealos/sdk";
import { indexPages, matchesIn, matchesSummary, snippetText, type Match, type PageText } from "./matches.ts";

/** How wide the matches are. */
export const FIND_WIDTH = 280;
/** Each match's height: its page over its text. */
const ROW = 44;
/** Pages read at a time: a page's text is at most 64 KB, and a reply at most 4 MB. */
const BATCH = 50;

export interface FindProps {
  /** The Document's id. */
  doc: string;
  /** How many pages it has. */
  pages: number;
  shown: () => boolean;
  /** Go to a match's page and select it there. */
  onGo: (match: Match) => void;
}

export interface Finder {
  node: UiNode;
  /** Show the search field, and put the keyboard in it. */
  open(): void;
  /** Go to the next match (`1`) or the one before (`-1`), round the ends. */
  step(by: 1 | -1): void;
}

/** The pages' text, as it's read. */
type Texts = { kind: "unread" } | { kind: "reading" } | { kind: "read"; pages: PageText[] } | { kind: "failed"; why: string };

export function finder(p: FindProps): Finder {
  const [query, setQuery] = signal("");
  const [texts, setTexts] = signal<Texts>({ kind: "unread" });
  // The match gone to last, by its place in the list.
  const [current, setCurrent] = signal(-1);
  const field = textControl();

  const indexed = memo(() => {
    const t = texts();
    return t.kind === "read" ? indexPages(t.pages) : [];
  });
  const matches = memo(() => matchesIn(indexed(), query()));

  const read = () => {
    if (texts().kind !== "unread") return;
    setTexts({ kind: "reading" });
    readTexts(p.doc, p.pages).then(
      (pages) => setTexts({ kind: "read", pages }),
      (e: Error) => setTexts({ kind: "failed", why: e.message }),
    );
  };

  const choose = (i: number) => {
    const m = matches()[i];
    if (!m) return;
    setCurrent(i);
    p.onGo(m);
  };
  const step = (by: 1 | -1) => {
    const n = matches().length;
    if (n === 0) return;
    const at = current();
    choose(at < 0 ? (by > 0 ? 0 : n - 1) : (at + by + n) % n);
  };

  const status = (): string => {
    const t = texts();
    if (t.kind === "failed") return `The text couldn't be read: ${t.why}`;
    if (t.kind !== "read") return "";
    if (t.pages.length === 0) return "This document has no text to search.";
    if (query().trim() === "") return "Type to find words in this document.";
    return matches().length === 0 ? "No matches." : "";
  };
  const heading = () => {
    const n = matches().length;
    if (n === 0) return "";
    const at = current();
    return at < 0 ? matchesSummary(matches()) : `${at + 1} of ${matchesSummary(matches()).replace(/^The first /, "")}`;
  };

  const node = vstack(
    { w: FIND_WIDTH, padding: [10, 0], gap: 6, class: "sidebar", hidden: () => !p.shown() },
    vstack({ padding: [0, 8] }, label({ text: "Find", size: 12, color: "$muted", weight: "bold" })),
    vstack(
      { padding: [0, 8] },
      textField({
        search: true,
        placeholder: "Find in this document",
        control: field,
        value: query,
        onChange: (text) => {
          setQuery(text);
          setCurrent(-1);
        },
        // Return goes to the next match.
        onSubmit: () => step(1),
      }),
    ),
    vstack({ padding: [0, 8], hidden: () => heading() === "" }, label({ text: heading, size: 12, color: "$muted", truncate: true })),
    listStatus({ padding: [0, 8], loading: () => texts().kind === "reading", empty: status }),
    virtualList(
      {
        count: () => matches().length,
        rowHeight: ROW,
        selectable: "single",
        selected: () => (current() < 0 ? [] : [current()]),
        grow: 1,
        hidden: () => matches().length === 0,
        onSelectionChange: ([row]) => {
          if (row !== undefined && row !== current()) choose(row);
        },
        onActivate: choose,
      },
      (i) => matchRow(() => matches()[i]),
    ),
  );

  return {
    node,
    open: () => {
      read();
      field.focusAll();
    },
    step,
  };
}

/** One match: its page, over the text around it on one line. */
function matchRow(m: () => Match | undefined): UiNode {
  return vstack(
    { h: ROW, padding: [4, 10], gap: 2, justify: "center" },
    label({ text: () => `Page ${m()?.page ?? ""}`, size: 11, color: "$muted" }),
    label({ text: () => snippetText(m()), truncate: true }),
  );
}

/** Every page's stored text, a batch of pages at a time. */
async function readTexts(doc: string, pages: number): Promise<PageText[]> {
  const out: PageText[] = [];
  for (let from = 1; from <= pages; from += BATCH) {
    const docs = await db.query({
      type: "DocumentText",
      where: { document: { $link: doc }, page: { $gte: from, $lt: from + BATCH } },
      fields: ["page", "text"],
      limit: BATCH,
    });
    for (const d of docs) out.push({ page: Number(d.data.page), text: String(d.data.text ?? "") });
  }
  return out;
}
