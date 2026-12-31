// A Markdown document's preview, beside its text or (in Notes) in place of it: the
// Markdown as an HTML page in an `html` node, with inline marks and links in place, and
// the documents that link to it ("Linked from") at the end. Following a `doc:` link
// opens that document (a note here; a PDF in the Reader, at the page and text it
// names), and a web or email address opens in the app for it. Pictures stored as blobs
// (`blob:<sha-256>`) are drawn from the blob.

import { appHost, button, db, each, effect, html, label, onCleanup, opens, scroll, signal, vstack, type Doc, type UiNode } from "moxonkit";
import { docTarget, followIn, isWebAddress } from "./links.ts";
import { blobImages, placedHref, toHtml } from "./markdown.ts";
import { titleOf, TYPE } from "./library.ts";

export interface PreviewProps {
  id: string;
  hidden: () => boolean;
  text: () => string;
  doc: () => Doc | undefined;
  docs: () => Doc[];
  open: (id: string) => void;
  fail: (e: Error) => void;
  /** Take the space there is, on the window's own background, rather than a column beside the text. */
  fill?: boolean;
}

/** Markdown's HTML as a page for an `html` node: normalized by app-host, as
 * first-party content (the Editor wrote all of its HTML; the note's own text is
 * escaped into it). */
export function page(md: string, places: string[] = [], clear = false): Promise<unknown> {
  const h = appHost() as { htmlString?(html: string): Promise<unknown> } | undefined;
  if (!h?.htmlString) return Promise.reject(new Error("the preview needs app-host"));
  return h.htmlString(toHtml(md, places, clear));
}

export function preview(p: PreviewProps): UiNode {
  // Made a moment after typing settles, not on every key. A page made for text
  // that has changed since is dropped.
  const [tree, setTree] = signal<unknown>(null);
  const [empty, setEmpty] = signal(true);
  const [images, setImages] = signal<Record<string, string>>({});
  // The places the page's links name (see placedHref).
  let places: string[] = [];
  let timer = -1;
  let asked = 0;
  effect(() => {
    const text = p.text();
    if (p.hidden()) return;
    clearTimeout(timer);
    timer = setTimeout(
      () => {
        const n = ++asked;
        const named: string[] = [];
        page(text, named, p.fill).then((t) => {
          if (n !== asked) return;
          places = named;
          setTree(t);
          setEmpty(text.trim() === "");
          setImages(blobImages(text));
        }, p.fail);
      },
      tree() === null ? 0 : 250,
    );
  });
  onCleanup(() => clearTimeout(timer));

  // What links here, asked again when this document changes.
  const [backlinks, setBacklinks] = signal<string[]>([]);
  effect(() => {
    if (p.hidden()) return;
    p.doc()?.updated;
    db.links(p.id).then((l) => setBacklinks([...new Set(l.incoming.filter((b) => b.type === TYPE).map((b) => b.id))]), p.fail);
  });

  const titleFor = (id: string) => {
    const d = p.docs().find((x) => x.id === id);
    return d ? titleOf(d) : "a document that's gone";
  };

  return scroll(
    { gap: 10, ...(p.fill ? { grow: 1 } : { w: 380 }), hidden: p.hidden },
    html({
      doc: tree,
      // The Editor's own HTML, normalized as first-party by htmlString.
      firstParty: true,
      images,
      source: () => `editor ${p.id}`,
      hidden: () => tree() === null || empty(),
      // A note opens here; anything else (a PDF, at the page and text a link
      // from the Reader names) in its own app.
      onLink: (l) => {
        const link = docTarget(placedHref(l.href, places));
        if (!link) {
          if (isWebAddress(l.href)) opens.openUrl(l.href).catch(p.fail);
          return;
        }
        const notes = new Set(p.docs().map((d) => d.id));
        if (followIn(link, notes) === "editor") p.open(link.id);
        else opens.open(link.id, link.at).catch(p.fail);
      },
    }),
    vstack({ padding: 16, hidden: () => !empty() }, label({ text: "Nothing to preview yet.", color: "$muted" })),
    vstack(
      { gap: 4, padding: [0, 16, 16, 16], hidden: () => backlinks().length === 0 },
      label({ text: "Linked from", size: 12, color: "$muted" }),
      each(backlinks, (id) => id, (id) => button({ label: () => `← ${titleFor(id())}`, onClick: () => p.open(id()) }), { gap: 4 }),
    ),
  );
}
