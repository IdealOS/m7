// Social: write a post and send it to Bluesky (LinkedIn later, see #613).
//
// The left side is the composer: the connected accounts to post to, the text,
// its pictures (from Photos, pasted, or opened here from Markup or Files), a
// count of its characters against Bluesky's 300, and Post. The right side is
// either the account's Following timeline, read a page at a time from sociald,
// or what was posted from here, newest first, each a SocialPost document with a
// link to the post, or why it failed. Accounts are sociald's (`service:social`): Connect
// asks for a handle and an app password and hands them to sociald, which keeps
// only the session, in secretsd. The app never holds a token.

import style from "./style.css";
import { photoPicker } from "../../../sdk/src/photopicker.ts";
import { pictureOf } from "../../../sdk/src/picture.ts";
import { pictures as postPictures, postedRow } from "./attach.ts";
import { postedPictures, type Sent } from "./pictures.ts";
import { scheduleDialog } from "./schedule.ts";
import { countText as counted } from "../../../sdk/src/count.ts";
import { thumbs as feedThumbs } from "./thumbs.ts";
import {
  type AppWindow,
  button,
  type Doc,
  checkbox,
  db,
  dialog,
  each,
  eachInRow,
  hstack,
  image,
  label,
  memo,
  menu,
  onCleanup,
  openHelp,
  openWindow,
  opens,
  type PasteEvent,
  request,
  scroll,
  select,
  signal,
  split,
  textArea,
  textControl,
  textField,
  vstack,
} from "moxonkit";
import {
  type Account,
  type FeedImage,
  type FeedPost,
  accountsOf,
  authorLine,
  contextLine,
  countsLine,
  imagesLine,
  morePosts,
  tileSize,
  timelineOf,
  who,
  canPost,
  connectProblem,
  countText,
  errorWords,
  outcomeOf,
  postByline,
  postDoc,
  postNote,
  postOf,
  postProblem,
  type Post,
  postedPosts,
  scheduledDoc,
  scheduledPosts,
  scheduleNote,
} from "./social.ts";

/** How long to wait for Bluesky: mentions are looked up before a post goes. */
const TIMEOUT_MS = 60_000;
const VIEWS = ["Timeline", "Scheduled", "Posted"] as const;
type View = (typeof VIEWS)[number];
/** How long a post may take, with four pictures sent from a slow connection. */
const POST_TIMEOUT_MS = 300_000;

/** The window, once it's open. */
let main: AppWindow | undefined;
main = await openWindow({ title: "Social", width: 980, height: 660, style }, () => {
  const postDocs = db.live({ type: "SocialPost", orderBy: [["date", "desc"]], limit: 500 });
  onCleanup(() => postDocs.close());
  const posts = memo(() => postDocs().map(postOf));
  const posted = memo(() => postedPosts(posts()));
  const waiting = memo(() => scheduledPosts(posts()));
  const missedCount = () => waiting().filter((p) => p.scheduled === 0).length;
  const chooseTime = scheduleDialog();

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
  const attached = postPictures({ window: () => main!, say: setProblem });
  const [view, setView] = signal<View>("Timeline");
  const [readAs, setReadAs] = signal("");
  const [feed, setFeed] = signal<FeedPost[]>([]);
  /** The account the shown timeline is whose. */
  const [feedFor, setFeedFor] = signal("");
  const [cursor, setCursor] = signal("");
  const [loadingFeed, setLoadingFeed] = signal(false);
  const [feedProblem, setFeedProblem] = signal("");
  const thumbs = feedThumbs(
    (url) => request<{ hash: string }>("social", "picture", { url }, { timeoutMs: TIMEOUT_MS }).then((r) => r.hash),
    signal<Readonly<Record<string, string | null>>>({}),
  );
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

  // --- Pictures in ---------------------------------------------------------------

  const attach = (d: Doc) => {
    const p = pictureOf(d.data);
    if (p) attached.add(p, d.data.type === "image/png");
    else setProblem("That picture couldn’t be read.");
  };
  const library = photoPicker({ onPick: (_, d) => attach(d), fail: (e) => setProblem(e.message) });
  const paste = (e: PasteEvent) => {
    if (e.image) attached.add({ blob: e.image.blob, w: e.image.width, h: e.image.height, turn: 0 }, e.image.mime === "image/png");
    else if (e.files?.length) setProblem("Copy the picture itself, from Photos say, and paste that.");
  };
  // Pictures sent here from Markup, or opened with Social from Files.
  onCleanup(
    opens.onOpen((id, type) => {
      if (type !== "Image") return;
      db.get(id).then(
        (d) => {
          if (d) attach(d);
          else setProblem("That picture is gone.");
          void main?.raise();
          editor.focus();
        },
        (e: Error) => setProblem(`That picture couldn’t be opened: ${e.message}`),
      );
    }),
  );

  /** Keep the text and pictures to go out at `at`, a SocialPost for each
   * chosen account. sociald sends them, and says in each how it went. */
  const schedule = async (at: number) => {
    const t = text();
    const to = chosen();
    if (!canPost(t, to, posting(), attached.list().length)) return;
    setPosting(true);
    setProblem("");
    const failed: string[] = [];
    try {
      const sent = await attached.make();
      for (const a of to) {
        let kept: Doc | undefined;
        try {
          kept = await db.put("SocialPost", scheduledDoc(a, t, at, sent));
          await hold(kept.id, a.id, t, sent, at);
        } catch (e) {
          if (kept) await db.remove(kept.id).catch(() => {});
          failed.push(`@${a.handle}: Not scheduled: ${errorWords(e)}`);
        }
      }
    } catch (e) {
      failed.push((e as Error).message);
    }
    setPosting(false);
    if (failed.length > 0) return setProblem(failed.join("\n"));
    setText("");
    attached.clear();
    setView("Scheduled");
  };
  const hold = (doc: string, account: string, t: string, sent: readonly Sent[], at: number) =>
    request("social", "schedule", { doc, at, post: { account, text: t, ...(sent.length > 0 ? { images: postedPictures(sent) } : {}) } }, { timeoutMs: TIMEOUT_MS });
  /** Give a scheduled or missed post another time, or now: sociald puts it in the document. */
  const moveTo = (p: Post, at: number) => {
    setProblem("");
    hold(p.id, p.account, p.text, p.pictures, at).catch((e: unknown) => setProblem(errorWords(e)));
  };
  const drop = async (p: Post) => {
    setProblem("");
    try {
      await request("social", "unschedule", { doc: p.id });
      await db.remove(p.id);
    } catch (e) {
      setProblem(errorWords(e));
    }
  };

  /** Post the text and pictures to each chosen account in turn, keeping a SocialPost for
   * each. The text stays if any failed, so it can be tried again. */
  const post = async () => {
    const t = text();
    const to = chosen();
    if (!canPost(t, to, posting(), attached.list().length)) return;
    setPosting(true);
    setProblem("");
    const failed: string[] = [];
    let sent: Sent[];
    try {
      sent = await attached.make();
    } catch (e) {
      setPosting(false);
      return setProblem((e as Error).message);
    }
    for (const a of to) {
      let kept: Doc;
      try {
        kept = await db.put("SocialPost", postDoc(a, t, Date.now(), sent));
      } catch (e) {
        failed.push(`@${a.handle}: Not posted, as it couldn’t be kept: ${(e as Error).message}`);
        continue;
      }
      let outcome: { url: string } | { error: string };
      try {
        const r = await request<{ url: string }>("social", "post", { account: a.id, text: t, ...(sent.length > 0 ? { images: postedPictures(sent) } : {}) }, { timeoutMs: POST_TIMEOUT_MS });
        outcome = { url: r.url };
      } catch (e) {
        outcome = { error: errorWords(e) };
        failed.push(`@${a.handle}: ${outcome.error}`);
      }
      await db.update(kept.id, outcomeOf(outcome)).catch((e: Error) => failed.push(`Not kept: ${e.message}`));
    }
    setPosting(false);
    if (failed.length > 0) {
      setProblem(failed.join("\n"));
      void loadAccounts(); // one may have been signed out
    } else {
      setText("");
      attached.clear();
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
      const a = accountsOf({ accounts: [await request("social", "connect_bluesky", params, { timeoutMs: TIMEOUT_MS })] })[0];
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
      text: "Type your Bluesky handle and password. Moxon has Bluesky make an app password just for it, and keeps only that: your password isn’t stored.",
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
  const shownProblem = () => problem() || (text().trim() || attached.list().length > 0 ? postProblem(text(), chosen()) : "");
  const composer = vstack(
    { gap: 10, padding: 16, grow: 1, onPaste: paste },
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
    ...attached.nodes,
    hstack(
      { gap: 10, align: "center" },
      label({ text: () => count().text, class: () => (count().over ? "over" : ""), color: "$muted", grow: 1 }),
      button({ icon: "image-plus", label: "Add Picture", onClick: library.show }),
      button({
        icon: "clock",
        label: "Schedule…",
        onClick: () => {
          if (canPost(text(), chosen(), posting(), attached.list().length)) chooseTime.open(0, (at) => void schedule(at));
        },
      }),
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

  const note = (p: Post) => postNote(p, now(), POST_TIMEOUT_MS);
  const postRow = (p: () => Post) =>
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
      label({ text: () => p().text, hidden: () => p().text === "" }),
      postedRow(() => p().pictures),
      label({ text: () => note(p()).text, class: () => (note(p()).bad ? "err" : ""), color: "$muted", size: 12, hidden: () => note(p()).text === "" }),
    );
  const waitingRow = (p: () => Post) =>
    vstack(
      { gap: 6, padding: [10, 14] },
      label({ text: () => `@${p().handle}`, size: 12, color: "$muted" }),
      label({ text: () => p().text, hidden: () => p().text === "" }),
      postedRow(() => p().pictures),
      label({ text: () => scheduleNote(p(), now()).text, class: () => (scheduleNote(p(), now()).bad ? "err" : ""), size: 12 }),
      hstack(
        { gap: 6, wrap: true },
        button({ label: "Post now", onClick: () => moveTo(p(), Date.now()) }),
        button({ label: "Change time…", onClick: () => chooseTime.open(p().scheduled, (at) => moveTo(p(), at)) }),
        button({ label: "Delete", onClick: () => void drop(p()) }),
      ),
    );
  const planned = vstack(
    { grow: 1, hidden: () => view() !== "Scheduled" },
    vstack(
      { padding: [0, 14], hidden: () => !postDocs.ready() || waiting().length > 0 },
      label({ text: "Nothing scheduled. Write a post and click Schedule to have it go out later.", color: "$muted" }),
    ),
    scroll({ grow: 1 }, each(waiting, (p) => p.id, waitingRow)),
  );
  const history = vstack(
    { grow: 1, hidden: () => view() !== "Posted" },
    label({
      text: "Nothing posted from here yet.",
      color: "$muted",
      hidden: () => !postDocs.ready() || posted().length > 0,
    }),
    scroll({ grow: 1 }, each(posted, (p) => p.id, postRow)),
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
      const page = timelineOf(await request("social", "timeline", params, { timeoutMs: TIMEOUT_MS }));
      setFeed(more ? morePosts(feed(), page.posts) : page.posts);
      thumbs.want(page.posts.flatMap((p) => p.images.map((i) => i.thumb)));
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
  const missing = (i: FeedImage) => thumbs.blob(i.thumb) === null;
  /** A post's pictures, each in a box of its own shape from the start, so
   * nothing moves as they come. */
  const pictureRow = (p: () => FeedPost) =>
    eachInRow(
      () => p().images.filter((i) => !missing(i)),
      (i) => i.thumb,
      (i) => {
        const size = () => tileSize(i(), p().images.length);
        return vstack(
          { w: () => size().w, h: () => size().h, class: "card" },
          each(
            () => [thumbs.blob(i().thumb) ?? ""].filter((b) => b !== ""),
            (b) => b,
            (b) =>
              image({
                blob: b,
                w: () => size().w,
                h: () => size().h,
                fit: "cover",
                radius: 6,
                onClick: () => openInWeb(p().url),
                onState: (s) => {
                  if (s === "failed") thumbs.lost(i().thumb);
                },
              }),
          ),
        );
      },
      { gap: 6, wrap: true, hidden: () => p().images.every(missing) },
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
      pictureRow(p),
      label({ text: () => imagesLine(p(), missing), size: 12, color: "$muted", hidden: () => imagesLine(p(), missing) === "" }),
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
      select({ options: [...VIEWS], value: view, onChange: (v) => setView(VIEWS.find((x) => x === v) ?? "Timeline") }),
      button({
        icon: "triangle-alert",
        label: () => counted(missedCount(), "post wasn’t sent", "posts weren’t sent"),
        hidden: () => missedCount() === 0 || view() === "Scheduled",
        onClick: () => setView("Scheduled"),
      }),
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
    planned,
    history,
  );

  return vstack({ grow: 1 }, split({ ratio: 0.45, grow: 1 }, composer, reading), connectDialog, library.node, ...chooseTime.nodes);
});
