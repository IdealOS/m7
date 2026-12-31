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
} from "moxonkit";
import { BOOKMARK, comparable, SEEDED_KEY, SEEDS } from "./bookmarks.ts";
import { recorder } from "./history.ts";
import { type Asked, filledText, insecure, keyMenu, UNLOCK } from "./passwords.ts";
import { opening, startFrom, type Refusal } from "./opening.ts";
import { forgetOld, keepVisit, savedPages } from "./saved.ts";
import { fillDialog } from "./sidebar.ts";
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
const visits = recorder(keepVisit);

// Addresses asked for go to the page once its first load has started (see
// ready.ts), or open it if it was refused.
const pages = opening<web.Page>({
  open: (url, on) =>
    web.open(url, {
      onUrl: (url) => {
        // Another page's title isn't this one's (a link within the page keeps it).
        if (comparable(url) !== comparable(address())) {
          setTitle(undefined);
          setFound(null);
        }
        setAddress(url);
        visits.seen(url, title());
        on.ready();
      },
      onTitle: (t) => {
        setTitle(t);
        visits.seen(address(), t);
      },
      onLoad: (load) => {
        setLoading(load !== "complete");
        if (load === "complete") loginsSoon();
        on.loading();
        on.ready();
      },
      onNoRoom: on.noRoom,
      onStopped: on.stopped,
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
  if (!page() || refused() !== null) setAddress(url);
  pages.go(url);
};
const reload = () => (page() && refused() === null ? void page()?.reload() : pages.retry());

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

  const saved = savedPages({ address, title, onOpen: go, write });
  const addressField = textControl();
  actions = (): AppAction[] => [
    {
      id: "go-to-location",
      label: "Go to Address",
      // Selected, so typing replaces it.
      run: () => addressField.focusAll(),
    },
    // Only while the history shows: otherwise the keys are the page's own.
    findAction(saved.search, "Find in History", { enabled: saved.shown() && saved.tab() === "history" }),
    { id: "refresh", label: "Reload Page", run: reload },
    { id: "back", run: () => void page()?.back() },
    { id: "forward", run: () => void page()?.forward() },
    { id: "web.bookmark", label: saved.current() ? "Remove Bookmark" : "Add Bookmark", run: saved.toggleStar },
    { id: "show-view-1", label: "Show Bookmarks", run: () => saved.showTab("bookmarks") },
    { id: "show-view-2", label: "Show History", run: () => saved.showTab("history") },
  ];

  return vstack(
    { grow: 1 },
    toolbar(
      {},
      button({
        icon: "panel-left",
        class: () => (saved.shown() ? "on" : ""),
        onClick: saved.toggleSidebar,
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
      button({ icon: "star", class: () => (saved.current() ? "on" : ""), onClick: saved.toggleStar }),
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
      saved.sidebar(),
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
        { grow: 1, hidden: () => page() === null || refused() !== null },
      ),
    ),
    ...saved.dialogs(),
    fillDialog({
      asked: toAgree,
      onFill: (a) => {
        setAsked(null);
        fill(a.login, true);
      },
      onCancel: () => setAsked(null),
    }),
  );
});

// Addresses other apps open here (Feeds' "Open in Web"), the one it was
// started for first. Without session (run by hand), there are none.
const stopOpens = opens.onOpen(
  () => {},
  () => {},
  (url) => {
    go(url);
    // It may be behind the window the address was in.
    void win.raise();
  },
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
