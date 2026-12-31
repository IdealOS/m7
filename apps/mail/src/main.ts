// Mail: the account maild keeps in sync, read from the database.
//
// A toolbar along the top; mailboxes down the left (Gmail's own and the user's
// labels, with unread counts; the toolbar hides them), the threads of the one
// chosen in the middle (newest first, live), and the thread opened on the
// right, each message in full. Messages are written in windows of their own
// (compose.ts). The app needs only the
// database: maild syncs whether it's open or not, and says what it's doing in
// the MailAccount document. Changes are changes to documents: reading,
// archiving, starring and trashing set a thread's emails' labels (marked
// pending), and sending makes an outbox email. maild tells Gmail, and sums up
// the threads again, so the lists follow at once, network or not.

import style from "./style.css";
import {
  batch,
  button,
  db,
  each,
  effect,
  findAction,
  group,
  hstack,
  html,
  icon,
  label,
  listControl,
  listStatus,
  memo,
  menu,
  onCleanup,
  openHelp,
  opens,
  openWindow,
  printing,
  request,
  progressBar,
  rect,
  requestWithProgress,
  scroll,
  setClipboard,
  signal,
  split,
  stored,
  stream,
  textControl,
  textField,
  toolbar,
  untrack,
  virtualList,
  vstack,
  type MailStatus,
  type Progress,
  type UiNode,
  type AppAction,
  type KeyEvent,
  type MenuItem,
  type AppWindow,
} from "moxonkit";
import { openComposer } from "./compose.ts";
import { inviteCard } from "./invitecard.ts";
import { labelPicker, type Picking } from "./labels.ts";
import { queryEditor, type Editing } from "./queryeditor.ts";
import { choosesMailbox, lookups, matcher, parseQuery, QUERIES_KEY, queriesFrom, queryText, sentTo, withQuery } from "./query.ts";
import { shortcutList } from "./shortcutlist.ts";
import { shortcutReader, SHORTCUTS_KEY, shortcutsOn, type Command } from "./shortcuts.ts";
import { alwaysShows, linkApp, LINKS_KEY, PICTURE_SENDERS_KEY, sendersFrom, withSender } from "./options.ts";
import { changed, dropped, WAIT, waiting, withChanges, type Changes } from "./pending.ts";
import {
  boxFor,
  CATEGORY_NAMES,
  classifyFailure,
  classifyParams,
  summarizeParams,
  openFailure,
  opensHere,
  summaryFailure,
  dateText,
  emailOf,
  forwardDraft,
  fullDate,
  hasWebPictures,
  htmlImages,
  htmlKey,
  inMailbox,
  labelBoxes,
  linkAction,
  loadProblem,
  MAILBOXES,
  moveToLabel,
  newDraft,
  nextTextScale,
  outboxEmail,
  printPage,
  relabeled,
  refusedText,
  replyDraft,
  sizeText,
  statusText,
  storageText,
  textScaleFrom,
  threadReader,
  toggleLabel,
  unreadCounts,
  who,
  type Draft,
  type Email,
  type Mailbox,
  type Thread,
} from "./mail.ts";

const BOX_ROW = 30;
/** An email's fields the reader shows. */
const READER_FIELDS = [
  "threadId",
  "from",
  "to",
  "cc",
  "date",
  "subject",
  "text",
  "labels",
  "read",
  "truncated",
  "attachments",
  "outbox",
  "sendError",
  "showWebImages",
  "webImages",
  "category",
  "invite",
];
/** A thread's row: three lines (who and when, the subject, the snippet). */
const THREAD_ROW = 78;
/** How tall the notice that something was archived is, and how long it takes
 * to slide in or out. */
const NOTICE = 48;
/** It's as wide as what it says, up to this: a long subject is cut short. */
const NOTICE_WIDTH = 330;
const SLIDE = 180;
/** A message's own text, before the text size the user chose. */
const TEXT = 14;
/** How long typing in the search field pauses before the database is asked. */
const LOOKUP_PAUSE = 300;
/** Most emails a search of whole messages, or of who they're to, finds: the best matches. */
const MOST_FOUND = 2000;
/** Mail shorter than this (in characters) is quicker to read than to summarize. */
const SUMMARIZE_FROM_CHARS = 600;

const NEW_MAIL = "New Mail";
const BIGGER = "Bigger Text";
const SMALLER = "Smaller Text";
const NORMAL = "Normal Text Size";
const HELP = "Help";
const TEXT_MENU = [BIGGER, SMALLER, NORMAL];
const MENU: MenuItem[] = ["new-document", "find", "mail.edit-search", "print", "mail.reply", "mail.archive", "delete", "zoom-in", "zoom-out", "zoom-reset", "app-settings", "mail.help"].map((action) => ({ action }));
/** What Mail does, by name: set once the window is built. */
let actions: () => AppAction[] = () => [];

/** The window, once it's open. */
let win: AppWindow | undefined;

win = await openWindow({ title: "Mail", width: 1180, height: 760, style, menu: MENU, actions: () => actions() }, () => {
  const threadDocs = db.live({ type: "Thread", orderBy: [["date", "desc"]], limit: 10_000 });
  const labelDocs = db.live({ type: "Label", limit: 500 });
  const accountDocs = db.live({ type: "MailAccount", limit: 1 });
  onCleanup(() => {
    threadDocs.close();
    labelDocs.close();
    accountDocs.close();
  });

  const [boxKey, setBoxKey] = signal("INBOX");
  const [search, setSearchText] = signal("");
  // The conversation opened from a search stays in its list though it's read
  // now ("is:unread"), until there's another search.
  const [kept, setKept] = signal<string | null>(null);
  const setSearch = (text: string) =>
    batch(() => {
      setKept(null);
      setSearchText(text);
    });
  const [openId, setOpenId] = signal<string | null>(null);
  // What Settings > Mail says: the app links open in, and whose pictures show.
  const linksIn = stored(LINKS_KEY, linkApp);
  const pictureSenders = stored(PICTURE_SENDERS_KEY, sendersFrom);
  /** A web link followed in an email that couldn't be opened, shown to copy, and why. */
  const [webLink, setWebLink] = signal<string | null>(null);
  const [linkError, setLinkError] = signal("");
  /** The latest link followed, so an older one that fails late isn't shown. */
  let linkAsked = 0;
  const followLink = (href: string) => {
    const action = linkAction(href);
    if (!action) return;
    const asked = ++linkAsked;
    setWebLink(null);
    if (action.kind === "compose") return write(action.draft);
    opens.openUrl(action.href, linksIn.value()).catch((e: Error) => {
      if (asked !== linkAsked) return;
      setLinkError(`Couldn’t open the link: ${e.message}`);
      setWebLink(action.href);
    });
  };
  const [problem, setProblem] = signal("");
  const [now, setNow] = signal(Date.now());
  const clock = setInterval(() => setNow(Date.now()), 60_000);
  onCleanup(() => clearInterval(clock));

  /** A live query that ended in an error, such as one too big to send. */
  const loaded = () => loadProblem([threadDocs.error(), labelDocs.error(), accountDocs.error()]);
  const account = () => accountDocs()[0];
  // Gmail refused a change made since this window opened: maild put it back.
  const [refusedSince, setRefusedSince] = signal(Date.now());
  const refused = () => refusedText(account(), refusedSince());
  // How far a sync has got: maild tells it as it goes (it isn't kept in the account).
  const [syncProgress, setSyncProgress] = signal<Progress | null>(null);
  onCleanup(
    stream<MailStatus>(
      "mail",
      "watch",
      null,
      (s) => setSyncProgress(s.progress ?? null),
      () => setSyncProgress(null),
    ),
  );
  const me = () => (typeof account()?.data.address === "string" ? (account()!.data.address as string) : "");
  // The address mail is sent from, kept for a message still being written
  // after this window closes.
  let from = "";
  effect(() => {
    from = me();
  });
  // What's been archived, deleted or read here shows at once, ahead of the
  // threads in the database (see pending.ts).
  const threadOf = threadReader();
  const saved = memo(() => threadDocs().map(threadOf));
  const [pending, setPending] = signal<Changes>(new Map());
  const threads = memo(() => withChanges(saved(), pending()));
  const settle = () => setPending((all) => waiting(all, untrack(saved), Date.now()));
  effect(() => {
    saved();
    untrack(settle);
  });
  const userBoxes = memo(() => labelBoxes(labelDocs()));
  const queryStore = stored(QUERIES_KEY, queriesFrom);
  const queryBoxes = memo((): Mailbox[] => queryStore.value().map((q) => ({ key: `query:${q.name}`, name: q.name, icon: "search", counted: false, query: q.query })));
  const boxes = memo((): Mailbox[] => [...MAILBOXES, ...queryBoxes(), ...userBoxes()]);
  const box = () => boxes().find((b) => b.key === boxKey()) ?? MAILBOXES[0];
  /** What's searched for: the saved search shown, narrowed by the search field. */
  const clauses = memo(() => [...parseQuery(box().query ?? ""), ...parseQuery(search())]);
  // What only the database can find (see query.ts), kept while it's searched for.
  const [found, setFound] = signal<ReadonlyMap<string, ReadonlySet<string>>>(new Map());
  const wantedLookups = memo(() => JSON.stringify(lookups(clauses())));
  const newestMail = memo(() => saved()[0]?.date ?? 0);
  let lookupTimer = -1;
  onCleanup(() => clearTimeout(lookupTimer));
  effect(() => {
    const keys = JSON.parse(wantedLookups()) as string[];
    newestMail(); // Again when mail comes in.
    clearTimeout(lookupTimer);
    const have = untrack(found);
    if ([...have.keys()].some((k) => !keys.includes(k))) setFound(new Map([...have].filter(([k]) => keys.includes(k))));
    if (keys.length > 0) lookupTimer = setTimeout(() => keys.forEach(lookUp), LOOKUP_PAUSE);
  });
  const lookUp = (key: string) => {
    const [field, value] = [key.slice(0, key.indexOf(":")), key.slice(key.indexOf(":") + 1)];
    const text = value === "me" && field === "to" ? me().toLowerCase() : value;
    const answer = (threadIds: string[]) => {
      if ((JSON.parse(wantedLookups()) as string[]).includes(key)) setFound(new Map([...found(), [key, new Set(threadIds)]]));
    };
    db.search(text, { type: "Email", limit: MOST_FOUND, fields: field === "to" ? ["threadId", "to", "cc"] : ["threadId"] }).then(
      (hits) => answer(hits.filter((h) => field === "body" || sentTo(h.data ?? {}, text)).map((h) => String(h.data?.threadId))),
      (e: Error) => {
        setProblem(`Couldn’t search: ${e.message}`);
        answer([]);
      },
    );
  };
  const lookingUp = () => lookups(clauses()).some((k) => !found().has(k));
  const shown = memo(() => {
    const cs = clauses();
    const relative = cs.some((c) => c.field === "newer_than" || c.field === "older_than");
    const is = matcher(cs, {
      labelIds: (name) => boxes().filter((b) => b.label !== undefined && b.name.toLowerCase() === name).map((b) => b.label!),
      found: (key) => found().get(key),
      me: me(),
      now: relative ? now() : 0,
    });
    const keep = cs.some((c) => c.field === "is") ? kept() : null;
    const inBox = choosesMailbox(cs) ? () => true : (t: Thread) => inMailbox(t, box());
    return threads().filter((t) => inBox(t) && (t.id === keep || is(t)));
  });
  // Memos, as many labels and buttons read these: there can be 10,000 threads.
  const opened = memo(() => {
    const id = openId();
    return id === null ? null : (threads().find((t) => t.id === id) ?? null);
  });
  const unread = memo(() => unreadCounts(threads(), boxes()));
  const labelName = (id: string) => userBoxes().find((b) => b.key === id)?.name;

  /** Change thread `t`'s labels: each of its emails', marked pending for maild
   * to tell Gmail. A failure shows above the threads. */
  const change = (t: Thread, add: string[], remove: string[]): Promise<string[]> => {
    batch(() => {
      setProblem("");
      setRefusedSince(Date.now());
      setPending((all) => changed(all, t.threadId, add, remove, Date.now()));
    });
    setTimeout(settle, WAIT + 100);
    return db
      .query({ type: "Email", where: { threadId: t.threadId }, limit: 500, fields: ["labels", "outbox"] })
      .then((docs) => relabel(docs.filter((d) => !emailOf(d).outbox), add, remove))
      .then((ids) => {
        if (ids.length === 0) setPending((all) => dropped(all, t.threadId));
        return ids;
      })
      .catch((e: Error) => {
        setPending((all) => dropped(all, t.threadId));
        setProblem(e.message);
        return [];
      });
  };
  /** Change these emails' labels; the ids of the ones that changed. */
  const relabel = async (docs: { id: string; data: Record<string, unknown> }[], add: string[], remove: string[]) => {
    const changed: string[] = [];
    for (const d of docs) {
      const patch = relabeled(emailOf({ ...d, type: "Email", created: 0, updated: 0 }).labels, add, remove);
      if (patch) {
        await db.update(d.id, patch);
        changed.push(d.id);
      }
    }
    return changed;
  };

  // Archive and Trash can be undone for a while, as in Gmail: the undo puts
  // back what they changed, on the emails they changed.
  const [undo, setUndo] = signal<{ text: string; thread: Thread; emails: string[]; add: string[]; remove: string[] } | null>(null);
  // What the notice says, kept while it slides away.
  const [undoText, setUndoText] = signal("");
  let undoTimer = -1;
  onCleanup(() => clearTimeout(undoTimer));
  const offerUndo = (text: string, thread: Thread, add: string[], remove: string[], emails: string[]) => {
    clearTimeout(undoTimer);
    if (emails.length === 0) return;
    batch(() => {
      setUndoText(text);
      setUndo({ text, thread, emails, add, remove });
    });
    undoTimer = setTimeout(() => setUndo(null), 10_000);
  };
  const undoIt = () => {
    const u = undo();
    if (!u) return;
    setUndo(null);
    clearTimeout(undoTimer);
    setPending((all) => changed(all, u.thread.threadId, u.remove, u.add, Date.now()));
    setTimeout(settle, WAIT + 100);
    db.query({ type: "Email", where: { $id: u.emails }, limit: 500, fields: ["labels"] })
      .then((docs) => relabel(docs, u.remove, u.add))
      .then(() => setOpenId(u.thread.id))
      .catch((e: Error) => {
        setPending((all) => dropped(all, u.thread.threadId));
        setProblem(e.message);
      });
  };
  /** Put draft `d` in the outbox. */
  const send = async (d: Draft): Promise<string> => {
    const ready = outboxEmail(d, from, Date.now(), `outbox-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`);
    if ("problem" in ready) return ready.problem;
    try {
      await db.put("Email", ready.data);
      return "";
    } catch (e) {
      return `Couldn't keep it to send: ${(e as Error).message}`;
    }
  };

  /** Write message `d`, in a window of its own. */
  const write = (d: Draft) => void openComposer({ draft: d, send, another: () => write(newDraft()) });

  // How the window is set up, kept between runs.
  const sidebarStore = stored("mail.sidebar", (v) => v !== false);
  const textStore = stored("mail.textSize", textScaleFrom);
  const [sidebarNow, setSidebarNow] = signal<boolean | null>(null);
  const [textNow, setTextNow] = signal<number | null>(null);
  const showSidebar = () => sidebarNow() ?? sidebarStore.value();
  const textScale = () => textNow() ?? textStore.value();
  const toggleSidebar = () => {
    const show = !showSidebar();
    setSidebarNow(show);
    sidebarStore.save(show);
  };
  const setTextScale = (scale: number) => {
    setTextNow(scale);
    textStore.save(scale);
  };
  const help = () => void openHelp({ title: "Mail Help" });
  const settings = () => void opens.openUrl("settings:mail").catch((e: Error) => setProblem(`Couldn’t open Settings: ${e.message}`));
  const zoom = (item: string) => setTextScale(item === NORMAL ? 1 : nextTextScale(textScale(), item === BIGGER ? 1 : -1));

  const bar = toolbar(
    { gap: 8, padding: [6, 10], align: "center" },
    button({ icon: "panel-left", class: () => (showSidebar() ? "on" : ""), onClick: toggleSidebar }),
    button({ icon: "square-pen", label: NEW_MAIL, class: "primary", onClick: () => write(newDraft()) }),
    label({ text: "", grow: 1 }),
    menu({ icon: "a-large-small", options: TEXT_MENU, onChoose: zoom }),
    button({ icon: "circle-help", label: HELP, onClick: help }),
  );

  /** Open thread `t`, reading it. */
  const open = (t: Thread | undefined) =>
    batch(() => {
      setOpenId(t?.id ?? null);
      setKept(t?.id ?? null);
      if (t && t.unread > 0) change(t, [], ["UNREAD"]);
    });
  /** After a thread leaves the list (archived, trashed), open the one after it. */
  const moveOn = (t: Thread) => {
    const list = shown();
    const i = list.findIndex((x) => x.id === t.id);
    const next = list[i + 1] ?? list[i - 1];
    open(next && next.id !== t.id ? next : undefined);
  };
  /** Change thread `t`'s labels so that it leaves the list, and open the one
   * after it: at one go, so the list is worked out once. */
  const takeOut = (t: Thread, add: string[], remove: string[]): Promise<string[]> =>
    batch(() => {
      moveOn(t);
      return change(t, add, remove);
    });
  const subjectOf = (t: Thread) => t.subject || "(no subject)";
  const archive = (t: Thread) => {
    void takeOut(t, [], ["INBOX"]).then((emails) => offerUndo(`Archived “${subjectOf(t)}”.`, t, [], ["INBOX"], emails));
  };
  const trash = (t: Thread) => {
    void takeOut(t, ["TRASH"], ["INBOX"]).then((emails) => offerUndo(`Moved “${subjectOf(t)}” to the Trash.`, t, ["TRASH"], ["INBOX"], emails));
  };
  const spam = (t: Thread) => {
    void takeOut(t, ["SPAM"], ["INBOX"]).then((emails) => offerUndo(`Moved “${subjectOf(t)}” to Spam.`, t, ["SPAM"], ["INBOX"], emails));
  };
  const [picking, setPicking] = signal<Picking | null>(null);
  const labelAs = (t: Thread, id: string) => {
    const c = toggleLabel(t, id);
    void change(t, c.add, c.remove);
  };
  const moveTo = (t: Thread, id: string) => {
    const name = userBoxes().find((b) => b.key === id)?.name ?? id;
    const c = moveToLabel(id);
    void takeOut(t, c.add, c.remove).then((emails) => offerUndo(`Moved “${subjectOf(t)}” to ${name}.`, t, c.add, c.remove, emails));
  };
  // An email opened in Mail from elsewhere (the Database's Open with): its
  // thread opens, in a mailbox that has it, once the threads are loaded. The window
  // comes forward, as it may be behind the one it was opened from.
  const [wanted, setWanted] = signal<string | null>(null);
  onCleanup(
    opens.onOpen((id) => {
      void win?.raise();
      db.get(id).then(
        (d) => {
          const threadId = emailOf(d).threadId;
          if (threadId) setWanted(threadId);
          else setProblem("That email isn't in a thread yet: it may still be waiting to be sent.");
        },
        (e: Error) => setProblem(e.message),
      );
    }, undefined, (url) => {
      // A mail address clicked in another app starts a message, to look over and send.
      const action = linkAction(url);
      if (action?.kind === "compose") write(action.draft);
      void win?.raise();
    }),
  );
  effect(() => {
    const w = wanted();
    const t = w ? threads().find((x) => x.threadId === w) : undefined;
    if (!t) return;
    untrack(() => {
      batch(() => {
        setWanted(null);
        setSearch("");
        setBoxKey(boxFor(t, box(), boxes()).key);
      });
      open(t);
    });
  });
  const toggleStar = (t: Thread) => (t.labels.includes("STARRED") ? change(t, [], ["STARRED"]) : change(t, ["STARRED"], []));
  const toggleRead = (t: Thread) => (t.unread > 0 ? change(t, [], ["UNREAD"]) : change(t, ["UNREAD"], []));

  // --- The mailboxes -----------------------------------------------------------

  const boxRow = (i: number) => {
    const b = () => boxes()[i];
    const count = () => {
      const m = b();
      return m && m.counted ? (unread().get(m.key) ?? 0) : 0;
    };
    return hstack(
      { gap: 10, align: "center", padding: [0, 8], hidden: () => b() === undefined },
      icon({ name: () => b()?.icon ?? "tag", color: "$muted" }),
      label({ text: () => b()?.name ?? "", truncate: true, grow: 1, weight: () => (count() > 0 ? "bold" : "normal") }),
      label({ text: () => (count() > 0 ? String(count()) : ""), size: 12, color: "$muted" }),
    );
  };
  const sidebar = vstack(
    { hidden: () => !showSidebar() },
    vstack(
      { grow: 1, padding: 10 },
      virtualList(
        {
          count: () => boxes().length,
          rowHeight: BOX_ROW,
          grow: 1,
          selectable: "single",
          selected: () => {
            const i = boxes().findIndex((b) => b.key === boxKey());
            return i >= 0 ? [i] : [];
          },
          onSelectionChange: (rows) => {
            const b = boxes()[rows[0]];
            if (b && b.key !== boxKey()) {
              setBoxKey(b.key);
              setOpenId(null);
              setKept(null);
            }
          },
        },
        boxRow,
      ),
    ),
    // Whose mail it is and how it's doing, apart from the mailboxes.
    rect({ h: 1, color: "$border" }),
    vstack(
      { gap: 4, padding: [10, 14], class: "account" },
      label({ text: () => me(), size: 12, weight: "bold", truncate: true, hidden: () => me() === "" }),
      label({ text: () => statusText(account(), now(), syncProgress()), size: 12, color: "$muted" }),
      label({ text: () => storageText(account()), size: 12, color: "$muted", hidden: () => storageText(account()) === "" }),
    ),
  );

  // --- The threads ---------------------------------------------------------------

  const threadRow = (i: number) => {
    const t = () => shown()[i];
    const unread = () => (t()?.unread ?? 0) > 0;
    const weight = () => (unread() ? "bold" : "normal");
    return hstack(
      { gap: 8, padding: [6, 12], hidden: () => t() === undefined },
      vstack({ w: 8, padding: [7, 0, 0, 0] }, rect({ w: 8, h: 8, radius: 4, color: "$accent", hidden: () => !unread() })),
      vstack(
        { gap: 2, grow: 1 },
        hstack(
          { gap: 8, align: "center" },
          label({
            text: () => {
              const x = t();
              return x ? who(x, me()) + (x.count > 1 ? `  ${x.count}` : "") : "";
            },
            weight,
            truncate: true,
            grow: 1,
          }),
          icon({ name: "paperclip", color: "$muted", hidden: () => !t()?.attachments }),
          icon({ name: "star", color: "$star", hidden: () => !t()?.labels.includes("STARRED") }),
          label({ text: () => (t() ? dateText(t()!.date, now()) : ""), size: 12, color: "$muted" }),
        ),
        label({ text: () => t()?.subject || "(no subject)", weight, truncate: true }),
        label({ text: () => t()?.snippet ?? "", size: 12, color: "$muted", truncate: true }),
      ),
    );
  };
  const emptiness = () => {
    if (!threadDocs.ready()) return "";
    if (lookingUp()) return "Searching…";
    if (threads().length === 0) return account() ? "No mail yet." : "No mail account is connected.";
    if (shown().length === 0) return search().trim() ? "No threads match." : box().query !== undefined ? "Nothing matches this search." : `Nothing in ${box().name}.`;
    return "";
  };
  /** What was just archived or trashed, with Undo: it slides up under the
   * threads, so none of them move. */
  function notice(): UiNode {
    // Its room stays until it has slid away.
    const [room, setRoom] = signal(false);
    let timer = -1;
    onCleanup(() => clearTimeout(timer));
    effect(() => {
      clearTimeout(timer);
      if (undo() !== null) setRoom(true);
      else timer = setTimeout(() => setRoom(false), SLIDE);
    });
    return group(
      { h: () => (room() ? NOTICE : 0), clip: true },
      hstack(
        {
          h: NOTICE,
          padding: 6,
          x: 0,
          y: () => (undo() !== null ? 0 : NOTICE),
          transition: { y: [SLIDE, "ease-out"] },
        },
        hstack(
          { gap: 10, h: NOTICE - 12, max_w: NOTICE_WIDTH, align: "center", padding: [0, 6, 0, 12], class: "notice" },
          label({ text: undoText, grow: 1, truncate: true }),
          button({ label: "Undo", onClick: undoIt }),
        ),
      ),
    );
  }
  const [editing, setEditing] = signal<Editing | null>(null);
  const editSearch = () => setEditing({ query: queryText(parseQuery(search())), name: null });
  const searchField = textControl();
  const threadList = listControl();
  const THREAD_MENU: MenuItem[] = ["mail.archive", "mail.mark-read", "mail.mark-unread", "mail.star", "mail.unstar", "delete"].map((action) => ({ action }));
  const middle = vstack(
    { grow: 1 },
    hstack(
      { gap: 8, padding: 10, align: "center" },
      label({ text: () => box().name, size: 20, weight: "bold", grow: 1, truncate: true }),
      button({ label: "Edit search", hidden: () => box().query === undefined, onClick: () => setEditing({ query: box().query ?? "", name: box().name }) }),
    ),
    hstack({ padding: [0, 10, 6, 10], gap: 6, align: "center" }, textField({ search: true, placeholder: "Search", control: searchField, value: search, onChange: setSearch, onSubmit: () => threadList.focus(), grow: 1 }), button({ icon: "sliders-horizontal", onClick: editSearch })),
    label({ text: () => problem() || loaded() || refused(), class: "err", hidden: () => problem() === "" && loaded() === "" && refused() === "" }),
    listStatus({ loading: threadDocs.loading, empty: emptiness, padding: [4, 12] }),
    virtualList(
      {
        count: () => shown().length,
        control: threadList,
        rowHeight: THREAD_ROW,
        grow: 1,
        selectable: "single",
        selected: () => {
          const i = shown().findIndex((t) => t.id === openId());
          return i >= 0 ? [i] : [];
        },
        onSelectionChange: (rows) => {
          const t = shown()[rows[0]];
          if (t && t.id !== openId()) open(t);
        },
        contextMenu: THREAD_MENU,
      },
      threadRow,
    ),
    notice(),
  );

  // --- The open thread ---------------------------------------------------------------

  // How each message shown is printed: the last one's is what the print action does.
  const printers = new Map<string, () => void>();
  /** The open thread's last message, which print and reply are for. */
  let newest: () => Email | undefined = () => undefined;
  const [printError, setPrintError] = signal("");

  const message = (e: () => Email | undefined, last: () => boolean) => {
    const to = () => {
      const x = e();
      if (!x) return "";
      const names = [...x.to, ...x.cc].map((a) => (a.address === me() ? "me" : (a.name ?? a.address)));
      return names.length ? `to ${names.join(", ")}` : "";
    };
    // Its HTML as a tree maild made, if it has one: fetched alone, since a
    // thread's trees together could be too big for one message.
    const [tree, setTree] = signal<unknown>(null);
    // Whether its HTML is still being fetched: the body says "Loading…" rather
    // than showing its text and then swapping it for the HTML.
    const [fetching, setFetching] = signal(true);
    let fetched: string | undefined;
    const [inline, setInline] = signal<Record<string, string>>({});
    // Its inline pictures, and its pictures from the web once asked for and
    // fetched by maild (the html node draws boxes for the rest).
    const images = memo(() => ({ ...inline(), ...(e()?.webImages ?? {}) }));
    // Pictures fetched once are cached copies: dbd lets them go after a while,
    // or when the cache is cleared, and then they're offered again.
    const [picturesGone, setPicturesGone] = signal(false);
    effect(() => {
      const id = e()?.id;
      const hashes = Object.values(e()?.webImages ?? {});
      setPicturesGone(false);
      void db.missingBlobs(hashes).then(
        (missing) => e()?.id === id && setPicturesGone(missing.length > 0),
        () => {},
      );
    });
    const hidingPictures = () =>
      tree() !== null && (e()?.showWebImages !== true || picturesGone()) && hasWebPictures(tree());
    /** Have maild fetch them, anew if they were let go. */
    const showPictures = () => {
      const x = e();
      if (x) db.update(x.id, picturesGone() ? { showWebImages: true, webImages: null } : { showWebImages: true }).catch((err: Error) => setProblem(err.message));
    };
    // From a sender whose pictures always show, they're asked for at once.
    const showUnasked = memo(() => hidingPictures() && alwaysShows(e()!, pictureSenders.value()));
    effect(() => {
      if (showUnasked()) untrack(showPictures);
    });
    // While maild fetches the pictures asked for: how they're coming.
    const [pictures, setPictures] = signal<Progress | null>(null);
    let following: string | null = null;
    let stopFollowing = () => {};
    effect(() => {
      const id = e()?.id;
      const waiting = id !== undefined && e()?.showWebImages === true && Object.keys(e()?.webImages ?? {}).length === 0 && hasWebPictures(tree());
      const key = waiting ? id! : null;
      if (key === following) return;
      stopFollowing();
      following = key;
      setPictures(null);
      if (!key) return;
      const req = requestWithProgress("mail", "pictures", { email: key }, (p) => following === key && setPictures(p));
      stopFollowing = req.cancel;
      const done = () => following === key && setPictures(null);
      req.result.then(done, done);
    });
    onCleanup(() => stopFollowing());
    const key = memo(() => (e() ? htmlKey(e()!) : ""));
    effect(() => {
      // Again only if its contents changed: a big tree takes long to fetch and
      // lay out, and opening an email changes it twice more as it's marked read.
      if (key() === "") return;
      const id = untrack(e)!.id;
      // Only a different email is loading; the same one changed (sent, say)
      // keeps showing while it's fetched again.
      if (id !== fetched) setFetching(true);
      fetched = id;
      db.get(id).then(
        (doc) => {
          if (e()?.id !== id) return;
          batch(() => {
            setInline(htmlImages(doc.data.htmlImages));
            setTree(doc.data.htmlTree ?? null);
            setFetching(false);
          });
        },
        () => {
          if (e()?.id !== id) return;
          batch(() => {
            setTree(null);
            setFetching(false);
          });
        },
      );
    });
    const print = () => {
      const x = e();
      // Not before its HTML is here, which would print the text instead.
      if (!x || fetching()) return;
      setPrintError("");
      printing.print(printPage(x, tree(), images())).catch((err: Error & { code?: string }) => {
        // Its dialog is up already.
        if (err.code !== "limit_exceeded") setPrintError(`This message couldn't be ${err.code === "not_saved" ? "saved as a PDF" : "printed"}: ${err.message}`);
      });
    };
    // Classify: the on-device language model says what kind of mail it is, and
    // that's kept on the email. The first time loads the model (~20 s on a Pi).
    const [classifying, setClassifying] = signal(false);
    const [classifyError, setClassifyError] = signal("");
    const classify = () => {
      const x = e();
      if (!x || classifying()) return;
      setClassifying(true);
      setClassifyError("");
      request<{ category: string }>("model", "classify_email", classifyParams(x), { timeoutMs: 180_000 })
        .then((r) => db.update(x.id, { category: r.category }))
        .catch((err: Error & { code?: string }) => {
          if (e()?.id === x.id) setClassifyError(classifyFailure(err.code, err.message));
        })
        .finally(() => setClassifying(false));
    };
    // Summarize: the model's few sentences on what it says, shown above it and
    // not kept: it's quick to ask again.
    const [summary, setSummary] = signal("");
    const [summarizing, setSummarizing] = signal(false);
    const summarize = () => {
      const x = e();
      if (!x || summarizing()) return;
      setSummarizing(true);
      setSummary("");
      setClassifyError("");
      request<{ summary: string }>("model", "summarize", summarizeParams(x), { timeoutMs: 180_000 })
        .then((r) => e()?.id === x.id && setSummary(r.summary))
        .catch((err: Error & { code?: string }) => {
          if (e()?.id === x.id) setClassifyError(summaryFailure(err.code, err.message));
        })
        .finally(() => setSummarizing(false));
    };
    // Open a PDF, Word, Excel or CSV attachment: maild fetches it and importd imports it as a
    // document, once (the email remembers which), and the Reader, Writer or Sheets opens it,
    // allowed only that one document.
    const [openingAt, setOpeningAt] = signal(-1);
    const [openError, setOpenError] = signal("");
    const openAttachment = (index: number, name: string) => {
      const x = e();
      if (!x || openingAt() >= 0) return;
      setOpeningAt(index);
      setOpenError("");
      request("mail", "open_attachment", { email: x.id, index }, { timeoutMs: 300_000 })
        .catch((err: Error & { code?: string }) => {
          if (e()?.id === x.id) setOpenError(openFailure(name, err.code, err.message));
        })
        .finally(() => setOpeningAt(-1));
    };
    const shownId = untrack(e)?.id;
    if (shownId) {
      printers.set(shownId, print);
      onCleanup(() => printers.delete(shownId));
    }
    return vstack(
      { gap: 6, padding: 14, class: "message" },
      hstack(
        { gap: 8, align: "center" },
        label({ text: () => e()?.from.name ?? e()?.from.address ?? "", weight: "bold" }),
        label({ text: () => (e()?.from.name ? `<${e()!.from.address}>` : ""), size: 12, color: "$muted", grow: 1, truncate: true }),
        label({ text: () => (e() ? fullDate(e()!.date) : ""), size: 12, color: "$muted" }),
        button({
          icon: "sparkles",
          // Once it has a category, just the icon, to ask again.
          label: () => (classifying() ? "Classifying…" : e()?.category ? "" : "Classify"),
          onClick: classify,
          // Not mail I wrote: the model sorts what comes in.
          hidden: () => e()?.outbox === true || e()?.from.address === me(),
        }),
        button({
          icon: "text-quote",
          label: () => (summarizing() ? "Summarizing…" : "Summarize"),
          onClick: summarize,
          hidden: () => !e() || e()!.text.length < SUMMARIZE_FROM_CHARS,
        }),
        button({ icon: "printer", onClick: print }),
      ),
      label({ text: classifyError, size: 12, class: "err", hidden: () => classifyError() === "" }),
      vstack(
        { gap: 4, padding: [8, 10], class: "summary", hidden: () => summary() === "" },
        hstack(
          { gap: 6, align: "center" },
          icon({ name: "sparkles", color: "$muted" }),
          label({ text: "Summary by the language model on this computer", size: 12, color: "$muted", grow: 1 }),
          button({ icon: "x", class: "flat", onClick: () => setSummary("") }),
        ),
        label({ text: summary }),
      ),
      // Who it's to, and what kind of mail the model said it is.
      hstack(
        { gap: 8, align: "center", hidden: () => to() === "" && !e()?.category },
        label({ text: to, size: 12, color: "$muted", grow: 1, truncate: true }),
        hstack(
          { padding: [2, 8], class: "category", hidden: () => !e()?.category || classifying() },
          label({ text: () => CATEGORY_NAMES[e()?.category ?? ""] ?? "", size: 12 }),
        ),
      ),
      inviteCard(() => e()?.invite ?? null),
      listStatus({ loading: fetching }),
      label({ text: () => e()?.text || "(no text)", size: () => Math.round(TEXT * textScale()), hidden: () => fetching() || tree() !== null }),
      hstack(
        { gap: 8, align: "center", padding: [6, 10], class: "pictures", hidden: () => !hidingPictures() || showUnasked() },
        icon({ name: "image-off", color: "$muted" }),
        label({ text: "Pictures from the web are hidden, so the sender can't tell you opened this.", size: 12, color: "$muted", grow: 1 }),
        button({ label: "Show pictures", onClick: showPictures }),
        button({
          label: "Always from this sender",
          hidden: () => e()?.labels.includes("SPAM") === true,
          onClick: () => e() && pictureSenders.save(withSender(pictureSenders.value(), e()!.from.address)),
        }),
      ),
      progressBar({ value: pictures, noun: "pictures", padding: [6, 10], hidden: () => pictures() === null }),
      // On white in either theme: that's what its sender designed it for.
      vstack(
        { class: "paper", padding: 10, hidden: () => tree() === null },
        html({ doc: tree, images, textScale, source: () => (e() ? `mail ${e()!.id}` : ""), onLink: (l) => followLink(l.href) }),
      ),
      label({ text: "This message was too long to keep in full.", size: 12, color: "$muted", hidden: () => !e()?.truncated }),
      hstack(
        { gap: 8, align: "center", hidden: () => !e()?.outbox },
        label({
          text: () => (e()?.sendError ? `Not sent: ${e()!.sendError}` : "Sending…"),
          size: 12,
          class: () => (e()?.sendError ? "err" : ""),
          color: "$muted",
          grow: 1,
        }),
        button({ label: "Try again", hidden: () => !e()?.sendError, onClick: () => e() && void db.update(e()!.id, { sendError: null }) }),
        button({ label: "Discard", hidden: () => !e()?.sendError, onClick: () => e() && void db.remove(e()!.id) }),
      ),
      each(
        () => (e()?.attachments ?? []).map((a, index) => ({ ...a, index })),
        (a) => `${a.index} ${a.name}`,
        (a) =>
          hstack(
            { gap: 6, align: "center" },
            icon({ name: "paperclip", color: "$muted" }),
            // One being sent may not know its size yet.
            label({ text: () => (a().size > 0 ? `${a().name}  ${sizeText(a().size)}` : a().name), size: 12, color: "$muted" }),
            button({
              icon: "book-open",
              label: () => (openingAt() === a().index ? "Opening…" : "Open"),
              class: "flat",
              hidden: () => !opensHere(a()) || e()?.outbox === true,
              onClick: () => openAttachment(a().index, a().name),
            }),
          ),
        { gap: 4 },
      ),
      label({ text: openError, size: 12, class: "err", hidden: () => openError() === "" }),
      hstack(
        { gap: 6, hidden: () => !last() || e()?.outbox === true },
        button({ icon: "reply", label: "Reply", onClick: () => e() && write(replyDraft(e()!, me(), false)) }),
        button({ icon: "reply-all", label: "Reply all", onClick: () => e() && write(replyDraft(e()!, me(), true)) }),
        button({ icon: "forward", label: "Forward", onClick: () => e() && write(forwardDraft(e()!)) }),
      ),
    );
  };

  const reader = (t: Thread): UiNode => {
    // Without the HTML (it's read into text), so a long thread fits a bus message.
    const emailDocs = db.live({ type: "Email", where: { threadId: t.threadId }, orderBy: [["date", "asc"]], limit: 500, fields: READER_FIELDS });
    onCleanup(() => emailDocs.close());
    const emails = memo(() => emailDocs().map(emailOf));
    newest = () => emails()[emails().length - 1];
    onCleanup(() => (newest = () => undefined));
    const current = () => opened() ?? t;
    const chips = () =>
      current()
        .labels.map(labelName)
        .filter((n): n is string => n !== undefined);
    const inInbox = () => current().labels.includes("INBOX");
    return vstack(
      { grow: 1 },
      hstack(
        { gap: 6, padding: 10, align: "center" },
        button({
          icon: () => (inInbox() ? "archive" : "archive-restore"),
          label: () => (inInbox() ? "Archive" : "Move to Inbox"),
          onClick: () => (inInbox() ? archive(current()) : change(current(), ["INBOX"], ["TRASH", "SPAM"])),
        }),
        button({ icon: "trash-2", label: "Trash", onClick: () => trash(current()) }),
        button({ icon: "tag", label: "Label as", onClick: () => setPicking({ mode: "label", thread: current() }) }),
        button({ icon: "folder-input", label: "Move to", onClick: () => setPicking({ mode: "move", thread: current() }) }),
        // Icons alone, so the toolbar fits beside the thread list.
        button({ icon: () => (current().unread > 0 ? "mail-open" : "mail"), onClick: () => toggleRead(current()) }),
        button({
          icon: "star",
          text_color: () => (current().labels.includes("STARRED") ? "$star" : "$text"),
          onClick: () => toggleStar(current()),
        }),
      ),
      label({ text: printError, class: "err", hidden: () => printError() === "" }),
      vstack(
        { gap: 4, padding: [0, 14, 8, 14], hidden: () => webLink() === null },
        label({ text: linkError, class: "err" }),
        hstack(
          { gap: 8, align: "center" },
          icon({ name: "link", color: "$muted" }),
          label({ text: () => webLink() ?? "", size: 12, grow: 1, truncate: true }),
          button({ label: "Copy link", onClick: () => webLink() && void setClipboard(webLink()!) }),
          button({ icon: "x", onClick: () => setWebLink(null) }),
        ),
      ),
      scroll(
        { grow: 1, gap: 10, padding: [0, 14, 14, 14] },
        label({ text: () => current().subject || "(no subject)", size: 20, weight: "bold" }),
        label({ text: () => chips().join("  ·  "), size: 12, color: "$muted", hidden: () => chips().length === 0 }),
        listStatus({ loading: emailDocs.loading }),
        each(
          () => emails().map((e) => e.id),
          (id) => id,
          (id) =>
            message(
              () => emails().find((e) => e.id === id()),
              () => emails()[emails().length - 1]?.id === id(),
            ),
          { gap: 10 },
        ),
      ),
    );
  };

  const right = vstack(
    { grow: 1 },
    vstack({ padding: 20, hidden: () => opened() !== null }, label({ text: "No thread open.", color: "$muted" })),
    // Growing, so the reader (and its scroll view) gets the pane's height rather
    // than its content's: a long thread scrolls.
    each(
      () => (opened() ? [opened()!.id] : []),
      (id) => id,
      () => reader(opened()!),
      { grow: 1 },
    ),
  );

  actions = () => {
    const t = opened();
    const has = (l: string) => t?.labels.includes(l) === true;
    /** One that's done to the open thread, when `can`. */
    const onThread = (id: string, label: string, can: boolean, run: (t: Thread) => unknown): AppAction => ({
      id,
      label,
      enabled: t !== null && can,
      run: () => {
        const now = opened();
        if (now) run(now);
      },
    });
    /** Write what `draft` makes of the open thread's last message. */
    const answer = (draft: (e: Email) => Draft) => () => {
      const e = newest();
      if (e && !e.outbox) write(draft(e));
    };
    return [
      { id: "new-document", label: NEW_MAIL, run: () => write(newDraft()) },
      findAction(searchField, "Find Mail"),
      { id: "mail.edit-search", label: "Search with Options…", run: editSearch },
      onThread("print", "Print…", true, () => printers.get(newest()?.id ?? "")?.()),
      onThread("mail.reply", "Reply", true, answer((e) => replyDraft(e, me(), false))),
      onThread("mail.reply-all", "Reply All", true, answer((e) => replyDraft(e, me(), true))),
      onThread("mail.forward", "Forward", true, answer(forwardDraft)),
      onThread("mail.archive", "Archive", has("INBOX"), archive),
      onThread("delete", "Move to Trash", !has("TRASH"), trash),
      onThread("mail.mark-read", "Mark as Read", (t?.unread ?? 0) > 0, (t) => change(t, [], ["UNREAD"])),
      onThread("mail.mark-unread", "Mark as Unread", t?.unread === 0, (t) => change(t, ["UNREAD"], [])),
      onThread("mail.star", "Star", !has("STARRED"), (t) => change(t, ["STARRED"], [])),
      onThread("mail.unstar", "Unstar", has("STARRED"), (t) => change(t, [], ["STARRED"])),
      { id: "undo", enabled: undo() !== null, run: undoIt },
      { id: "zoom-in", label: BIGGER, run: () => zoom(BIGGER) },
      { id: "zoom-out", label: SMALLER, run: () => zoom(SMALLER) },
      { id: "zoom-reset", label: NORMAL, run: () => zoom(NORMAL) },
      { id: "app-settings", run: settings },
      { id: "mail.help", label: HELP, run: help },
    ];
  };

  // --- Gmail's keyboard shortcuts ------------------------------------------------------

  const gmailKeys = stored(SHORTCUTS_KEY, shortcutsOn);
  const [listing, setListing] = signal(false);
  const act = (id: string) => () => {
    const a = actions().find((a) => a.id === id);
    if (a && a.enabled !== false) a.run?.();
  };
  /** Open the conversation `by` rows down from the open one, or the first. */
  const step = (by: number) => () => {
    const list = shown();
    const at = list.findIndex((t) => t.id === openId());
    const to = list[at < 0 ? 0 : at + by];
    if (to && to.id !== openId()) open(to);
  };
  const goTo = (key: string) => () =>
    batch(() => {
      setSearch("");
      setBoxKey(key);
      setOpenId(null);
    });
  const onOpened = (run: (t: Thread) => unknown) => () => {
    const t = opened();
    if (t) run(t);
  };
  const commands: Record<Command, () => unknown> = {
    compose: act("new-document"),
    search: () => searchField.focus(),
    older: step(1),
    newer: step(-1),
    open: step(0),
    close: () => setOpenId(null),
    archive: act("mail.archive"),
    trash: act("delete"),
    spam: onOpened((t) => !t.labels.includes("SPAM") && spam(t)),
    star: onOpened(toggleStar),
    reply: act("mail.reply"),
    "reply-all": act("mail.reply-all"),
    forward: act("mail.forward"),
    undo: act("undo"),
    read: act("mail.mark-read"),
    unread: act("mail.mark-unread"),
    label: onOpened((t) => setPicking({ mode: "label", thread: t })),
    move: onOpened((t) => setPicking({ mode: "move", thread: t })),
    inbox: goTo("INBOX"),
    starred: goTo("STARRED"),
    sent: goTo("SENT"),
    all: goTo("ALL"),
    help: () => setListing(true),
  };
  const readKey = shortcutReader();
  const onKey = (e: KeyEvent) => {
    if (!gmailKeys.value()) return;
    // Out of the search field, so the letters are shortcuts again.
    if (e.key === "Escape") return threadList.focus();
    const command = readKey(e, Date.now());
    if (command) commands[command]();
  };

  return vstack(
    { grow: 1, onKey },
    bar,
    printing.status(),
    split({ ratio: 0.17, grow: 1 }, sidebar, split({ ratio: 0.42, grow: 1 }, middle, right)),
    labelPicker({
      picking,
      setPicking,
      labels: userBoxes,
      current: (id) => threads().find((t) => t.id === id),
      toggle: labelAs,
      move: moveTo,
    }),
    queryEditor({
      editing,
      close: () => setEditing(null),
      saved: queryStore.value,
      labels: userBoxes,
      search: setSearch,
      save: (q, was) => {
        queryStore.save(withQuery(queryStore.value(), q, was));
        batch(() => {
          setSearch("");
          setOpenId(null);
          setBoxKey(`query:${q.name}`);
        });
      },
      remove: (name) => {
        queryStore.save(queryStore.value().filter((q) => q.name !== name));
        batch(() => {
          setOpenId(null);
          setBoxKey("INBOX");
        });
      },
    }),
    shortcutList({ shown: listing, close: () => setListing(false) }),
  );
});
