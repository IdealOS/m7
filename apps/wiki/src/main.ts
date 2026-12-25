// Wiki: offline Wikipedia (and any other wiki Kiwix packs), from the ZIM
// archives zimd reads.
//
// The toolbar has Back, Forward, the archive's main page and a random article,
// the archive chosen (when there are several) and a search field. The titles
// that start with what's typed are listed on the left; the article chosen is
// on the right, drawn by the html node from the tree zimd's sandboxed worker
// made. A link to another article shows it here, and a web link opens in the
// Web app.

import style from "./style.css";
import {
  button,
  findAction,
  html,
  hstack,
  label,
  listStatus,
  opens,
  openWindow,
  request,
  scroll,
  scrollControl,
  select,
  signal,
  split,
  textControl,
  textField,
  toolbar,
  virtualList,
  vstack,
  windowsKept,
  type AppAction,
  type ArchiveInfo,
  type ArchivesResult,
  type Article,
  type ZimHit,
  type ZimSearchResult,
  type UiNode,
} from "@idealos/sdk";
import {
  articlesText,
  canGoBack,
  canGoForward,
  current,
  emptyHistory,
  history,
  linkTarget,
  sizeText,
  stepScale,
  visitKept,
  type History,
  type HistoryAction,
  type Visit,
} from "./wiki.ts";

const RESULT_ROW = 30;

/** The window's actions (Back, Find and so on), set once it's built: a
 * function, so they follow the signals they read. */
let actions = (): AppAction[] => [];
/** The page shown, likewise: kept, so it comes back after a restart. */
let showing = (): Visit | undefined => undefined;

await openWindow({ title: "Wiki", width: 1100, height: 760, style, menu: [{ action: "find" }, { action: "wiki.random" }], actions: () => actions(), keep: () => showing() }, () => {
  const [archives, setArchives] = signal<ArchiveInfo[] | null>(null);
  const [archive, setArchive] = signal<string | null>(null);
  const [problem, setProblem] = signal("");

  // --- Where we are -----------------------------------------------------------

  const [hist, setHist] = signal<History>(emptyHistory);
  const dispatch = (a: HistoryAction) => setHist(history(hist(), a));
  const [article, setArticle] = signal<Article | null>(null);
  const [loading, setLoading] = signal(false);
  const [textScale, setTextScale] = signal(1);
  const page = scrollControl();

  /** Ask zimd for `path` (a link on `from`, or the main page if null) in
   * `archive`, and show it if it's still the page wanted when it comes. */
  let asked = 0;
  const load = (v: Visit, from?: string) => {
    const mine = ++asked;
    setLoading(true);
    const params: Record<string, string> = { archive: v.archive };
    if (v.path !== null) params.path = v.path;
    if (from !== undefined) params.from = from;
    request<Article>("zim", "article", params).then(
      (a) => {
        if (mine !== asked) return;
        setLoading(false);
        setProblem("");
        setArticle(a);
        dispatch({ kind: "arrived", path: a.path });
        page.scrollTo(0);
      },
      (e: Error) => {
        if (mine !== asked) return;
        setLoading(false);
        setProblem(`That article couldn't be shown: ${e.message}`);
      },
    );
  };

  /** Go to a new page: a path, or a link as an article wrote it on `from`. */
  const visit = (path: string | null, from?: string) => {
    const a = archive();
    if (a === null) return;
    dispatch({ kind: "visit", visit: { archive: a, path } });
    load({ archive: a, path }, from);
  };
  const go = (a: HistoryAction) => {
    dispatch(a);
    const v = current(hist());
    if (!v) return;
    if (v.archive !== archive()) setArchive(v.archive);
    load(v);
  };
  const random = () => {
    const a = archive();
    if (a === null) return;
    request<ZimHit>("zim", "random", { archive: a }).then(
      (hit) => visit(hit.path),
      (e: Error) => setProblem(`No random article: ${e.message}`),
    );
  };
  const followLink = (href: string) => {
    const to = linkTarget(href);
    if (to.kind === "web") {
      opens.openUrl(to.url).catch((e: Error) => setProblem(`That link couldn't be opened: ${e.message}`));
    } else if (to.kind === "article") {
      visit(to.link, article()?.path);
    }
  };

  // --- Search -------------------------------------------------------------------

  const [query, setQuery] = signal("");
  const [hits, setHits] = signal<ZimHit[]>([]);
  const [searching, setSearching] = signal(false);
  const search = textControl();
  let searched = 0;
  const find = (text: string) => {
    setQuery(text);
    const a = archive();
    const mine = ++searched;
    if (text.trim() === "" || a === null) {
      setHits([]);
      setSearching(false);
      return;
    }
    setSearching(true);
    request<ZimSearchResult>("zim", "search", { archive: a, text }).then(
      (r) => {
        if (mine !== searched) return;
        setSearching(false);
        setHits(r.hits);
      },
      () => {
        if (mine !== searched) return;
        setSearching(false);
        setHits([]);
      },
    );
  };
  const open = (row: number) => {
    const hit = hits()[row];
    if (hit) visit(hit.path);
  };

  // --- The archives ---------------------------------------------------------------

  const chooseArchive = (id: string) => {
    if (id === archive()) return;
    setArchive(id);
    setArticle(null);
    find(query());
    visit(null);
  };
  showing = () => current(hist());
  Promise.all([request<ArchivesResult>("zim", "archives"), windowsKept()]).then(
    ([r, [kept]]) => {
      setArchives(r.archives);
      const was = visitKept(kept);
      const first = r.archives[0];
      if (was && r.archives.some((a) => a.id === was.archive)) {
        setArchive(was.archive);
        visit(was.path);
      } else if (first) chooseArchive(first.id);
    },
    (e: Error) => {
      setArchives([]);
      setProblem(`The wikis couldn't be listed: ${e.message}`);
    },
  );
  const archiveTitle = (id: string | null) => archives()?.find((a) => a.id === id)?.title ?? "";
  const titles = () => (archives() ?? []).map((a) => a.title);

  actions = (): AppAction[] => [
    { id: "back", enabled: canGoBack(hist()), run: () => go({ kind: "back" }) },
    { id: "forward", enabled: canGoForward(hist()), run: () => go({ kind: "forward" }) },
    findAction(search, "Find Article"),
    { id: "go-to-location", label: "Find Article", run: () => search.focusAll() },
    { id: "zoom-in", run: () => setTextScale(stepScale(textScale(), 1)) },
    { id: "zoom-out", run: () => setTextScale(stepScale(textScale(), -1)) },
    { id: "zoom-reset", run: () => setTextScale(1) },
    { id: "wiki.random", label: "Random Article", enabled: archive() !== null, run: random },
  ];

  const bar = toolbar(
    { gap: 6, padding: 8, align: "center" },
    button({ icon: "arrow-left", label: "", onClick: () => go({ kind: "back" }) }),
    button({ icon: "arrow-right", label: "", onClick: () => go({ kind: "forward" }) }),
    button({ icon: "house", label: "Main Page", onClick: () => visit(null) }),
    button({ icon: "shuffle", label: "Random", onClick: random }),
    select({
      options: titles,
      value: () => archiveTitle(archive()),
      hidden: () => (archives()?.length ?? 0) < 2,
      onChange: (title) => {
        const a = archives()?.find((x) => x.title === title);
        if (a) chooseArchive(a.id);
      },
    }),
    hstack({ grow: 1 }),
    textField({
      search: true,
      placeholder: () => (archive() === null ? "Search" : `Search ${archiveTitle(archive())}`),
      w: 280,
      control: search,
      onChange: find,
      // Return opens the best match.
      onSubmit: () => open(0),
    }),
  );

  // --- The window -------------------------------------------------------------------

  const results = vstack(
    { grow: 1, class: "results" },
    listStatus({
      padding: 12,
      loading: () => searching() && hits().length === 0,
      empty: () => (query().trim() === "" ? "Type in the search field to find an article." : "No article's title starts with that."),
      hidden: () => hits().length > 0,
    }),
    virtualList(
      { count: () => hits().length, rowHeight: RESULT_ROW, selectable: "single", onActivate: open, onSelectionChange: (rows) => rows[0] !== undefined && open(rows[0]), grow: 1, hidden: () => hits().length === 0 },
      (row) => hstack({ padding: [0, 12], align: "center", h: RESULT_ROW }, label({ text: () => hits()[row]?.title ?? "", truncate: true, grow: 1 })),
    ),
  );

  const reader = vstack(
    { grow: 1 },
    vstack({ padding: [8, 16], hidden: () => problem() === "" }, label({ text: problem, class: "err" })),
    scroll(
      { grow: 1, gap: 6, padding: [12, 20, 20, 20], control: page, hidden: () => article() === null },
      label({ text: () => archiveTitle(archive()), size: 12, color: "$muted" }),
      html({
        doc: () => article()?.htmlTree ?? null,
        source: () => `wiki ${archive() ?? ""} ${article()?.path ?? ""}`,
        textScale,
        onLink: (l) => followLink(l.href),
      }),
    ),
    vstack({ padding: 20, hidden: () => article() !== null || !loading() }, label({ text: "Opening…", color: "$muted" })),
  );

  const noWikis: UiNode = vstack(
    { padding: 32, gap: 10, grow: 1, hidden: () => archives() === null || archives()!.length > 0 },
    label({ text: "No wikis yet", size: 20, weight: "bold" }),
    label({
      text:
        "Wiki shows ZIM archives: Wikipedia and other wikis packed for reading offline. " +
        "Download one from download.kiwix.org (wikipedia_en_all_nopic is all of English Wikipedia without pictures) " +
        "and put it in /data/zim on the device, or ~/.local/share/idealos/zim on a Mac. Then open Wiki again.",
      color: "$muted",
    }),
  );

  const about = (a: ArchiveInfo) => [articlesText(a.articles), sizeText(a.bytes), a.date].filter(Boolean).join(" · ");
  const status = hstack(
    { padding: [4, 12], class: "status", hidden: () => archive() === null },
    label({ text: () => {
      const a = archives()?.find((x) => x.id === archive());
      return a ? about(a) : "";
    }, size: 11, color: "$muted", truncate: true, grow: 1 }),
  );

  return vstack(
    { grow: 1 },
    bar,
    noWikis,
    split({ ratio: 0.26, grow: 1, hidden: () => (archives()?.length ?? 0) === 0 }, results, reader),
    status,
  );
});
