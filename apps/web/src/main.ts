// Web: pages drawn by Servo. The app opens a page with the `web` service and
// shows it in a `surface` node; browser-host draws it and the compositor sends it
// the pointer and keys, so the app only has the address bar, the buttons and the
// bookmarks (`Bookmark` documents) in a sidebar. Other apps open addresses
// in it (session's `open_url`, for the `schemes` in its manifest): each one
// opened goes to the page.

import { button, db, hstack, memo, onCleanup, openWindow, opens, signal, surface, textField, toolbar, vstack, web } from "@idealos/sdk";
import { BOOKMARK, bookmarkFor, bookmarkOf, SEEDED_KEY, SEEDS, titleFor, type Bookmark } from "./bookmarks.ts";
import { gate } from "./ready.ts";
import { renameDialog, sidebar } from "./sidebar.ts";
import style from "./style.css";

const START = "https://servo.org";

const [address, setAddress] = signal(START);
const [title, setTitle] = signal<string | undefined>(undefined);
const [loading, setLoading] = signal(true);

// Addresses other apps open go to the page once its first load has started
// (see ready.ts); `navigate` is set once the page is open.
let navigate: (url: string) => void = () => {};
const opened = gate((url) => navigate(url), 10_000);

// Seeding waits on nothing the page needs, so the two go together.
const [page] = await Promise.all([
  web.open(START, {
    onUrl: (url) => {
      setAddress(url);
      opened.ready();
    },
    onTitle: setTitle,
    onLoad: (load) => {
      setLoading(load !== "complete");
      opened.ready();
    },
  }),
  seedOnce(),
]);

const win = await openWindow({ title: "Web", width: 1024, height: 720, style }, () => {
  const docs = db.live({ type: BOOKMARK, orderBy: [["$created", "asc"]], limit: 1000 });
  onCleanup(() => docs.close());
  const bookmarks = memo(() => docs().flatMap((d) => bookmarkOf(d) ?? []));
  const current = memo(() => bookmarkFor(bookmarks(), address()));

  const [showSidebar, setShowSidebar] = signal(true);
  const [renaming, setRenaming] = signal<Bookmark | null>(null);
  const [problem, setProblem] = signal("");

  /** Run a write, saying so if it fails. */
  const write = (what: string, change: () => Promise<unknown>) => {
    setProblem("");
    change().catch((e: unknown) => setProblem(`Couldn't ${what}: ${e instanceof Error ? e.message : String(e)}`));
  };

  // A second click on the star before the live query shows the first one's
  // bookmark would make another; this holds it until the write is done.
  let starring = false;
  const toggleStar = () => {
    if (starring) return;
    const url = address();
    const had = current();
    starring = true;
    write(had ? "remove the bookmark" : "add the bookmark", async () => {
      try {
        if (had) await db.remove(had.id);
        else await db.put(BOOKMARK, { url, title: titleFor(title(), url) });
      } finally {
        starring = false;
      }
    });
  };

  return vstack(
    { grow: 1 },
    toolbar(
      {},
      button({
        icon: "panel-left",
        class: () => (showSidebar() ? "on" : ""),
        onClick: () => setShowSidebar(!showSidebar()),
      }),
      button({ label: "‹", onClick: () => void page.back() }),
      button({ label: "›", onClick: () => void page.forward() }),
      button({ label: () => (loading() ? "…" : "↻"), onClick: () => void page.reload() }),
      textField({
        value: address,
        placeholder: "Type an address",
        grow: 1,
        onSubmit: (typed) => void page.navigate(typed),
      }),
      button({ icon: "star", class: () => (current() ? "on" : ""), onClick: toggleStar }),
    ),
    hstack(
      { grow: 1, align: "stretch" },
      sidebar({
        shown: showSidebar,
        bookmarks,
        current,
        problem,
        onOpen: (b) => void page.navigate(b.url),
        onRename: setRenaming,
        onDelete: (b) => write("delete the bookmark", () => db.remove(b.id)),
      }),
      surface({ service: "web", id: page.id, grow: 1 }),
    ),
    renameDialog({
      target: renaming,
      onSave: (b, name) => {
        setRenaming(null);
        write("rename the bookmark", () => db.update(b.id, { title: name }));
      },
      onCancel: () => setRenaming(null),
    }),
  );
});

// Addresses other apps open here (Feeds' "Open in Web"), the one it was
// started for first. Without session (run by hand), there are none.
navigate = (url) => void page.navigate(url).catch((e: unknown) => console.error("Web couldn't open", url, e));
const stopOpens = opens.onOpen(
  () => {},
  () => {},
  (url) => opened.send(url),
);

// Whichever ends first ends both: closing the window closes the page, and a page
// that crashed closes the window.
await Promise.race([win.closed, page.closed]);
stopOpens();
page.close();
win.close();

/** Make the first bookmarks, once ever: the Setting is written first, so a
 * failure part way leaves fewer bookmarks rather than doubles next time. A
 * failure (no permission, say) leaves the list as it is. */
async function seedOnce(): Promise<void> {
  try {
    const [marked, any] = await Promise.all([
      db.query({ type: "Setting", where: { key: SEEDED_KEY }, limit: 1 }),
      db.query({ type: BOOKMARK, limit: 1 }),
    ]);
    if (marked.length > 0) return;
    await db.put("Setting", { key: SEEDED_KEY, value: true });
    if (any.length > 0) return;
    for (const s of SEEDS) await db.put(BOOKMARK, s);
  } catch (e) {
    console.error("Web couldn't make the first bookmarks:", e instanceof Error ? e.message : e);
  }
}
