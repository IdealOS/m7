// The bookmarks and history of a browser window: the live lists, the sidebar
// that shows them, its dialogs, and the star. Web and Web Lite both use it, on
// the same documents, so a page kept or opened in one shows in the other.

import { db, memo, onCleanup, signal, textControl, type Query, type UiNode } from "@idealos/sdk";
import { BOOKMARK, bookmarkFor, bookmarkOf, titleFor, type Bookmark } from "./bookmarks.ts";
import { DAY_MS, historyRows, KEEP_DAYS, LIST_LIMIT, VISIT, visitOf } from "./history.ts";
import { clearDialog, renameDialog, sidebar, type Tab } from "./sidebar.ts";

export interface SavedProps {
  /** Where the page shown is, or undefined while there's none. */
  address: () => string | undefined;
  /** The page's title, if it has one. */
  title: () => string | undefined;
  /** Go to a bookmark or a page in the history. */
  onOpen: (url: string) => void;
  /** Run a write, saying "Couldn't `what`" if it fails. */
  write: (what: string, change: () => Promise<unknown>) => void;
}

/** Call it while building the window: it closes its live lists with it. */
export function savedPages(p: SavedProps) {
  const docs = db.live({ type: BOOKMARK, orderBy: [["$created", "asc"]], limit: 1000 });
  onCleanup(() => docs.close());
  const bookmarks = memo(() => docs().flatMap((d) => bookmarkOf(d) ?? []));
  const current = memo(() => {
    const url = p.address();
    return url === undefined ? undefined : bookmarkFor(bookmarks(), url);
  });

  const history = db.live({ type: VISIT, orderBy: [["$created", "desc"]], limit: LIST_LIMIT });
  onCleanup(() => history.close());
  const [query, setQuery] = signal("");
  // Day headings ("Today") move on at midnight.
  const [now, setNow] = signal(Date.now());
  const tick = setInterval(() => setNow(Date.now()), 60_000);
  onCleanup(() => clearInterval(tick));
  const allVisits = memo(() => history().flatMap((d) => visitOf(d) ?? []));
  const rows = memo(() => historyRows(allVisits(), query(), now()));

  const [shown, setShown] = signal(true);
  const [tab, setTab] = signal<Tab>("bookmarks");
  const [clearing, setClearing] = signal(false);
  const [clearBusy, setClearBusy] = signal(false);
  const [renaming, setRenaming] = signal<Bookmark | null>(null);
  const search = textControl();

  // A second click on the star before the live query shows the first one's
  // bookmark would make another; this holds it until the write is done.
  let starring = false;
  const toggleStar = () => {
    const url = p.address();
    if (starring || url === undefined) return;
    const had = current();
    starring = true;
    p.write(had ? "remove the bookmark" : "add the bookmark", async () => {
      try {
        if (had) await db.remove(had.id);
        else await db.put(BOOKMARK, { url, title: titleFor(p.title(), url) });
      } finally {
        starring = false;
      }
    });
  };

  return {
    /** The bookmark for the page shown, if it has one. */
    current,
    toggleStar,
    /** Whether the sidebar is open, and which list it shows. */
    shown,
    tab,
    toggleSidebar: () => setShown(!shown()),
    showTab(t: Tab) {
      setShown(true);
      setTab(t);
    },
    /** The history's search field, to focus from code. */
    search,
    sidebar: (): UiNode =>
      sidebar({
        shown,
        tab,
        onTab: setTab,
        bookmarks: {
          list: bookmarks,
          current,
          onOpen: (b) => p.onOpen(b.url),
          onRename: setRenaming,
          onDelete: (b) => p.write("delete the bookmark", () => db.remove(b.id)),
        },
        history: {
          rows,
          any: () => allVisits().length > 0,
          query,
          search,
          onQuery: setQuery,
          onOpen: (v) => p.onOpen(v.url),
          onBookmark: (v) => {
            if (bookmarkFor(bookmarks(), v.url)) return;
            p.write("add the bookmark", () => db.put(BOOKMARK, { url: v.url, title: titleFor(v.title, v.url) }));
          },
          onDelete: (v) => p.write("delete it from the history", () => forgetPage(v.url)),
          onClear: () => setClearing(true),
        },
      }),
    dialogs: (): UiNode[] => [
      renameDialog({
        target: renaming,
        onSave: (b, name) => {
          setRenaming(null);
          p.write("rename the bookmark", () => db.update(b.id, { title: name }));
        },
        onCancel: () => setRenaming(null),
      }),
      clearDialog({
        shown: clearing,
        busy: clearBusy,
        onClear: () => {
          setClearBusy(true);
          p.write("clear the history", () =>
            removeAll({ type: VISIT }).finally(() => {
              setClearBusy(false);
              setClearing(false);
            }),
          );
        },
        onCancel: () => setClearing(false),
      }),
    ],
  };
}

/** Put the page at `url` in the history. A failure is only logged. */
export function keepVisit(url: string, title: string | undefined): void {
  db.put(VISIT, title ? { url, title } : { url }).catch((e: unknown) =>
    console.error("Couldn't keep the visit:", e instanceof Error ? e.message : e),
  );
}

/** Forget visits older than {@link KEEP_DAYS}. A failure leaves them for next time. */
export async function forgetOld(): Promise<void> {
  try {
    await removeAll({ type: VISIT, where: { $created: { $lt: Date.now() - KEEP_DAYS * DAY_MS } } });
  } catch (e) {
    console.error("Couldn't forget old history:", e instanceof Error ? e.message : e);
  }
}

/** Forget every visit to the page at `url`. */
function forgetPage(url: string): Promise<void> {
  return removeAll({ type: VISIT, where: { url } });
}

/** Remove every document `q` finds, a batch at a time. */
async function removeAll(q: Pick<Query, "type" | "where">): Promise<void> {
  for (;;) {
    const docs = await db.query({ ...q, limit: 200 });
    if (docs.length === 0) return;
    for (const d of docs) await db.remove(d.id);
  }
}
