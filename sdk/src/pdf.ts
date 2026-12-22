// PDF documents, through the `pdf` service (it needs the `service:pdf` grant).
// Open a `Document`, then show each page in a `surface` node (`service: "pdf"`,
// `id: pageId(doc.id, n)`, and `input: false`): pdfd draws the page to fit the
// node, so the app only lays the pages out. The document is read as the app,
// so it opens only one the app may read.

import { request, stream } from "./bus.ts";
import type { RequestError } from "./bus.ts";
import type { DocEvent, PageSizes, TextLine, TextResult } from "./protocol.ts";

export type { TextLine, TextResult };

/** A page's size in points (1/72 inch). */
export interface PageSize {
  width: number;
  height: number;
}

export interface PdfDocument {
  /** The session's id at pdfd, for `pageId`. */
  readonly id: string;
  readonly pages: number;
  /** Every page's size, in order: `sizes[0]` is page 1's. */
  readonly sizes: readonly PageSize[];
  /** Resolves when the document closes: closed by the app, or the worker gave up (with why). */
  readonly closed: Promise<string | undefined>;
  /** Page `page`'s (from 1) text and where each line and character is, in
   * points from the page's top left: to select text on the page. A turned
   * page has none yet (`turned`). */
  text(page: number): Promise<TextResult>;
  close(): void;
}

export interface DocumentListener {
  /** Page `page` (from 1) couldn't be drawn; the others still can. */
  onFailed?: (page: number, reason: string) => void;
  /** Page `page` (from 1), on screen, is taking a while to draw (`slow`), or isn't
   * waited for any more: it's been drawn, it failed, or it's off the screen. */
  onSlow?: (page: number, slow: boolean) => void;
}

/** The surface id of page `page` (from 1) of the document opened as `id`. */
export function pageId(id: string, page: number): string {
  return `${id}/${page}`;
}

/** Page sizes from runs (`{width, height, count}`), one per page: at most
 * `pages` of them, and every page has one (the last size, or US Letter). */
export function expandSizes(runs: readonly PageSizes[], pages: number): PageSize[] {
  const sizes: PageSize[] = [];
  for (const r of runs) {
    for (let i = 0; i < r.count && sizes.length < pages; i++) sizes.push({ width: r.width, height: r.height });
  }
  const last = sizes.at(-1) ?? { width: 612, height: 792 };
  while (sizes.length < pages) sizes.push(last);
  return sizes;
}

/**
 * Open Document `doc`. Rejects with the error's `code`: `locked` (it needs a
 * password), `unreadable` (not a PDF pdfd can read), `not_found` or
 * `permission_denied` (the app may not read it), `limit_exceeded`.
 */
export function open(doc: string, listener: DocumentListener = {}): Promise<PdfDocument> {
  return new Promise((resolve, reject) => {
    let opened = false;
    let done = (_why?: string) => {};
    const closed = new Promise<string | undefined>((r) => (done = r));
    const cancel = stream<DocEvent>(
      "pdf",
      "open",
      { doc },
      (event) => {
        switch (event.event) {
          case "opened":
            opened = true;
            resolve({
              id: event.id,
              pages: event.pages,
              sizes: expandSizes(event.sizes, event.pages),
              closed,
              text: (page) => request<TextResult | null>("pdf", "text", { id: event.id, page }).then((r) => r ?? { lines: [] }),
              close: () => {
                cancel();
                done();
              },
            });
            break;
          case "slow":
          case "drawn":
            listener.onSlow?.(event.page, event.event === "slow");
            break;
          case "failed":
            listener.onSlow?.(event.page, false);
            listener.onFailed?.(event.page, event.reason);
            break;
          case "crashed":
            done(event.reason);
            break;
        }
      },
      (error?: RequestError) => {
        if (!opened) reject(error ?? new Error("the document closed before it opened"));
        done(error?.message);
      },
    );
  });
}
