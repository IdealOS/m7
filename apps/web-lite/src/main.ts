// Web Lite: simple web pages, drawn by simplehtml through the html node, with
// no browser engine. weblited fetches a page and gives it as a tree; the
// pictures are asked for after it's shown, and each appears as it comes.
// Scripts don't run and forms aren't sent: "Open in Web" shows the page in the
// Web app, which does both.

import style from "./style.css";
import {
  button,
  findAction,
  html,
  hstack,
  label,
  opens,
  openWindow,
  request,
  scroll,
  scrollControl,
  signal,
  textControl,
  textField,
  toolbar,
  vstack,
  type AppAction,
  windowsKept,
  type WebLitePage,
  type WebLitePicture,
} from "@idealos/sdk";
import {
  addressOf,
  canGoBack,
  canGoForward,
  current,
  emptyHistory,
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

await openWindow(
  { title: "Web Lite", width: 1000, height: 760, style, menu: [{ action: "find" }, { action: "web-lite.open-in-web" }], actions: () => actions(), keep: () => showing() },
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

    const show = (s: Shown) => {
      setLoading(false);
      setProblem("");
      setMatch(0);
      setShown(s);
      setAddress(s.page.url);
      pageScroll.scrollTo(0);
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
            const next = { page: now.page, images: { ...now.images, [url]: hash } };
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

    const load = (url: string) => {
      const mine = ++asked;
      setAddress(url);
      setProblem("");
      setLoading(true);
      request<WebLitePage>("weblite", "page", { url }).then(
        (page) => {
          if (mine !== asked) return;
          dispatch({ kind: "arrived", url: page.url });
          show({ page, images: {} });
        },
        (e: Error) => {
          if (mine !== asked) return;
          setLoading(false);
          setShown(null);
          setProblem(e.message);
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
      load(url);
    };
    const travel = (a: HistoryAction) => {
      const before = hist();
      dispatch(a);
      const url = current(hist());
      if (url === undefined || hist() === before) return;
      const kept = recent.get(url);
      if (!kept) return load(url);
      asked++;
      show(kept);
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

    actions = (): AppAction[] => [
      { id: "back", enabled: canGoBack(hist()), run: () => travel({ kind: "back" }) },
      { id: "forward", enabled: canGoForward(hist()), run: () => travel({ kind: "forward" }) },
      { id: "refresh", label: "Reload Page", enabled: !none(), run: reload },
      { id: "go-to-location", label: "Go to Address", run: () => addressField.focusAll() },
      findAction(findField, "Find in Page", { enabled: shown() !== null, show: () => setFinding(true) }),
      { id: "zoom-in", run: () => setTextScale(stepScale(textScale(), 1)) },
      { id: "zoom-out", run: () => setTextScale(stepScale(textScale(), -1)) },
      { id: "zoom-reset", run: () => setTextScale(1) },
      { id: "web-lite.open-in-web", label: "Open in Web", enabled: !none(), run: openInWeb },
    ];

    showing = () => current(hist());
    void windowsKept().then(([url]) => {
      if (typeof url === "string" && none()) go(url);
    });

    // --- The window -------------------------------------------------------------

    const bar = toolbar(
      { gap: 6, padding: 8, align: "center" },
      button({ icon: "arrow-left", label: "", onClick: () => travel({ kind: "back" }) }),
      button({ icon: "arrow-right", label: "", onClick: () => travel({ kind: "forward" }) }),
      button({ icon: "rotate-cw", label: "", onClick: reload }),
      textField({ value: address, control: addressField, placeholder: "Type an address", grow: 1, onSubmit: go }),
      button({ label: "Open in Web", onClick: openInWeb, hidden: none }),
    );

    const findBar = toolbar(
      { gap: 8, padding: [4, 8], align: "center", hidden: () => !finding() },
      textField({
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
        text: "A small, fast browser for simple pages. It doesn’t run scripts or send forms, so busier sites look plain or don’t work here. Open in Web shows those.",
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
      vstack({ padding: [8, 16], hidden: () => problem() === "" }, label({ text: problem, class: "err" })),
      start,
      scroll(
        { grow: 1, class: "page", control: pageScroll, hidden: () => shown() === null },
        html({
          doc: () => shown()?.page.htmlTree ?? null,
          webPage: true,
          images: () => ({ ...shown()?.images }),
          source: () => `web-lite ${shown()?.page.url ?? ""}`,
          textScale,
          find: () => (finding() && query().trim() !== "" ? { text: query(), at: match() } : null),
          onFound: setFound,
          onLink: (l) => go(l.href),
        }),
      ),
      // Holds the page's place while there's none.
      vstack({ grow: 1, hidden: () => none() || shown() !== null }),
      hstack(
        { padding: [4, 12], class: "status", hidden: none },
        label({ text: status, size: 11, color: "$muted", truncate: true, grow: 1 }),
      ),
    );
  },
);
