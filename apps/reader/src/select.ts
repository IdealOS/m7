// Selecting text on a document's pages, and copying it: as text, or as a link
// to the place (`doc:<id>#page=3&text=...`) that the Editor's preview, or
// anything else that opens documents, follows back here.
//
// A page's text and where it is comes from pdfd when the page is first pressed
// (or a link's text is looked for on it). What's selected is worked out from
// where the press and drag are, in points, once the text is there, so a press
// before it arrives isn't lost.

import { links, memo, path, pdf, rect, setClipboard, signal, untrack, type UiNode } from "@idealos/sdk";
import { boxes, find, hit, isEmpty, selectedText, type Line, type Selection } from "./selection.ts";

/** The selection's colour, over the white of a page in either theme. */
const SELECTION = "#ffb43270";

/** What's selected: a press dragged across a page (points from its top left),
 * or text a link named, found on its page. */
type Picked =
  | { kind: "press"; page: number; ax: number; ay: number; fx: number; fy: number }
  | { kind: "found"; page: number; s: Selection };

export interface TextSelection {
  /** What draws page `n`'s selection and takes presses on it: nodes for a
   * group the page's size, over the page. */
  overlay(n: number, size: () => { width: number; height: number }): UiNode[];
  /** Whether anything is selected. */
  any(): boolean;
  /** Put the selected text on the clipboard. */
  copy(): void;
  /** Put a link to the selected text on the clipboard: Markdown, and HTML. */
  copyLink(): void;
  /** Show the text a link names, on its page, as the selection: its `nth`
   * place there (from 0), if given. `missing` is what to say if it isn't
   * there. */
  show(place: links.PdfPlace, options?: { nth?: number; missing?: string }): void;
  /** Forget the selection. */
  clear(): void;
}

export interface TextSelectionProps {
  /** The Document's id, for links. */
  doc: string;
  /** What links call it. */
  title: string;
  d: pdf.PdfDocument;
  /** Logical pixels per point, as the pages are drawn now. */
  scale: () => number;
  /** Something went wrong, for the user. */
  onError: (message: string) => void;
}

export function textSelection(p: TextSelectionProps): TextSelection {
  // Each page's lines once read: a page being read has a promise.
  const [texts, setTexts] = signal<ReadonlyMap<number, Line[]>>(new Map());
  const reading = new Map<number, Promise<Line[]>>();
  const linesOf = (n: number): Promise<Line[]> => {
    const had = reading.get(n);
    if (had) return had;
    const asked = p.d.text(n).then(
      (t) => {
        setTexts(new Map([...untrack(texts), [n, t.lines]]));
        return t.lines;
      },
      (e: Error) => {
        reading.delete(n);
        p.onError(`The text of page ${n} couldn't be read: ${e.message}`);
        return [] as Line[];
      },
    );
    reading.set(n, asked);
    return asked;
  };

  const [picked, setPicked] = signal<Picked | null>(null);
  // The selection on its page, once the page's text is there.
  const selection = memo(() => {
    const pk = picked();
    if (!pk) return null;
    if (pk.kind === "found") return { page: pk.page, s: pk.s };
    const lines = texts().get(pk.page);
    if (!lines) return null;
    const anchor = hit(lines, pk.ax, pk.ay);
    const focus = hit(lines, pk.fx, pk.fy);
    return anchor && focus ? { page: pk.page, s: { anchor, focus } } : null;
  });
  const text = () => {
    const sel = selection();
    return sel ? selectedText(texts().get(sel.page) ?? [], sel.s) : "";
  };
  const any = () => {
    const sel = selection();
    return sel !== null && !isEmpty(sel.s) && text().trim() !== "";
  };

  const report = (e: Error) => p.onError(`It couldn't be copied: ${e.message}`);
  const copy = () => {
    if (any()) void setClipboard({ text: text(), doc: p.doc }).catch(report);
  };
  const copyLink = () => {
    const sel = selection();
    if (!sel || !any()) return;
    const place = { page: sel.page, text: text() };
    const href = links.docHref(p.doc, links.pdfPlaceText(place));
    const words = links.tidy(text());
    const html = `<a href="${escape(href)}">${escape(words)}</a>`;
    void setClipboard({ text: links.pdfMarkdownLink(p.doc, p.title, place), html, doc: p.doc }).catch(report);
  };

  // The latest asked to be shown: one asked before it, whose page's text comes
  // later, doesn't take its place.
  let showing = 0;
  const show = (place: links.PdfPlace, options: { nth?: number; missing?: string } = {}) => {
    const mine = ++showing;
    if (!place.text) return setPicked(null);
    const want = place.text;
    void linesOf(place.page).then((lines) => {
      if (mine !== showing) return;
      const s = find(lines, want, options.nth);
      if (s) setPicked({ kind: "found", page: place.page, s });
      else {
        setPicked(null);
        p.onError(options.missing ?? `The linked text isn't on page ${place.page} any more.`);
      }
    });
  };

  const overlay = (n: number, size: () => { width: number; height: number }): UiNode[] => {
    // The selection's boxes as one shape, in px: a path, as paths draw over
    // a page (a surface), where rects draw under it.
    const shape = () => {
      const sel = selection();
      if (!sel || sel.page !== n) return "";
      const k = p.scale();
      return boxes(texts().get(n) ?? [], sel.s)
        .map((b) => `M${r(b.x0 * k)} ${r(b.y0 * k)}H${r(b.x1 * k)}V${r(b.y1 * k)}H${r(b.x0 * k)}Z`)
        .join("");
    };
    const toPoints = (px: number) => px / p.scale();
    return [
      path({ x: 0, y: 0, w: () => size().width, h: () => size().height, d: shape, fill: SELECTION, hidden: () => shape() === "" }),
      // Takes the presses: a drag selects, a click clears.
      rect({
        x: 0,
        y: 0,
        w: () => size().width,
        h: () => size().height,
        color: "transparent",
        contextMenu: () => (any() ? ["Copy", "Copy Link"] : []),
        onContextMenu: (item) => (item === "Copy" ? copy() : copyLink()),
        onTrack: (e) => {
          const x = toPoints(e.x);
          const y = toPoints(e.y);
          if (e.phase === "start") {
            void linesOf(n);
            setPicked({ kind: "press", page: n, ax: x, ay: y, fx: x, fy: y });
            return;
          }
          const pk = untrack(picked);
          if (pk?.kind !== "press" || pk.page !== n) return;
          if (e.phase === "cancel") setPicked(null);
          else setPicked({ ...pk, fx: x, fy: y });
        },
      }),
    ];
  };

  return { overlay, any, copy, copyLink, show, clear: () => setPicked(null) };
}

/** A coordinate for path data: to a tenth of a pixel. */
const r = (v: number) => Math.round(v * 10) / 10;

/** `text` safe in HTML text and in a quoted attribute. */
function escape(text: string): string {
  return text.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]!);
}
