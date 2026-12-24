// One document in a window: its pages in a list that scrolls like any other,
// each a surface pdfd draws, with a toolbar for the zoom and the page, and the
// table of contents beside them.

import {
  button,
  db,
  effect,
  group,
  hstack,
  links,
  label,
  listControl,
  memo,
  onCleanup,
  openWindow,
  pdf,
  printing,
  rect,
  root,
  signal,
  surface,
  textField,
  toolbar,
  untrack,
  virtualList,
  vstack,
  type AppAction,
  type AppWindow,
  type UiNode,
} from "@idealos/sdk";
import { layout, pageShown, pageTyped, percent, zoomIn, zoomOut, type Size, type Zoom } from "./layout.ts";
import { entriesFrom } from "./contents.ts";
import { details, DETAILS_WIDTH } from "./details.ts";
import { finder, FIND_WIDTH } from "./find.ts";
import { textSelection } from "./select.ts";
import { outline, SIDEBAR_WIDTH } from "./outline.ts";
import type { Places } from "./store.ts";
import style from "./style.css";

/** The toolbar's height, taken from the window's for the pages' view. */
const TOOLBAR = 44;
/** How long the page stays put before it's remembered. */
const REMEMBER_AFTER_MS = 1000;
const WIDTH = 900;
/** Short enough for an 800 px screen, with the menu bar and title bar. */
const HEIGHT = 700;

/** A document's window, and a way to show a place in it (a link's). */
export interface ReaderWindow {
  win: AppWindow;
  go(place: links.PdfPlace): void;
}

/** Show Document `doc` in a window of its own, at `place` (a link's page and
 * text) if given, else at the page and zoom it was left at. Resolves with the
 * window once it's open. */
export async function openReader(doc: string, places: Places, place?: links.PdfPlace | null): Promise<ReaderWindow> {
  // Pages pdfd couldn't draw, and why: heard from the moment it opens.
  const [failed, setFailed] = signal<ReadonlyMap<number, string>>(new Map());
  const onFailed = (n: number, why: string) => setFailed(new Map([...untrack(failed), [n, why]]));
  // Pages on screen that are taking a while to draw.
  const [slow, setSlow] = signal<ReadonlySet<number>>(new Set());
  const onSlow = (n: number, is: boolean) => {
    if (untrack(slow).has(n) === is) return;
    const pages = new Set(untrack(slow));
    if (is) pages.add(n);
    else pages.delete(n);
    setSlow(pages);
  };
  const [info, opened] = await Promise.all([
    db.get(doc).catch(() => undefined),
    pdf.open(doc, { onFailed, onSlow }).then(
      (d) => ({ ok: true as const, d }),
      (e: Error & { code?: string }) => ({ ok: false as const, why: whyNot(e) }),
    ),
    places.loaded,
  ]);
  const title = typeof info?.data.title === "string" && info.data.title.trim() ? info.data.title.trim() : "Document";
  if (!opened.ok) return { win: await problemWindow(doc, title, opened.why), go: () => {} };
  const d = opened.d;
  const left = places.get(doc);
  const start = place && place.page <= d.pages ? place.page : left && left.page <= d.pages ? left.page : 1;
  const entries = entriesFrom(info?.data.outline, d.pages);

  // Remembered once the page has stayed put a moment, and when the window
  // closes. (Declared before the window: building it reports the first place.)
  let timer: number | undefined;
  let last: { page: number; zoom: Zoom } = { page: start, zoom: left?.zoom ?? { fit: "width" } };
  const [view, setView] = signal<Size>({ width: WIDTH, height: HEIGHT });
  // What can be asked of it, by name: set once its pages are built.
  let actions: AppAction[] = [];
  // Shows a link's place: set once the pages are built.
  let go = (_: links.PdfPlace) => {};
  const menu = ["find", "find-next", "find-previous", "app.copy-link", "app.details", "print", "zoom-in", "zoom-out", "zoom-reset"].map((action) => ({ action }));
  const win = await openWindow({ title, width: WIDTH, height: HEIGHT, style, menu, actions: () => actions, keep: () => ({ doc }) }, () =>
    pagesView({ doc, title, place, onGo: (g) => (go = g), data: info?.data, d, start, startZoom: left?.zoom ?? { fit: "width" }, entries, view, failed, slow, onPlace: (place) => remember(place), onActions: (a) => (actions = a) }),
  );
  root(() => effect(() => setView(win.size())));

  function remember(place: { page: number; zoom: Zoom }) {
    last = place;
    if (timer !== undefined) clearTimeout(timer);
    timer = setTimeout(() => {
      timer = undefined;
      places.save(doc, last);
    }, REMEMBER_AFTER_MS);
  }
  void win.closed.then(() => {
    if (timer !== undefined) {
      clearTimeout(timer);
      places.save(doc, last);
    }
    d.close();
  });
  return { win, go: (where) => go(where) };
}

interface PagesProps {
  /** The Document's id. */
  doc: string;
  /** What it's called, for links to it. */
  title: string;
  /** A link's place to show to begin with, if it was opened by one. */
  place?: links.PdfPlace | null;
  /** Told once how to show a link's place later. */
  onGo: (go: (place: links.PdfPlace) => void) => void;
  /** Its data when the window opened, if it could be read. */
  data: Record<string, unknown> | undefined;
  d: pdf.PdfDocument;
  /** The page to start at, from 1. */
  start: number;
  startZoom: Zoom;
  entries: ReturnType<typeof entriesFrom>;
  /** The window's content size. */
  view: () => Size;
  /** Pages that couldn't be drawn, and why. */
  failed: () => ReadonlyMap<number, string>;
  /** Pages on screen that are taking a while to draw. */
  slow: () => ReadonlySet<number>;
  onPlace: (place: { page: number; zoom: Zoom }) => void;
  /** Told once what can be done here. */
  onActions: (actions: AppAction[]) => void;
}

function pagesView(p: PagesProps): UiNode {
  const { d } = p;
  const [zoom, setZoom] = signal<Zoom>(p.startZoom);
  const [page, setPage] = signal(p.start);
  const [showOutline, setShowOutline] = signal(p.entries.length > 0);
  // The title, author, summary and tags, beside the pages.
  const [showDetails, setShowDetails] = signal(false);
  const [detailsError, setDetailsError] = signal("");
  // Finding words, beside the pages.
  const [showFind, setShowFind] = signal(false);
  // Text selected on the pages, and links to it.
  const [selectError, setSelectError] = signal("");
  // Why pdfd gave up on the document (its worker kept failing), if it did.
  const [closedWhy, setClosedWhy] = signal<string | undefined>(undefined);
  const { failed, slow } = p;
  const pages = listControl();
  let shown = true;
  onCleanup(() => (shown = false));
  void d.closed.then((why) => {
    if (shown && why !== undefined) setClosedWhy(why);
  });

  // How many print jobs are shown over the pages.
  const [printRows, setPrintRows] = signal(0);
  const pagesView = memo(() => {
    const v = p.view();
    return { width: v.width - (showOutline() ? SIDEBAR_WIDTH : 0) - (showDetails() ? DETAILS_WIDTH : 0) - (showFind() ? FIND_WIDTH : 0), height: v.height - TOOLBAR - printRows() * printing.STATUS_ROW };
  }, (a, b) => a.width === b.width && a.height === b.height);
  const shape = memo(() => layout(zoom(), pagesView(), d.sizes));
  const selecting = textSelection({ doc: p.doc, title: p.title, d, scale: () => shape().scale, onError: setSelectError });

  // A new row height (a zoom, or a resize when fitting) would leave the list
  // scrolled by the same pixels, so somewhere else: go back to the page.
  effect(() => {
    shape().rowHeight;
    untrack(() => pages.scrollTo(page() - 1));
  });
  effect(() => p.onPlace({ page: page(), zoom: zoom() }));

  const go = (n: number) => {
    setPage(n);
    pages.scrollTo(n - 1);
  };
  const goToPlace = (place: links.PdfPlace) => {
    setSelectError("");
    go(Math.min(Math.max(1, place.page), d.pages));
    selecting.show(place);
  };
  p.onGo(goToPlace);
  const finding = finder({
    doc: p.doc,
    pages: d.pages,
    shown: showFind,
    onGo: (m) => {
      setSelectError("");
      go(m.page);
      selecting.show({ page: m.page, text: m.hit }, { nth: m.nth, missing: `The match can't be marked on page ${m.page}: its text isn't where the page draws it.` });
    },
  });
  const openFind = () => {
    setShowFind(true);
    finding.open();
  };
  if (p.place) selecting.show(p.place);
  // The page stays: the effect above scrolls back to it at the new size.
  const keepPage = (z: Zoom) => setZoom(z);

  const [printError, setPrintError] = signal("");
  const print = () => {
    setPrintError("");
    printing.print(p.doc).catch((e: Error & { code?: string }) => {
      // Its dialog is already showing: nothing's wrong.
      if (e.code !== "limit_exceeded") setPrintError(`This document couldn't be printed: ${e.message}`);
    });
  };

  p.onActions([
    { id: "find", run: openFind },
    { id: "find-next", run: () => finding.step(1) },
    { id: "find-previous", run: () => finding.step(-1) },
    { id: "app.copy-link", label: "Copy Link", get enabled() { return selecting.any(); }, run: selecting.copyLink },
    { id: "app.details", label: "Show Details", run: () => setShowDetails(!showDetails()) },
    { id: "print", run: print },
    { id: "zoom-in", run: () => keepPage(zoomIn(shape().scale)) },
    { id: "zoom-out", run: () => keepPage(zoomOut(shape().scale)) },
    { id: "zoom-reset", label: "Fit Width", run: () => keepPage({ fit: "width" }) },
  ]);

  const list = virtualList(
    {
      count: d.pages,
      rowHeight: () => shape().rowHeight,
      // A page zoomed wider than the view scrolls sideways.
      contentWidth: () => shape().width,
      overscan: 1,
      scrollKeys: true,
      control: pages,
      grow: 1,
      class: "pages",
      onVisibleRows: (first, last, atEnd) => setPage(pageShown(first, last, atEnd)),
    },
    (i) => pageRow(i + 1),
  );
  pages.focus();

  function pageRow(n: number): UiNode {
    const size = () => shape().pages[n - 1];
    return hstack(
      { w: "fill", h: () => shape().rowHeight, justify: "center", align: "center" },
      group(
        { w: () => size().width, h: () => size().height, hidden: () => failed().has(n) },
        surface({
          service: "pdf",
          id: pdf.pageId(d.id, n),
          x: 0,
          y: 0,
          w: () => size().width,
          h: () => size().height,
          input: false,
          class: "page",
        }),
        vstack(
          { w: () => size().width, h: () => size().height, class: "page drawing", hidden: () => !slow().has(n) },
          // In the middle of what a page scrolled to its top shows: the middle of
          // a page bigger than the view may be out of sight.
          vstack(
            { w: () => Math.min(size().width, pagesView().width), h: () => Math.min(size().height, pagesView().height), justify: "center", align: "center" },
            label({ text: "Drawing…", color: "$muted" }),
          ),
        ),
        // The selection over the page, and what takes presses to select.
        ...selecting.overlay(n, size),
      ),
      vstack(
        { w: () => size().width, h: () => size().height, class: "page broken", justify: "center", align: "center", hidden: () => !failed().has(n) },
        label({ text: `Page ${n} couldn't be drawn`, color: "$muted" }),
        label({ text: () => failed().get(n) ?? "", color: "$muted", size: 12, max_w: () => size().width - 24 }),
      ),
    );
  }

  return vstack(
    { grow: 1, onCopy: selecting.copy },
    toolbar(
      {},
      button({
        icon: "panel-left",
        class: () => (showOutline() ? "on" : ""),
        hidden: p.entries.length === 0,
        onClick: () => setShowOutline(!showOutline()),
      }),
      button({ icon: "zoom-out", onClick: () => keepPage(zoomOut(shape().scale)) }),
      label({ text: () => `${percent(shape().scale)}%`, w: 48, align: "center" }),
      button({ icon: "zoom-in", onClick: () => keepPage(zoomIn(shape().scale)) }),
      button({
        icon: "move-horizontal",
        class: () => (isFit(zoom(), "width") ? "on" : ""),
        onClick: () => keepPage({ fit: "width" }),
      }),
      button({
        icon: "scan",
        class: () => (isFit(zoom(), "page") ? "on" : ""),
        onClick: () => keepPage({ fit: "page" }),
      }),
      rect({ grow: 1, h: 1 }),
      button({ icon: "link", label: "Copy Link", hidden: () => !selecting.any(), onClick: selecting.copyLink }),
      button({ icon: "printer", label: "Print", onClick: print }),
      button({ icon: "search", label: "Find", class: () => (showFind() ? "on" : ""), onClick: () => (showFind() ? setShowFind(false) : openFind()) }),
      button({ icon: "info", label: "Details", class: () => (showDetails() ? "on" : ""), onClick: () => setShowDetails(!showDetails()) }),
      textField({
        value: () => String(page()),
        w: 56,
        onSubmit: (typed) => {
          const n = pageTyped(typed, d.pages);
          if (n !== undefined) go(n);
          pages.focus();
        },
      }),
      label({ text: `of ${d.pages}`, color: "$muted" }),
    ),
    printing.status(setPrintRows),
    hstack(
      { grow: 1, align: "stretch" },
      outline({ entries: p.entries, shown: showOutline, page, onGo: go }),
      vstack(
        { grow: 1 },
        vstack(
          { padding: 8, hidden: () => closedWhy() === undefined },
          label({ text: () => `This document was closed: ${closedWhy() ?? ""}`, class: "err" }),
        ),
        vstack({ padding: 8, hidden: () => printError() === "" }, label({ text: printError, class: "err" })),
        vstack({ padding: 8, hidden: () => detailsError() === "" }, label({ text: detailsError, class: "err" })),
        vstack({ padding: 8, hidden: () => selectError() === "" }, label({ text: selectError, class: "err" })),
        list,
      ),
      finding.node,
      details({ doc: p.doc, data: p.data, shown: showDetails, onError: setDetailsError }),
    ),
  );
}

function isFit(z: Zoom, fit: "width" | "page"): boolean {
  return "fit" in z && z.fit === fit;
}

/** A window saying why the document can't be shown. */
function problemWindow(doc: string, title: string, why: string): Promise<AppWindow> {
  return openWindow({ title, width: 420, height: 160, style, keep: () => ({ doc }) }, () =>
    vstack(
      { grow: 1, padding: 20, gap: 8, justify: "center" },
      label({ text: title, weight: "bold", size: 16, truncate: true }),
      label({ text: why, color: "$muted", max_w: 380 }),
    ),
  );
}

/** Why pdf.open refused, for the user. */
function whyNot(e: Error & { code?: string }): string {
  switch (e.code) {
    case "locked":
      return "This PDF needs a password, which the Reader can't take yet.";
    case "unreadable":
      return `This file couldn't be read as a PDF. (${e.message})`;
    case "not_found":
    case "permission_denied":
      return "The Reader may not open this document.";
    case "limit_exceeded":
      return "Too many documents are open. Close one and try again.";
    default:
      return `The document couldn't be opened: ${e.message}`;
  }
}
