// Feeds: the feeds feedd keeps fresh, read from the database.
//
// Feeds down the left (every item, unread items, starred items, then each
// feed with its unread count), the items of the one chosen in the middle (newest first,
// live), and the item opened on the right, its article drawn by the html node.
// The app needs only the database: subscribing makes a Feed, unsubscribing
// deletes it, and feedd fetches the rest whether the app is open or not.
// Web pages (an item's own page, a link in it) open in the Web app, through
// session's `open_url`.
// Opening an item marks it read; starring one keeps it (feedd drops old
// items, but never starred ones). An item opened from elsewhere (the news
// desktop widget, through session's `open`) is shown under All items.

import style from "./style.css";
import {
  button,
  checkbox,
  countText,
  db,
  each,
  effect,
  findAction,
  hstack,
  html,
  icon,
  label,
  listStatus,
  memo,
  onCleanup,
  openHelp,
  openWindow,
  opens,
  rect,
  request,
  requestWithProgress,
  scroll,
  setClipboard,
  textArea,
  signal,
  split,
  textControl,
  textField,
  untrack,
  virtualList,
  vstack,
  type AppWindow,
  type UiNode,
} from "moxonkit";
import {
  byline,
  dateText,
  feedName,
  feedOf,
  feedUrl,
  fitPictures,
  itemOf,
  loadButton,
  loadProblem,
  shownItems,
  importedText,
  listFiles,
  opmlOf,
  sortedFeeds,
  subscribed,
  unreadCounts,
  webLink,
  words,
  type Choice,
  type Feed,
  type Item,
  type LoadState,
} from "./feeds.ts";

/** An item's fields the lists and the reader follow: everything but its HTML. */
const ITEM_FIELDS = [
  "feed",
  "key",
  "title",
  "link",
  "author",
  "date",
  "summary",
  "read",
  "starred",
  "htmlImages",
  "htmlImagesTooBig",
  "fullArticle",
  "articleError",
];
const FEED_ROW = 30;
/** How many subscription lists from the user's files the import panel offers. */
const LIST_FILES = 6;
/** An item's row: three lines (feed and when, the title, the summary). */
const ITEM_ROW = 78;

const searchField = textControl();

let win: AppWindow | null = null;
win = await openWindow({ title: "Feeds", width: 1180, height: 760, style, menu: [{ action: "find" }], actions: () => [findAction(searchField, "Find Article")] }, () => {
  const feedDocs = db.live({ type: "Feed", limit: 1000 });
  const itemDocs = db.live({ type: "FeedItem", orderBy: [["date", "desc"]], limit: 5000, fields: ITEM_FIELDS });
  // Subscription lists among the user's files: imported .opml files.
  const listDocs = db.live({ type: "TextDocument", where: { format: "xml" }, limit: 200, fields: ["title", "format"] });
  onCleanup(() => {
    feedDocs.close();
    itemDocs.close();
    listDocs.close();
  });

  const [choice, setChoice] = signal<Choice>({ kind: "all" });
  const [search, setSearch] = signal("");
  const [openId, setOpenId] = signal<string | null>(null);
  const [adding, setAdding] = signal(false);
  const [typed, setTyped] = signal("");
  const [problem, setProblem] = signal("");
  /** The subscription list (OPML) being pasted in to import, or null. */
  const [importing, setImporting] = signal<string | null>(null);
  /** What an import or export did, in words. */
  const [notice, setNotice] = signal("");
  const [confirming, setConfirming] = signal<string | null>(null);
  /** A web link that couldn't be opened in the Web app, shown to copy. */
  const [shownLink, setShownLink] = signal<string | null>(null);
  const [now, setNow] = signal(Date.now());
  const clock = setInterval(() => setNow(Date.now()), 60_000);
  onCleanup(() => clearInterval(clock));

  const loaded = () => loadProblem([feedDocs.error(), itemDocs.error()]);
  const feeds = memo(() => sortedFeeds(feedDocs().map(feedOf)));
  const items = memo(() => itemDocs().map(itemOf));
  const unread = memo(() => unreadCounts(items()));
  const feedById = (id: string): Feed | undefined => feeds().find((f) => f.id === id);
  const shown = memo(() => shownItems(items(), choice(), words(search())));
  const opened = (): Item | null => items().find((i) => i.id === openId()) ?? null;
  const chosenFeed = (): Feed | undefined => {
    const c = choice();
    return c.kind === "feed" ? feedById(c.id) : undefined;
  };

  // --- Changing things -------------------------------------------------------

  const markRead = (ids: string[], read: boolean) => {
    for (const id of ids) void db.update(id, { read }).catch((e: Error) => setProblem(e.message));
  };
  /** Open a web page in the Web app; if that fails, show it to copy. */
  const openInWeb = (url: string | null) => {
    if (!url) return;
    setShownLink(null);
    opens.openUrl(url).catch((e: Error) => {
      setShownLink(url);
      setProblem(`Couldn’t open it in Web: ${e.message}`);
    });
  };
  const star = (id: string, starred: boolean) => {
    void db.update(id, { starred }).catch((e: Error) => setProblem(e.message));
  };
  const open = (i: Item | undefined) => {
    setOpenId(i?.id ?? null);
    setShownLink(null);
    if (i && !i.read) markRead([i.id], true);
  };
  /** Show item `id`, opened from elsewhere, and bring the window forward. */
  const showItem = (id: string) => {
    setChoice({ kind: "all" });
    setSearch("");
    setConfirming(null);
    setOpenId(id);
    setShownLink(null);
    markRead([id], true);
    void win?.raise();
  };
  const stopOpens = opens.onOpen(
    (doc, type) => {
      if (type === "FeedItem") showItem(doc);
    },
    (e) => {
      if (e) console.error("Feeds stopped hearing of items to open:", e.message);
    },
  );
  onCleanup(stopOpens);
  const subscribe = async () => {
    setProblem("");
    const r = feedUrl(typed());
    if ("problem" in r) return setProblem(r.problem);
    const already = subscribed(feeds(), r.url);
    if (already) {
      setChoice({ kind: "feed", id: already.id });
    } else {
      try {
        const doc = await db.put("Feed", { url: r.url });
        setChoice({ kind: "feed", id: doc.id });
      } catch (e) {
        return setProblem(`Couldn’t subscribe: ${(e as Error).message}`);
      }
    }
    setTyped("");
    setAdding(false);
  };
  /** Subscribe to the feeds a pasted subscription list (OPML) names; feedd
   * reads it, in its sandboxed worker. */
  const importList = async (text = importing() ?? "") => {
    setProblem("");
    setNotice("");
    if (text.trim() === "") return setProblem("Paste a subscription list first.");
    try {
      const r = await request<{ found?: number; added?: number }>("feed", "import_opml", { opml: text });
      setNotice(importedText(r));
      setImporting(null);
    } catch (e) {
      setProblem((e as Error).message);
    }
  };
  /** Subscribe to the feeds an .opml file among the user's files names. */
  const importFile = async (id: string) => {
    setProblem("");
    setNotice("");
    let body: unknown;
    try {
      body = (await db.get(id)).data.body;
    } catch (e) {
      return setProblem(`Couldn’t read that file: ${(e as Error).message}`);
    }
    if (typeof body !== "string" || body.trim() === "") return setProblem("That file is empty.");
    await importList(body);
  };
  /** Copy every subscription as an OPML list, for another reader. */
  const exportList = () => {
    setProblem("");
    const list = feeds();
    setClipboard(opmlOf(list)).then(
      () => setNotice(`Copied ${countText(list.length, "subscription", "subscriptions")} as OPML, to paste into another reader.`),
      (e: Error) => setProblem(`Couldn’t copy them: ${e.message}`),
    );
  };
  const unsubscribe = (f: Feed) => {
    setConfirming(null);
    setChoice({ kind: "all" });
    setOpenId(null);
    void db.remove(f.id).catch((e: Error) => setProblem(e.message));
  };
  /** Ask feedd to fetch now: the chosen feed, or every one. */
  const refresh = () => {
    const f = chosenFeed();
    request("feed", "refresh", f ? { feed: f.id } : {}).catch((e: Error) => setProblem(`Couldn’t refresh: ${e.message}`));
  };

  // --- The feeds ----------------------------------------------------------------

  /** The sidebar's rows: All, Unread, Starred, then each feed. */
  const rows = memo((): Choice[] => [
    { kind: "all" },
    { kind: "unread" },
    { kind: "starred" },
    ...feeds().map((f): Choice => ({ kind: "feed", id: f.id })),
  ]);
  const same = (a: Choice, b: Choice) => a.kind === b.kind && (a.kind !== "feed" || (b.kind === "feed" && a.id === b.id));
  const rowName = (c: Choice | undefined) =>
    !c ? "" : c.kind === "all" ? "All items" : c.kind === "unread" ? "Unread" : c.kind === "starred" ? "Starred" : feedName(feedById(c.id));
  const rowCount = (c: Choice | undefined) => {
    if (!c || c.kind === "all" || c.kind === "starred") return 0;
    if (c.kind === "unread") return [...unread().values()].reduce((a, b) => a + b, 0);
    return unread().get(c.id) ?? 0;
  };
  const rowIcon = (c: Choice | undefined) =>
    !c
      ? "rss"
      : c.kind === "all"
        ? "inbox"
        : c.kind === "unread"
          ? "circle-dot"
          : c.kind === "starred"
            ? "star"
            : feedById(c.id)?.error
              ? "circle-alert"
              : "rss";
  const feedRow = (i: number) => {
    const c = () => rows()[i];
    const count = () => rowCount(c());
    return hstack(
      { gap: 10, align: "center", padding: [0, 8], hidden: () => c() === undefined },
      icon({ name: () => rowIcon(c()), color: "$muted" }),
      label({ text: () => rowName(c()), truncate: true, grow: 1, weight: () => (count() > 0 ? "bold" : "normal") }),
      label({ text: () => (count() > 0 ? String(count()) : ""), size: 12, color: "$muted" }),
    );
  };
  /** The .opml files the import panel offers, by title. */
  const lists = memo(() => listFiles(listDocs()));
  const listRow = (i: number) => {
    const f = () => lists()[i];
    return hstack(
      { gap: 6, align: "center", hidden: () => f() === undefined },
      icon({ name: "file-text", color: "$muted" }),
      label({ text: () => f()?.title ?? "", truncate: true, grow: 1 }),
      button({ label: "Add", onClick: () => void (f() && importFile(f()!.id)) }),
    );
  };
  const sidebar = vstack(
    { gap: 8, padding: 10 },
    button({ icon: "plus", label: "Subscribe", class: "primary", onClick: () => setAdding(!adding()) }),
    vstack(
      { gap: 6, hidden: () => !adding() },
      textField({ placeholder: "Feed address", value: typed, onChange: setTyped, onSubmit: () => void subscribe() }),
      hstack(
        { gap: 6 },
        button({ label: "Add", onClick: () => void subscribe() }),
        button({ label: "Cancel", onClick: () => (setAdding(false), setTyped(""), setProblem("")) }),
      ),
    ),
    vstack(
      { gap: 6, hidden: () => importing() === null },
      label({
        text: "Subscribe to the feeds in an OPML file:",
        size: 12,
        color: "$muted",
        hidden: () => lists().length === 0,
      }),
      ...Array.from({ length: LIST_FILES }, (_, i) => listRow(i)),
      label({
        text: () => (lists().length > LIST_FILES ? `and ${lists().length - LIST_FILES} more; open Files to find them` : ""),
        size: 12,
        color: "$muted",
        hidden: () => lists().length <= LIST_FILES,
      }),
      label({ text: () => (lists().length > 0 ? "Or paste one:" : "Paste a subscription list (OPML) from another reader:"), size: 12, color: "$muted" }),
      textArea({ placeholder: "<opml> …", value: () => importing() ?? "", onChange: (t: string) => setImporting(t), h: 120 }),
      hstack(
        { gap: 6 },
        button({ label: "Subscribe to all", class: "primary", onClick: () => void importList() }),
        button({ label: "Cancel", onClick: () => (setImporting(null), setProblem("")) }),
      ),
    ),
    label({ text: notice, size: 12, hidden: () => notice() === "" }),
    virtualList(
      {
        count: () => rows().length,
        rowHeight: FEED_ROW,
        grow: 1,
        selectable: "single",
        selected: () => {
          const i = rows().findIndex((r) => same(r, choice()));
          return i >= 0 ? [i] : [];
        },
        onSelectionChange: (sel) => {
          const r = rows()[sel[0]];
          if (r && !same(r, choice())) {
            setChoice(r);
            setOpenId(null);
            setConfirming(null);
          }
        },
      },
      feedRow,
    ),
    hstack(
      { gap: 6 },
      button({ icon: "file-down", label: "Import", onClick: () => (setNotice(""), setImporting(importing() === null ? "" : null)) }),
      button({ icon: "file-up", label: "Export", hidden: () => feeds().length === 0, onClick: exportList }),
    ),
    button({ icon: "circle-help", label: "Help", onClick: () => void openHelp({ title: "Feeds Help" }) }),
  );

  // --- The items ------------------------------------------------------------------

  const itemRow = (i: number) => {
    const it = () => shown()[i];
    const isUnread = () => it() !== undefined && !it()!.read;
    const weight = () => (isUnread() ? "bold" : "normal");
    return hstack(
      { gap: 8, padding: [6, 12], hidden: () => it() === undefined },
      vstack({ w: 8, padding: [7, 0, 0, 0] }, rect({ w: 8, h: 8, radius: 4, color: "$accent", hidden: () => !isUnread() })),
      vstack(
        { gap: 2, grow: 1 },
        hstack(
          { gap: 8, align: "center" },
          label({ text: () => feedName(feedById(it()?.feed ?? "")), size: 12, color: "$muted", truncate: true, grow: 1 }),
          icon({ name: "star", color: "$accent", hidden: () => !it()?.starred }),
          label({ text: () => (it() ? dateText(it()!.date, now()) : ""), size: 12, color: "$muted" }),
        ),
        label({ text: () => it()?.title || "(no title)", weight, truncate: true }),
        label({ text: () => it()?.summary ?? "", size: 12, color: "$muted", truncate: true }),
      ),
    );
  };
  const heading = () => {
    const c = choice();
    return c.kind === "feed" ? feedName(feedById(c.id)) : rowName(c);
  };
  const emptiness = () => {
    if (!feedDocs.ready() || !itemDocs.ready()) return "";
    if (feeds().length === 0) return "No feeds yet. Subscribe to one with its address.";
    const f = chosenFeed();
    if (shown().length > 0) return "";
    if (search().trim()) return "No items match.";
    if (f && !f.error && !items().some((i) => i.feed === f.id)) return "Fetching…";
    if (choice().kind === "starred") return "No starred items. Star an item to keep it.";
    return choice().kind === "unread" ? "Nothing unread." : "No items.";
  };
  const middle = vstack(
    { grow: 1 },
    hstack(
      { gap: 6, padding: 10, align: "center" },
      label({ text: heading, size: 20, weight: "bold", grow: 1, truncate: true }),
      button({ icon: "check-check", label: "Mark all read", onClick: () => markRead(shown().filter((i) => !i.read).map((i) => i.id), true) }),
      button({ icon: "refresh-cw", onClick: refresh }),
    ),
    hstack(
      { gap: 8, align: "center", padding: [0, 10, 6, 10], hidden: () => !chosenFeed() },
      label({ text: () => chosenFeed()?.url ?? "", size: 12, color: "$muted", grow: 1, truncate: true }),
      checkbox({
        label: "Full articles",
        checked: () => chosenFeed()?.fullArticles ?? false,
        onChange: (on) => {
          const f = chosenFeed();
          if (f) void db.update(f.id, { fullArticles: on }).catch((e: Error) => setProblem(e.message));
        },
      }),
      button({ label: "Unsubscribe", hidden: () => confirming() !== null, onClick: () => setConfirming(chosenFeed()?.id ?? null) }),
    ),
    hstack(
      { gap: 8, align: "center", padding: [0, 10, 6, 10], hidden: () => confirming() === null },
      label({ text: () => `Unsubscribe from ${feedName(chosenFeed())}? Its items will be deleted.`, grow: 1, truncate: true }),
      button({ label: "Unsubscribe", class: "primary", onClick: () => chosenFeed() && unsubscribe(chosenFeed()!) }),
      button({ label: "Cancel", onClick: () => setConfirming(null) }),
    ),
    label({ text: () => chosenFeed()?.error ?? "", class: "err", hidden: () => !chosenFeed()?.error }),
    hstack({ padding: [0, 10, 6, 10] }, textField({ search: true, placeholder: "Search", control: searchField, value: search, onChange: setSearch, grow: 1 })),
    label({ text: () => problem() || loaded(), class: "err", hidden: () => problem() === "" && loaded() === "" }),
    listStatus({ loading: () => feedDocs.loading() || itemDocs.loading(), empty: emptiness }),
    virtualList(
      {
        count: () => shown().length,
        rowHeight: ITEM_ROW,
        grow: 1,
        selectable: "single",
        selected: () => {
          const i = shown().findIndex((x) => x.id === openId());
          return i >= 0 ? [i] : [];
        },
        onSelectionChange: (sel) => {
          const it = shown()[sel[0]];
          if (it && it.id !== openId()) open(it);
        },
        contextMenu: ["Mark as read", "Mark as unread", "Star", "Unstar"],
        onContextMenu: (choiceText) => {
          const it = opened();
          if (!it) return;
          if (choiceText === "Star" || choiceText === "Unstar") star(it.id, choiceText === "Star");
          else markRead([it.id], choiceText === "Mark as read");
        },
      },
      itemRow,
    ),
  );

  // --- The open item ----------------------------------------------------------------

  const reader = (first: Item): UiNode => {
    const it = () => opened() ?? first;
    // Its HTML as a tree feedd made: fetched alone, since it can be large.
    const [tree, setTree] = signal<unknown>(null);
    effect(() => {
      const id = it().id;
      it().fullArticle; // fetched again when the full article comes
      db.get(id).then(
        (doc) => {
          if (it().id === id) setTree(fitPictures(doc.data.htmlTree) ?? null);
        },
        () => setTree(null),
      );
    });
    // Its pictures from the web, cached copies feedd fetched (live, as feedd
    // fetches them). If the cache was cleared, feedd fetches them again.
    const images = () => it().images;
    effect(() => {
      const { id, feed } = it();
      const hashes = Object.values(untrack(images));
      void db.missingBlobs(hashes).then(
        (missing) => {
          if (missing.length > 0 && untrack(it).id === id) void request("feed", "refresh", { feed }).catch(() => {});
        },
        () => {},
      );
    });
    // Its pictures too big to fetch unasked: a box with a button each, which
    // asks feedd for it. While that runs, the button fills as feedd tells how
    // much has come.
    const [loading, setLoading] = signal<Record<string, LoadState>>({});
    const largeImages = () => {
      const { tooBig, images } = it();
      const states = loading();
      const out: Record<string, string | { label: string; progress: number }> = {};
      for (const [url, bytes] of Object.entries(tooBig)) if (!(url in images)) out[url] = loadButton(bytes, states[url]);
      return out;
    };
    const loadImage = ({ src }: { src: string }) => {
      const id = it().id;
      const now = untrack(loading)[src];
      if (now !== undefined && now !== "failed") return;
      const set = (state: LoadState | undefined) => {
        if (untrack(it).id !== id) return;
        const next = { ...untrack(loading) };
        if (state) next[src] = state;
        else delete next[src];
        setLoading(next);
      };
      set({ done: 0 });
      requestWithProgress("feed", "load_picture", { item: id, url: src }, (p) =>
        set({ done: p.done, ...(p.total != null ? { total: p.total } : {}) }),
      ).result.then(
        () => set(undefined),
        () => set("failed"),
      );
    };
    // The full article from its own page, fetched by feedd when asked.
    const [articleLoading, setArticleLoading] = signal(false);
    const loadArticle = () => {
      if (untrack(articleLoading)) return;
      const id = it().id;
      setArticleLoading(true);
      request("feed", "load_article", { item: id }, { timeoutMs: 60_000 }).then(
        () => setArticleLoading(false),
        () => setArticleLoading(false), // its articleError says why
      );
    };
    return vstack(
      { grow: 1 },
      hstack(
        { gap: 6, padding: 10, align: "center" },
        button({ icon: () => (it().read ? "mail" : "mail-open"), label: () => (it().read ? "Mark as unread" : "Mark as read"), onClick: () => markRead([it().id], !it().read) }),
        button({ icon: "star", label: () => (it().starred ? "Unstar" : "Star"), class: () => (it().starred ? "primary" : ""), onClick: () => star(it().id, !it().starred) }),
        button({ icon: "globe", label: "Open in Web", hidden: () => webLink(it().link) === null, onClick: () => openInWeb(webLink(it().link)) }),
        button({ icon: "copy", label: "Copy link", hidden: () => it().link === "", onClick: () => void setClipboard(it().link) }),
        button({
          icon: "book-open",
          label: () => (articleLoading() ? "Loading article…" : "Full article"),
          hidden: () => it().fullArticle || webLink(it().link) === null,
          onClick: loadArticle,
        }),
      ),
      hstack(
        { gap: 8, align: "center", padding: [0, 14, 8, 14], hidden: () => shownLink() === null },
        icon({ name: "link", color: "$muted" }),
        label({ text: () => shownLink() ?? "", size: 12, grow: 1, truncate: true }),
        button({ label: "Copy link", onClick: () => shownLink() && void setClipboard(shownLink()!) }),
        button({ icon: "x", onClick: () => setShownLink(null) }),
      ),
      scroll(
        { grow: 1, gap: 10, padding: [0, 14, 14, 14] },
        label({ text: () => it().title || "(no title)", size: 20, weight: "bold" }),
        label({ text: () => byline(it(), feedById(it().feed)), size: 12, color: "$muted" }),
        label({ text: () => `Couldn’t load the full article: ${it().articleError}`, size: 12, class: "err", hidden: () => it().fullArticle || it().articleError === "" }),
        label({ text: () => it().summary || "(no text)", hidden: () => tree() !== null }),
        html({ doc: tree, followTheme: true, images, largeImages, onLoadImage: loadImage, source: () => `feeds ${it().id}`, hidden: () => tree() === null, onLink: (l) => openInWeb(webLink(l.href)) }),
      ),
    );
  };

  const right = vstack(
    { grow: 1 },
    vstack({ padding: 20, hidden: () => opened() !== null }, label({ text: "No item open.", color: "$muted" })),
    each(
      () => (opened() ? [opened()!.id] : []),
      (id) => id,
      () => reader(opened()!),
      { grow: 1 },
    ),
  );

  return split({ ratio: 0.2, grow: 1 }, sidebar, split({ ratio: 0.4, grow: 1 }, middle, right));
});
