// Web Lite: simple web pages, drawn by simplehtml through the html node, with
// no browser engine. weblited fetches a page and gives it as a tree; the
// pictures are asked for after it's shown, and each appears as it comes. The
// top of a long page comes ahead of the whole of it, and is shown meanwhile.
// Scripts don't run. A form the user sends goes to its address: a GET one (a
// search) as a link does, a POST one with its values, and the answer is the
// page. No cookies are kept, so nothing that needs signing in works: "Open in
// Web" shows the page in the Web app, which does all of it. The bookmarks and history are the Web app's own
// (apps/web/src/saved.ts), so both apps show the same ones.

import style from "./style.css";
import {
  button,
  db,
  findAction,
  html,
  hstack,
  label,
  onCleanup,
  opens,
  openWindow,
  request,
  scroll,
  scrollControl,
  signal,
  stream,
  textControl,
  textField,
  toolbar,
  vstack,
  type AppAction,
  windowsKept,
  type WebLitePage,
  type WebLitePicture,
  type AppWindow,
} from "moxonkit";
import { BOOKMARK, bookmarkOf, comparable } from "../../web/src/bookmarks.ts";
import { forgetOld, keepVisit, savedPages } from "../../web/src/saved.ts";
import {
  addressOf,
  canGoBack,
  currentVisit,
  canGoForward,
  current,
  emptyHistory,
  formRequest,
  history,
  recentPages,
  shortAddress,
  STARTS,
  stepScale,
  type History,
  type HistoryAction,
  type Shown,
} from "./weblite.ts";

/** The window's actions, set once it's built: a function, so they follow the
 * signals they read. */
let actions = (): AppAction[] => [];
/** The address shown, likewise: kept, so the page comes back after a restart. */
let showing = (): string | undefined => undefined;

void forgetOld();

/** The window, once it's open. */
let win: AppWindow | undefined;

win = await openWindow(
  {
    title: "Web Lite",
    width: 1000,
    height: 760,
    style,
    menu: [{ action: "find" }, { action: "web-lite.bookmark" }, { action: "show-view-1" }, { action: "show-view-2" }, { action: "web-lite.open-in-web" }],
    actions: () => actions(),
    keep: () => showing(),
  },
  () => {
    const [hist, setHist] = signal<History>(emptyHistory);
    const dispatch = (a: HistoryAction) => setHist(history(hist(), a));
    const [shown, setShown] = signal<Shown | null>(null);
    const [address, setAddress] = signal("");
    const [loading, setLoading] = signal(false);
    // Pictures of the page shown that are still coming.
    const [waiting, setWaiting] = signal(0);
    const [problem, setProblem] = signal("");
    const [textScale, setTextScale] = signal(1);
    const recent = recentPages();
    const pageScroll = scrollControl();
    const addressField = textControl();

    // --- Find in page -------------------------------------------------------

    const [finding, setFinding] = signal(false);
    const [query, setQuery] = signal("");
    const [match, setMatch] = signal(0);
    const [found, setFound] = signal({ count: 0, at: 0 });
    const findField = textControl();
    const step = (by: number) => {
      const { count, at } = found();
      if (count > 0) setMatch((at + by + count) % count);
    };

    // --- Loading --------------------------------------------------------------

    /** Counts what's been asked for: only the newest is shown. */
    let asked = 0;
    /** Gives up on the page still coming, if one is. */
    let stop = () => {};
    /** The held tree last found gone, so it's asked for again only once. */
    let refetched: string | undefined;

    const show = (s: Shown) => {
      setLoading(false);
      setProblem("");
      setMatch(0);
      setShown(s);
      setAddress(s.page.url);
      recent.keep(s);
      const mine = asked;
      const wanted = s.page.pictures.filter((url) => s.images[url] === undefined);
      setWaiting(wanted.length);
      for (const url of wanted) {
        request<WebLitePicture>("weblite", "picture", { url }).then(
          ({ hash }) => {
            const now = shown();
            if (mine !== asked || !now) return;
            setWaiting(waiting() - 1);
            const next = { ...now, images: { ...now.images, [url]: hash } };
            setShown(next);
            recent.keep(next);
          },
          // It can't be had or shown: its box shows its alt text.
          () => {
            if (mine === asked) setWaiting(waiting() - 1);
          },
        );
      }
    };

    /** The page last put in the history: going to it again adds nothing. */
    let visited: string | undefined;

    /** Get the page at `url` and show it: a `visit` to it goes in the history;
     * going back to it or reloading it doesn't. */
    const load = (url: string, visit = false, post?: string) => {
      const mine = ++asked;
      stop();
      setAddress(url);
      setProblem("");
      setLoading(true);
      stop = stream<WebLitePage, WebLitePage>(
        "weblite",
        "page",
        // weblited holds the tree for the compositor: it doesn't come through here.
        // `post`: a form's values, sent there; the answer is the page.
        { url, held: true, ...(post === undefined ? {} : { post }) },
        // The top of a long page, to read while the rest is on its way: the
        // whole page takes its place, where it's been scrolled to. Its
        // pictures come with the whole.
        (top) => {
          if (mine !== asked) return;
          dispatch({ kind: "arrived", url: top.url });
          setAddress(top.url);
          setMatch(0);
          setShown({ visit: currentVisit(hist()), page: top, images: { ...top.embedded } });
        },
        (e, page) => {
          if (mine !== asked) return;
          stop = () => {};
          if (e || !page) {
            setLoading(false);
            setShown(null);
            setProblem(e?.message ?? "The page didn’t come.");
            return;
          }
          dispatch({ kind: "arrived", url: page.url });
          // The pictures it carries in itself are here already.
          show({ visit: currentVisit(hist()), page, images: { ...page.embedded } });
          if (visit && comparable(page.url) !== visited) {
            visited = comparable(page.url);
            keepVisit(page.url, page.title ?? undefined);
          }
        },
      );
    };

    /** Go to `text`, typed or followed. */
    const go = (text: string) => {
      const url = addressOf(text);
      if (url === undefined) {
        setProblem(`“${text.trim()}” isn’t a web address. Type one like example.com.`);
        return;
      }
      dispatch({ kind: "visit", url });
      load(url, true);
    };
    /** Send a form the user chose to: a GET one is a visit to its address; a
     * POST one sends its values there, and the page that answers is shown.
     * Going back to that page, or reloading it, only asks for its address:
     * nothing is sent twice. */
    const send = (action: string, method: string, values: readonly (readonly [string, string])[]) => {
      const { url, post } = formRequest(action, method, values);
      if (post === undefined) return go(url);
      if (addressOf(url) === undefined) return setProblem("This form has nowhere to be sent.");
      dispatch({ kind: "visit", url });
      load(url, false, post);
    };
    const travel = (a: HistoryAction) => {
      const before = hist();
      dispatch(a);
      const url = current(hist());
      if (url === undefined || hist() === before) return;
      const kept = recent.get(url);
      if (!kept) return load(url);
      asked++;
      stop();
      show({ ...kept, visit: currentVisit(hist()) });
    };
    const reload = () => {
      const url = current(hist());
      if (url !== undefined) load(url);
    };
    const openInWeb = () => {
      const url = current(hist());
      if (url === undefined) return;
      opens.openUrl(url).catch((e: Error) => setProblem(`The Web app couldn’t open it: ${e.message}`));
    };
    const none = () => current(hist()) === undefined;

    const saved = savedPages({
      address: () => shown()?.page.url,
      title: () => shown()?.page.title ?? undefined,
      onOpen: go,
      write: (what, change) => {
        setProblem("");
        change().catch((e: Error) => setProblem(`Couldn’t ${what}: ${e.message}`));
      },
    });

    actions = (): AppAction[] => [
      { id: "back", enabled: canGoBack(hist()), run: () => travel({ kind: "back" }) },
      { id: "forward", enabled: canGoForward(hist()), run: () => travel({ kind: "forward" }) },
      { id: "refresh", label: "Reload Page", enabled: !none(), run: reload },
      { id: "go-to-location", label: "Go to Address", run: () => addressField.focusAll() },
      findAction(findField, "Find in Page", { enabled: shown() !== null, show: () => setFinding(true) }),
      { id: "zoom-in", run: () => setTextScale(stepScale(textScale(), 1)) },
      { id: "zoom-out", run: () => setTextScale(stepScale(textScale(), -1)) },
      { id: "zoom-reset", run: () => setTextScale(1) },
      {
        id: "web-lite.bookmark",
        label: saved.current() ? "Remove Bookmark" : "Add Bookmark",
        enabled: shown() !== null,
        run: saved.toggleStar,
      },
      { id: "show-view-1", label: "Show Bookmarks", run: () => saved.showTab("bookmarks") },
      { id: "show-view-2", label: "Show History", run: () => saved.showTab("history") },
      { id: "web-lite.open-in-web", label: "Open in Web", enabled: !none(), run: openInWeb },
    ];

    showing = () => current(hist());
    void windowsKept().then(([url]) => {
      if (typeof url !== "string" || !none()) return;
      // It's in the history from before the restart.
      visited = comparable(url);
      go(url);
    });

    // A bookmark or a web address opened in the app, from another app or `osctl
    // app open` (the one it was started for first): its page, in a window brought
    // forward, as it may be behind the one the address was in.
    onCleanup(
      opens.onOpen(
        (doc, type) => {
          if (type !== BOOKMARK) return;
          void win?.raise();
          db.get(doc).then(
            (d) => {
              const b = bookmarkOf(d);
              if (b) go(b.url);
              else setProblem("That bookmark has no address.");
            },
            (e: Error) => setProblem(`Couldn’t open the bookmark: ${e.message}`),
          );
        },
        (error) => {
          if (error) console.error("Web Lite stopped hearing of pages to open:", error.message);
        },
        (url) => {
          go(url);
          void win?.raise();
        },
      ),
    );

    // --- The window -------------------------------------------------------------

    const bar = toolbar(
      { gap: 6, padding: 8, align: "center" },
      button({ icon: "panel-left", label: "", class: () => (saved.shown() ? "on" : ""), onClick: saved.toggleSidebar }),
      button({ icon: "arrow-left", label: "", onClick: () => travel({ kind: "back" }) }),
      button({ icon: "arrow-right", label: "", onClick: () => travel({ kind: "forward" }) }),
      button({ icon: "rotate-cw", label: "", onClick: reload }),
      textField({ value: address, control: addressField, placeholder: "Type an address", grow: 1, onSubmit: go }),
      button({
        icon: "star",
        label: "",
        class: () => (saved.current() ? "on" : ""),
        onClick: saved.toggleStar,
        hidden: () => shown() === null,
      }),
      button({ label: "Open in Web", onClick: openInWeb, hidden: none }),
    );

    const findBar = toolbar(
      { gap: 8, padding: [4, 8], align: "center", hidden: () => !finding() },
      textField({
        search: true,
        placeholder: "Find in page",
        w: 220,
        control: findField,
        onChange: (text) => {
          setQuery(text);
          setMatch(0);
        },
        // Return goes to the next match.
        onSubmit: () => step(1),
      }),
      label({
        text: () => (found().count === 0 ? "Not found" : `${found().at + 1} of ${found().count}`),
        hidden: () => query().trim() === "",
      }),
      button({ label: "Previous", onClick: () => step(-1), hidden: () => found().count < 2 }),
      button({ label: "Next", onClick: () => step(1), hidden: () => found().count < 2 }),
      hstack({ grow: 1 }),
      button({ icon: "x", label: "", onClick: () => setFinding(false) }),
    );

    const start = vstack(
      { grow: 1, gap: 10, padding: 32, hidden: () => !none() },
      label({ text: "Web Lite", size: 22, weight: "bold" }),
      label({
        text: "A small, fast browser for simple pages. It doesn’t run scripts or keep you signed in, so busier sites look plain or don’t work here. Open in Web shows those.",
        color: "$muted",
      }),
      ...STARTS.map((s) => hstack({}, button({ label: s.title, onClick: () => go(s.url) }))),
    );

    const status = () => {
      if (loading()) return `Loading ${shortAddress(address())}…`;
      const s = shown();
      if (!s) return "";
      const title = s.page.title ?? shortAddress(s.page.url);
      return waiting() > 0 ? `${title} · Loading pictures…` : title;
    };

    return vstack(
      { grow: 1 },
      bar,
      findBar,
      hstack(
        { grow: 1, align: "stretch" },
        saved.sidebar(),
        vstack(
          { grow: 1 },
          vstack({ padding: [8, 16], hidden: () => problem() === "" }, label({ text: problem, class: "err" })),
          start,
          scroll(
            // Each visit keeps its place: Back returns to where the page was left.
            { grow: 1, class: "page", control: pageScroll, place: () => shown()?.visit ?? "", hidden: () => shown() === null },
            html({
              doc: () => shown()?.page.htmlTree ?? null,
              docFrom: () => {
                const id = shown()?.page.htmlHeld;
                return id ? { service: "weblite", id } : null;
              },
              // weblited holds only the last few trees: one that's gone
              // (a page gone Back to, long after) is fetched again.
              onError: () => {
                const s = shown();
                if (!s?.page.htmlHeld || refetched === s.page.htmlHeld) return;
                refetched = s.page.htmlHeld;
                recent.forget(s.page.url);
                reload();
              },
              webPage: true,
              images: () => ({ ...shown()?.images }),
              source: () => `web-lite ${shown()?.page.url ?? ""}`,
              textScale,
              find: () => (finding() && query().trim() !== "" ? { text: query(), at: match() } : null),
              onFound: setFound,
              onLink: (l) => go(l.href),
              // The page's forms: a search goes to its address, as a link does.
              forms: () => shown()?.page.forms ?? null,
              onSubmit: (f) => send(f.action, f.method ?? "get", f.values),
            }),
          ),
          // Holds the page's place while there's none.
          vstack({ grow: 1, hidden: () => none() || shown() !== null }),
        ),
      ),
      hstack(
        { padding: [4, 12], class: "status", hidden: none },
        label({ text: status, size: 11, color: "$muted", truncate: true, grow: 1 }),
      ),
      ...saved.dialogs(),
    );
  },
);
