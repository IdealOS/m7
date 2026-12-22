// Web: pages drawn by Servo. The app opens a page with the `web` service and
// shows it in a `surface` node; browser-host draws it and the compositor sends it
// the pointer and keys, so the app only has the address bar, the buttons, and a
// sidebar of the bookmarks (`Bookmark` documents) and the history (a `PageVisit`
// document for each page opened). A key button fills the page's sign-in form
// from the password vault, through browser-host (passwords.ts). Other apps open
// addresses in it (session's `open_url`, for the `schemes` in its manifest):
// each one opened goes to the page. When there's no memory for a page, the
// window says so and offers to try again (opening.ts).

import {
  button,
  db,
  each,
  findAction,
  hstack,
  label,
  memo,
  menu,
  onCleanup,
  openWindow,
  opens,
  signal,
  surface,
  textControl,
  textField,
  toolbar,
  vstack,
  web,
  windowsKept,
  type AppAction,
  type LoginChoice,
  type PageLogins,
} from "@idealos/sdk";
import { BOOKMARK, bookmarkFor, comparable, bookmarkOf, SEEDED_KEY, SEEDS, titleFor, type Bookmark } from "./bookmarks.ts";
import { DAY_MS, historyRows, KEEP_DAYS, LIST_LIMIT, recorder, VISIT, visitOf } from "./history.ts";
import { type Asked, filledText, insecure, keyMenu, UNLOCK } from "./passwords.ts";
import { opening, startFrom, type Refusal } from "./opening.ts";
import { clearDialog, fillDialog, renameDialog, sidebar, type Tab } from "./sidebar.ts";
import style from "./style.css";

const START = "https://servo.org";

const [address, setAddress] = signal(START);
const [title, setTitle] = signal<string | undefined>(undefined);
const [loading, setLoading] = signal(true);

// The page, once it's open, and why there's none if it was refused.
const [page, setPage] = signal<web.Page | null>(null);
const [refused, setRefused] = signal<Refusal | null>(null);
// The page closed: crashed, or browser-host went.
let pageClosed = () => {};
const pageGone = new Promise<void>((r) => (pageClosed = r));

// What the vault has for the page shown, asked again as the page moves on.
const [found, setFound] = signal<PageLogins | null>(null);
let askLogins: () => void = () => {};
let asking: ReturnType<typeof setTimeout> | undefined;
const loginsSoon = () => {
  if (asking !== undefined) clearTimeout(asking);
  asking = setTimeout(() => {
    asking = undefined;
    askLogins();
  }, 400);
};

// Each page opened goes in the history once it has settled.
const visits = recorder((url, title) => {
  db.put(VISIT, title ? { url, title } : { url }).catch((e: unknown) =>
    console.error("Web couldn't keep the visit:", e instanceof Error ? e.message : e),
  );
});

// Addresses asked for go to the page once its first load has started (see
// ready.ts), or open it if it was refused.
const pages = opening<web.Page>({
  open: (url, ready) =>
    web.open(url, {
      onUrl: (url) => {
        // Another page's title isn't this one's (a link within the page keeps it).
        if (comparable(url) !== comparable(address())) {
          setTitle(undefined);
          setFound(null);
        }
        setAddress(url);
        visits.seen(url, title());
        ready();
      },
      onTitle: (t) => {
        setTitle(t);
        visits.seen(address(), t);
      },
      onLoad: (load) => {
        setLoading(load !== "complete");
        if (load === "complete") loginsSoon();
        ready();
      },
    }),
  onPage: (p) => {
    setPage(p);
    void p.closed.then(pageClosed);
  },
  onRefused: (why) => {
    setRefused(why);
    if (why) setLoading(false);
  },
  onFailed: (url, e) => console.error("Web couldn't open", url, e),
  fallbackMs: 10_000,
});
const go = (url: string) => {
  // With no page to say where it is, the address bar keeps what was asked for.
  if (!page()) setAddress(url);
  pages.go(url);
};
const reload = () => (page() ? void page()?.reload() : pages.retry());

// After a restart, the page that was shown.
const [kept] = await windowsKept();
const start = startFrom(kept) ?? START;
setAddress(start);
// Seeding waits on nothing the page needs, so the two go together.
await Promise.all([pages.start(start), seedOnce()]);
void forgetOld();
askLogins = () => {
  const at = address();
  page()
    ?.logins()
    .then((f) => address() === at && setFound(f))
    .catch((e: unknown) => console.error("Web couldn't ask for saved passwords:", e instanceof Error ? e.message : e));
};

/** The page, for what only an open one offers (its logins). */
function requirePage(): web.Page {
  const p = page();
  if (!p) throw new Error("no page is open");
  return p;
}

/** What the window does by name, set once it's built: a function, so it
 * follows what's shown. */
let actions = (): AppAction[] => [];

const win = await openWindow({
  title: "Web",
  width: 1024,
  height: 720,
  style,
  menu: [{ action: "find" }, { action: "web.bookmark" }, { action: "show-view-1" }, { action: "show-view-2" }],
  actions: () => actions(),
  keep: address,
}, () => {
  const docs = db.live({ type: BOOKMARK, orderBy: [["$created", "asc"]], limit: 1000 });
  onCleanup(() => docs.close());
  const bookmarks = memo(() => docs().flatMap((d) => bookmarkOf(d) ?? []));
  const current = memo(() => bookmarkFor(bookmarks(), address()));

  const history = db.live({ type: VISIT, orderBy: [["$created", "desc"]], limit: LIST_LIMIT });
  onCleanup(() => history.close());
  const [query, setQuery] = signal("");
  // Day headings ("Today") move on at midnight.
  const [now, setNow] = signal(Date.now());
  const tick = setInterval(() => setNow(Date.now()), 60_000);
  onCleanup(() => clearInterval(tick));
  const allVisits = memo(() => history().flatMap((d) => visitOf(d) ?? []));
  const rows = memo(() => historyRows(allVisits(), query(), now()));

  const [showSidebar, setShowSidebar] = signal(true);
  const [tab, setTab] = signal<Tab>("bookmarks");
  const [clearing, setClearing] = signal(false);
  const [clearBusy, setClearBusy] = signal(false);
  const [renaming, setRenaming] = signal<Bookmark | null>(null);
  const [problem, setProblem] = signal("");
  // A word after filling a password, for the page it was said on.
  const [noted, setNoted] = signal({ text: "", at: "" });
  const note = () => (comparable(noted().at) === comparable(address()) ? noted().text : "");
  const setNote = (text: string) => setNoted({ text, at: address() });

  const keys = memo(() => keyMenu(found()));
  // A login from another address of the site, to agree to; only while the page
  // is where it was when it was picked.
  const [asked, setAsked] = signal<Asked | null>(null);
  const toAgree = memo(() => {
    const a = asked();
    return a && a.origin === found()?.origin ? a : null;
  });
  const fill = (login: LoginChoice, related: boolean) => {
    const plain = insecure(found());
    write("fill in the password", () =>
      requirePage().fill(login.id, { related }).then((f) => {
        const said = filledText(f.fields);
        setNote(said || (plain ? "Filled in, but this page isn't secure: the password can be read on its way." : ""));
      }),
    );
  };
  const chooseLogin = (option: string) => {
    setNote("");
    const menu = keys();
    if (option === UNLOCK) {
      write("unlock the passwords", () => requirePage().logins({ unlock: true }).then(setFound));
      return;
    }
    const login = menu?.logins.get(option);
    const origin = found()?.origin;
    if (!login || !origin) return;
    if (login.site) setAsked({ login, origin });
    else fill(login, false);
  };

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

  const addressField = textControl();
  const historySearch = textControl();
  const showTab = (t: Tab) => {
    setShowSidebar(true);
    setTab(t);
  };
  actions = (): AppAction[] => [
    {
      id: "go-to-location",
      label: "Go to Address",
      // Selected, so typing replaces it.
      run: () => addressField.focusAll(),
    },
    // Only while the history shows: otherwise the keys are the page's own.
    findAction(historySearch, "Find in History", { enabled: showSidebar() && tab() === "history" }),
    { id: "refresh", label: "Reload Page", run: reload },
    { id: "back", run: () => void page()?.back() },
    { id: "forward", run: () => void page()?.forward() },
    { id: "web.bookmark", label: current() ? "Remove Bookmark" : "Add Bookmark", run: toggleStar },
    { id: "show-view-1", label: "Show Bookmarks", run: () => showTab("bookmarks") },
    { id: "show-view-2", label: "Show History", run: () => showTab("history") },
  ];

  return vstack(
    { grow: 1 },
    toolbar(
      {},
      button({
        icon: "panel-left",
        class: () => (showSidebar() ? "on" : ""),
        onClick: () => setShowSidebar(!showSidebar()),
      }),
      button({ label: "‹", onClick: () => void page()?.back() }),
      button({ label: "›", onClick: () => void page()?.forward() }),
      button({ label: () => (loading() ? "…" : "↻"), onClick: reload }),
      textField({
        value: address,
        control: addressField,
        placeholder: "Type an address",
        grow: 1,
        onSubmit: go,
      }),
      menu({
        icon: "key-round",
        options: () => keys()?.options ?? [],
        onChoose: chooseLogin,
        hidden: () => keys() === null,
      }),
      button({ icon: "star", class: () => (current() ? "on" : ""), onClick: toggleStar }),
    ),
    hstack(
      { padding: [6, 12], class: "notice", hidden: () => problem() === "" && note() === "" },
      label({ text: () => problem() || note(), class: () => (problem() ? "err" : ""), grow: 1 }),
      button({
        icon: "x",
        class: "flat",
        onClick: () => {
          setProblem("");
          setNote("");
        },
      }),
    ),
    hstack(
      { grow: 1, align: "stretch" },
      sidebar({
        shown: showSidebar,
        tab,
        onTab: setTab,
        bookmarks: {
          list: bookmarks,
          current,
          onOpen: (b) => go(b.url),
          onRename: setRenaming,
          onDelete: (b) => write("delete the bookmark", () => db.remove(b.id)),
        },
        history: {
          rows,
          any: () => allVisits().length > 0,
          query,
          search: historySearch,
          onQuery: setQuery,
          onOpen: (v) => go(v.url),
          onBookmark: (v) => {
            if (bookmarkFor(bookmarks(), v.url)) return;
            write("add the bookmark", () => db.put(BOOKMARK, { url: v.url, title: titleFor(v.title, v.url) }));
          },
          onDelete: (v) => write("delete it from the history", () => forgetPage(v.url)),
          onClear: () => setClearing(true),
        },
      }),
      vstack(
        { grow: 1, align: "center", justify: "center", gap: 12, padding: 24, hidden: () => refused() === null },
        label({ text: () => refused()?.title ?? "", weight: "bold", size: 16 }),
        label({ text: () => refused()?.text ?? "" }),
        button({ label: "Try Again", onClick: pages.retry }),
      ),
      each(
        () => {
          const p = page();
          return p ? [p.id] : [];
        },
        (id) => id,
        (id) => surface({ service: "web", id: id(), grow: 1 }),
        { grow: 1, hidden: () => page() === null },
      ),
    ),
    renameDialog({
      target: renaming,
      onSave: (b, name) => {
        setRenaming(null);
        write("rename the bookmark", () => db.update(b.id, { title: name }));
      },
      onCancel: () => setRenaming(null),
    }),
    fillDialog({
      asked: toAgree,
      onFill: (a) => {
        setAsked(null);
        fill(a.login, true);
      },
      onCancel: () => setAsked(null),
    }),
    clearDialog({
      shown: clearing,
      busy: clearBusy,
      onClear: () => {
        setClearBusy(true);
        write("clear the history", () =>
          removeAll({ type: VISIT }).finally(() => {
            setClearBusy(false);
            setClearing(false);
          }),
        );
      },
      onCancel: () => setClearing(false),
    }),
  );
});

// Addresses other apps open here (Feeds' "Open in Web"), the one it was
// started for first. Without session (run by hand), there are none.
const stopOpens = opens.onOpen(
  () => {},
  () => {},
  go,
);

// Whichever ends first ends both: closing the window closes the page, and a page
// that crashed closes the window.
await Promise.race([win.closed, pageGone]);
stopOpens();
visits.stop();
page()?.close();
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

/** Remove every document `q` finds, a batch at a time. */
async function removeAll(q: { type: string; where?: Record<string, unknown> }): Promise<void> {
  for (;;) {
    const docs = await db.query({ ...q, limit: 200 });
    if (docs.length === 0) return;
    for (const d of docs) await db.remove(d.id);
  }
}

/** Forget every visit to the page at `url`. */
function forgetPage(url: string): Promise<void> {
  return removeAll({ type: VISIT, where: { url } });
}

/** Forget visits older than {@link KEEP_DAYS}. A failure leaves them for next time. */
async function forgetOld(): Promise<void> {
  try {
    await removeAll({ type: VISIT, where: { $created: { $lt: Date.now() - KEEP_DAYS * DAY_MS } } });
  } catch (e) {
    console.error("Web couldn't forget old history:", e instanceof Error ? e.message : e);
  }
}
