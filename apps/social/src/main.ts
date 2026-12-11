// Social: write a post and send it to Bluesky (LinkedIn later, see #613).
//
// The left side is the composer: the connected accounts to post to, the text,
// a count of its characters against Bluesky's 300, and Post. The right side is
// either the account's Following timeline, read a page at a time from sociald,
// or what was posted from here, newest first, each a SocialPost document with a
// link to the post, or why it failed. Accounts are sociald's (`service:social`): Connect
// asks for a handle and an app password and hands them to sociald, which keeps
// only the session, in secretsd. The app never holds a token.

import style from "./style.css";
import {
  button,
  checkbox,
  db,
  dialog,
  each,
  hstack,
  label,
  memo,
  menu,
  onCleanup,
  openHelp,
  openWindow,
  opens,
  request,
  scroll,
  select,
  signal,
  split,
  textArea,
  textControl,
  textField,
  vstack,
} from "@idealos/sdk";
import {
  type Account,
  type FeedPost,
  accountsOf,
  authorLine,
  contextLine,
  countsLine,
  imagesLine,
  morePosts,
  timelineOf,
  who,
  canPost,
  connectProblem,
  countText,
  errorWords,
  postByline,
  postDoc,
  postOf,
  postProblem,
} from "./social.ts";

/** How long a post may take: mentions are looked up first. */
const POST_TIMEOUT_MS = 60_000;

await openWindow({ title: "Social", width: 980, height: 660, style }, () => {
  const postDocs = db.live({ type: "SocialPost", orderBy: [["date", "desc"]], limit: 500 });
  onCleanup(() => postDocs.close());
  const posts = memo(() => postDocs().map(postOf));

  const [accounts, setAccounts] = signal<Account[]>([]);
  const [loaded, setLoaded] = signal(false);
  /** The accounts the post goes to, by id. Ones not in `accounts` are ignored. */
  const [chosenIds, setChosenIds] = signal<string[]>([]);
  const [text, setText] = signal("");
  const [posting, setPosting] = signal(false);
  const [problem, setProblem] = signal("");
  const [now, setNow] = signal(Date.now());
  const clock = setInterval(() => setNow(Date.now()), 60_000);
  onCleanup(() => clearInterval(clock));
  const editor = textControl();
  const [view, setView] = signal<"Timeline" | "Posted">("Timeline");
  const [readAs, setReadAs] = signal("");
  const [feed, setFeed] = signal<FeedPost[]>([]);
  /** The account the shown timeline is whose. */
  const [feedFor, setFeedFor] = signal("");
  const [cursor, setCursor] = signal("");
  const [loadingFeed, setLoadingFeed] = signal(false);
  const [feedProblem, setFeedProblem] = signal("");
  /** Open a web page in the Web app. */
  const openInWeb = (url: string) => {
    if (url) void opens.openUrl(url).catch((e: Error) => setProblem(`Couldn’t open it in Web: ${e.message}`));
  };

  const chosen = (): Account[] => accounts().filter((a) => chosenIds().includes(a.id));

  /** Ask sociald for the accounts; newly seen ones start chosen. */
  const loadAccounts = async () => {
    try {
      const before = new Set(accounts().map((a) => a.id));
      const list = accountsOf(await request("social", "accounts"));
      setAccounts(list);
      const fresh = list.filter((a) => !before.has(a.id) && !a.signedOut).map((a) => a.id);
      setChosenIds([...chosenIds().filter((id) => list.some((a) => a.id === id)), ...fresh]);
    } catch (e) {
      setProblem(errorWords(e));
    }
    setLoaded(true);
    const a = reader();
    if (a && feedFor() !== a.id) void loadTimeline();
  };
  void loadAccounts();

  const choose = (id: string, on: boolean) =>
    setChosenIds(on ? [...chosenIds().filter((x) => x !== id), id] : chosenIds().filter((x) => x !== id));

  /** Post the text to each chosen account in turn, keeping a SocialPost for
   * each. The text stays if any failed, so it can be tried again. */
  const post = async () => {
    const t = text();
    const to = chosen();
    if (!canPost(t, to, posting())) return;
    setPosting(true);
    setProblem("");
    const failed: string[] = [];
    for (const a of to) {
      const date = Date.now();
      let outcome: { url: string } | { error: string };
      try {
        const r = await request<{ url: string }>("social", "post", { account: a.id, text: t }, { timeoutMs: POST_TIMEOUT_MS });
        outcome = { url: r.url };
      } catch (e) {
        outcome = { error: errorWords(e) };
        failed.push(`@${a.handle}: ${outcome.error}`);
      }
      await db.put("SocialPost", postDoc(a, t, date, outcome)).catch((e: Error) => failed.push(`Not kept: ${e.message}`));
    }
    setPosting(false);
    if (failed.length > 0) {
      setProblem(failed.join("\n"));
      void loadAccounts(); // one may have been signed out
    } else {
      setText("");
      editor.focus();
    }
  };

  // --- Connecting an account ---------------------------------------------------

  const [connecting, setConnecting] = signal(false);
  const [handle, setHandle] = signal("");
  const [password, setPassword] = signal("");
  /** The emailed sign-in code, once Bluesky has asked for one. */
  const [authCode, setAuthCode] = signal("");
  const [askCode, setAskCode] = signal(false);
  const [connectNote, setConnectNote] = signal("");
  const [busy, setBusy] = signal(false);
  const closeConnect = () => {
    setConnecting(false);
    setPassword("");
    setAuthCode("");
    setAskCode(false);
    setConnectNote("");
  };
  const openConnect = (h = "") => {
    setHandle(h);
    setPassword("");
    setAuthCode("");
    setAskCode(false);
    setConnectNote("");
    setConnecting(true);
  };
  const connect = async () => {
    const why = connectProblem(handle(), password());
    if (why) return setConnectNote(why);
    setBusy(true);
    setConnectNote("Connecting…");
    try {
      const params = { handle: handle(), password: password(), ...(authCode().trim() ? { code: authCode() } : {}) };
      const a = accountsOf({ accounts: [await request("social", "connect_bluesky", params, { timeoutMs: POST_TIMEOUT_MS })] })[0];
      closeConnect();
      await loadAccounts();
      if (a) choose(a.id, true);
      setProblem("");
    } catch (e) {
      setConnectNote(errorWords(e));
      // Keep the password for the second try with the code; drop it otherwise.
      if ((e as { code?: string }).code === "code_needed") setAskCode(true);
      else setPassword("");
    }
    setBusy(false);
  };
  const disconnect = (a: Account) => {
    request("social", "disconnect", { account: a.id })
      .then(() => loadAccounts())
      .catch((e: unknown) => setProblem(errorWords(e)));
  };

  const connectDialog = dialog(
    { hidden: () => !connecting(), onCancel: closeConnect, gap: 10, padding: 20, w: 420 },
    label({ text: "Connect Bluesky", size: 18, weight: "bold" }),
    label({
      text: "Type your Bluesky handle and password. IdealOS has Bluesky make an app password just for it, and keeps only that: your password isn’t stored.",
      color: "$muted",
    }),
    textField({ placeholder: "Handle, such as alice.bsky.social", value: handle, onChange: setHandle }),
    textField({ placeholder: "Password, or an app password", secret: true, value: password, onChange: setPassword, onSubmit: () => void connect() }),
    textField({ placeholder: "Sign-in code from Bluesky’s email", value: authCode, onChange: setAuthCode, onSubmit: () => void connect(), hidden: () => !askCode() }),
    label({ text: connectNote, class: "err", hidden: () => connectNote() === "" || connectNote() === "Connecting…" }),
    label({ text: connectNote, color: "$muted", hidden: () => connectNote() !== "Connecting…" }),
    hstack(
      { gap: 8 },
      button({ label: () => (busy() ? "Connecting…" : "Connect"), class: "primary", onClick: () => void (busy() || connect()) }),
      button({ label: "Cancel", onClick: closeConnect }),
      label({ text: "", grow: 1 }),
      button({ icon: "circle-help", label: "Help", onClick: () => void openHelp({ title: "Social Help", page: "index.html" }) }),
    ),
  );

  // --- The composer ------------------------------------------------------------

  const accountRow = (a: () => Account) =>
    hstack(
      { gap: 8, align: "center" },
      checkbox({
        label: () => `@${a().handle}`,
        checked: () => chosenIds().includes(a().id),
        onChange: (on) => choose(a().id, on),
        grow: 1,
      }),
      label({ text: "Signed out", class: "err", size: 12, hidden: () => !a().signedOut }),
      button({ label: "Connect again", hidden: () => !a().signedOut, onClick: () => openConnect(a().handle) }),
      menu({ icon: "ellipsis", options: ["Disconnect"], onChoose: () => disconnect(a()) }),
    );

  const count = memo(() => countText(text()));
  /** What's wrong: the last post's or account's failure, else why this text can't go. */
  const shownProblem = () => problem() || (text().trim() ? postProblem(text(), chosen()) : "");
  const composer = vstack(
    { gap: 10, padding: 16, grow: 1 },
    label({ text: "Post to", weight: "bold" }),
    each(accounts, (a) => a.id, accountRow, { gap: 4 }),
    label({
      text: "No accounts yet. Connect a Bluesky account to post.",
      color: "$muted",
      hidden: () => !loaded() || accounts().length > 0,
    }),
    hstack(
      { gap: 8 },
      button({ icon: "plus", label: "Connect Bluesky", onClick: () => openConnect() }),
      button({ icon: "circle-help", label: "Help", onClick: () => void openHelp({ title: "Social Help" }) }),
    ),
    textArea({ placeholder: "What’s happening?", value: text, onChange: setText, grow: 1, min_h: 160, control: editor }),
    hstack(
      { gap: 10, align: "center" },
      label({ text: () => count().text, class: () => (count().over ? "over" : ""), color: "$muted", grow: 1 }),
      button({
        icon: "send",
        label: () => (posting() ? "Posting…" : "Post"),
        class: "primary",
        onClick: () => void post(),
      }),
    ),
    label({ text: () => shownProblem(), class: "err", hidden: () => shownProblem() === "" }),
  );

  // --- What was posted ---------------------------------------------------------

  const postRow = (p: () => ReturnType<typeof postOf>) =>
    vstack(
      { gap: 4, padding: [10, 14] },
      hstack(
        { gap: 8, align: "center" },
        label({ text: () => postByline(p(), now()), size: 12, color: "$muted", grow: 1, truncate: true }),
        button({
          icon: "external-link",
          label: "Open",
          hidden: () => p().url === "",
          onClick: () => openInWeb(p().url),
        }),
      ),
      label({ text: () => p().text }),
      label({ text: () => `Not posted: ${p().error}`, class: "err", size: 12, hidden: () => p().error === "" }),
    );
  const history = vstack(
    { grow: 1, hidden: () => view() !== "Posted" },
    label({
      text: "Nothing posted from here yet.",
      color: "$muted",
      hidden: () => !postDocs.ready() || posts().length > 0,
    }),
    scroll({ grow: 1 }, each(posts, (p) => p.id, postRow)),
  );

  // --- The timeline --------------------------------------------------------------

  /** The account whose Following timeline is shown: the one chosen, else the first signed in. */
  const reader = (): Account | undefined =>
    accounts().find((a) => a.id === readAs()) ?? accounts().find((a) => !a.signedOut);
  /** Read the newest page, or (`more`) the page after what's shown. */
  const loadTimeline = async (more = false) => {
    const a = reader();
    if (!a || loadingFeed()) return;
    setLoadingFeed(true);
    setFeedProblem("");
    try {
      const params = more && cursor() ? { account: a.id, cursor: cursor() } : { account: a.id };
      const page = timelineOf(await request("social", "timeline", params, { timeoutMs: POST_TIMEOUT_MS }));
      setFeed(more ? morePosts(feed(), page.posts) : page.posts);
      setCursor(page.cursor);
      setFeedFor(a.id);
    } catch (e) {
      setFeedProblem(errorWords(e));
      if ((e as { code?: string }).code === "signed_out") void loadAccounts();
    }
    setLoadingFeed(false);
  };

  const quoteBox = (p: () => FeedPost | undefined) =>
    vstack(
      { gap: 2, padding: [8, 10], class: "card", hidden: () => !p()?.quote },
      label({ text: () => (p()?.quote?.author ? who(p()!.quote!.author!) : ""), size: 12, weight: "bold", hidden: () => !p()?.quote?.author }),
      label({ text: () => p()?.quote?.text ?? "" }),
    );
  const linkBox = (p: () => FeedPost | undefined) =>
    hstack(
      { gap: 8, padding: [8, 10], class: "card", align: "center", hidden: () => !p()?.link },
      vstack(
        { gap: 2, grow: 1 },
        label({ text: () => p()?.link?.title || p()?.link?.url || "", weight: "bold" }),
        label({ text: () => p()?.link?.description ?? "", size: 12, color: "$muted", hidden: () => !p()?.link?.description }),
        label({ text: () => p()?.link?.url ?? "", size: 12, color: "$muted", truncate: true }),
      ),
      button({ icon: "external-link", label: "Open", onClick: () => openInWeb(p()?.link?.url ?? "") }),
    );
  const feedRow = (p: () => FeedPost) =>
    vstack(
      { gap: 6, padding: [10, 14] },
      label({ text: () => contextLine(p()), size: 12, color: "$muted", hidden: () => contextLine(p()) === "" }),
      hstack(
        { gap: 8, align: "center" },
        label({ text: () => authorLine(p(), now()), size: 12, color: "$muted", grow: 1, truncate: true }),
        button({ icon: "external-link", label: "Open", onClick: () => openInWeb(p().url) }),
      ),
      label({ text: () => p().text, hidden: () => p().text === "" }),
      label({ text: () => imagesLine(p()), size: 12, color: "$muted", hidden: () => imagesLine(p()) === "" }),
      linkBox(p),
      quoteBox(p),
      label({ text: () => countsLine(p()), size: 12, color: "$muted" }),
    );
  const timeline = vstack(
    { grow: 1, hidden: () => view() !== "Timeline" },
    vstack(
      { padding: [0, 14] },
      label({
        text: () =>
          feedProblem() ||
          (!loaded() || loadingFeed() ? "" : !reader() ? "Connect a Bluesky account to read its timeline." : feed().length === 0 ? "Nothing on the timeline yet." : ""),
        class: () => (feedProblem() ? "err" : ""),
        color: "$muted",
        hidden: () => !feedProblem() && (!loaded() || loadingFeed() || (!!reader() && feed().length > 0)),
      }),
    ),
    scroll(
      { grow: 1 },
      each(feed, (p) => p.uri, feedRow),
      hstack(
        { padding: [6, 14, 14, 14], hidden: () => cursor() === "" || feed().length === 0 },
        button({ label: () => (loadingFeed() ? "Loading…" : "Show older posts"), onClick: () => void loadTimeline(true) }),
      ),
    ),
  );

  const readerOptions = () => accounts().filter((a) => !a.signedOut).map((a) => `@${a.handle}`);
  const reading = vstack(
    { grow: 1 },
    hstack(
      { gap: 8, padding: [12, 14, 8, 14], align: "center" },
      select({ options: ["Timeline", "Posted"], value: view, onChange: (v) => setView(v === "Posted" ? "Posted" : "Timeline") }),
      label({ text: "", grow: 1 }),
      select({
        options: readerOptions,
        value: () => (reader() ? `@${reader()!.handle}` : ""),
        onChange: (v) => {
          const a = accounts().find((x) => `@${x.handle}` === v);
          if (a) {
            setReadAs(a.id);
            void loadTimeline();
          }
        },
        hidden: () => view() !== "Timeline" || readerOptions().length < 2,
      }),
      button({
        icon: "refresh-cw",
        label: () => (loadingFeed() ? "Loading…" : "Refresh"),
        onClick: () => void loadTimeline(),
        hidden: () => view() !== "Timeline" || !reader(),
      }),
    ),
    timeline,
    history,
  );

  return vstack({ grow: 1 }, split({ ratio: 0.45, grow: 1 }, composer, reading), connectDialog);
});
