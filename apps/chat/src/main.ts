// Chat: conversations from every chat network in one place.
//
// A rail of views down the left (all chats, direct messages, each space, and each
// account if there are several, with unread counts), the conversations of the one chosen in the middle
// (newest first, one live query), and the conversation opened on the right:
// its timeline and a composer. The app is built against the chat service
// interface, not any one service: it reads documents and changes them to act.
// Sending makes an outbox Message; reacting, editing and deleting change a
// message and mark it pending; reading a conversation sets its readUpTo. The
// service tells the network: chatd-imessage on the device, for reading a Mac's
// messages only, and chatd-dummy, with made-up friends, under `make mac`. Presence and
// typing come on each service's `presence` stream.

import style from "./style.css";
import {
  button,
  db,
  dialog,
  each,
  effect,
  hstack,
  html,
  icon,
  image,
  label,
  listStatus,
  memo,
  menu,
  onCleanup,
  opens,
  openWindow,
  rect,
  request,
  scroll,
  scrollControl,
  setClipboard,
  signal,
  split,
  stream,
  textControl,
  textField,
  untrack,
  virtualList,
  vstack,
  type PresenceEvent,
  type UiNode,
} from "@idealos/sdk";
import {
  accountOf,
  bannerText,
  byActivity,
  canAct,
  clockText,
  conversationOf,
  COPY,
  DELETE,
  deletePatch,
  EDIT,
  editPatch,
  faceFor,
  faceOf,
  firstSteps,
  formattedRuns,
  inView,
  keeping,
  kindsOf,
  loadProblem,
  MAC,
  matches,
  messageActions,
  messageOf,
  CHAT_SETTINGS,
  moreMessages,
  networkName,
  outboxMessage,
  PAGE,
  personKey,
  photosOf,
  previewText,
  quoteText,
  reactionOf,
  READ_ONLY,
  readPatch,
  REPLY,
  serviceName,
  statusLine,
  subtitle,
  titleOf,
  toggledReactions,
  typingText,
  unreadIn,
  viewKey,
  viewName,
  viewsOf,
  whenShort,
  words,
  type Conversation,
  type Face,
  type Message,
  type View,
} from "./chat.ts";

const VIEW_ROW = 30;
/** A conversation's row: its name and when, then the last message. */
const CONVO_ROW = 58;
/** Someone's picture in a circle, `size` across: their photo, or else their
 * initials. A group, whose `face` is null, has a sign of its own. */
function avatar(face: () => Face | null, size: number): UiNode {
  const photo = () => face()?.photo ?? "";
  const letters = () => (photo() ? "" : (face()?.initials ?? ""));
  return hstack(
    { class: "avatar", w: size, h: size, align: "center", justify: "center" },
    each(() => (photo() ? [photo()] : []), (p) => p, (p) => image({ blob: p, w: size, h: size, radius: size / 2, fit: "cover" })),
    label({ text: letters, size: Math.round(size * 0.38), weight: "bold", class: "avatar-text", hidden: () => !letters() }),
    icon({ name: () => (face() ? "user" : "users"), size: Math.round(size * 0.5), class: "avatar-text", hidden: () => !!photo() || !!letters() }),
  );
}

/** The newest this many formatted bodies are fetched (each up to 64 KB, within a bus message). */
const FORMATTED = 40;
/** Say the user is still typing at most this often. */
const TYPING_EVERY = 4000;
/** How long until a chat service that went away is asked for its presence again. */
const LISTEN_AGAIN = 5000;

await openWindow({ title: "Chat", width: 1120, height: 740, style }, () => {
  const convoDocs = db.live({ type: "Conversation", orderBy: [["lastMessage.sent", "desc"]], limit: 2000 });
  const accountDocs = db.live({ type: "ChatAccount", limit: 20 });
  const contactDocs = db.live({ type: "Contact", where: { photo: { $exists: true } }, fields: ["emails", "phones", "photo"], limit: 5000 });
  onCleanup(() => {
    contactDocs.close();
    convoDocs.close();
    accountDocs.close();
  });

  const asConversation = keeping(conversationOf);
  const convos = memo(() => byActivity(convoDocs().map(asConversation)));
  const photos = memo(() => photosOf(contactDocs()));
  const accounts = memo(() => accountDocs().map(accountOf));
  const views = memo(() => viewsOf(convos(), accounts()));
  const [viewId, setViewId] = signal("all");
  const view = (): View => views().find((v) => viewKey(v) === viewId()) ?? views()[0]!;
  const [search, setSearch] = signal("");
  const shown = memo(() => {
    const ws = words(search());
    return convos().filter((c) => inView(c, view()) && matches(c, ws));
  });
  const [openId, setOpenId] = signal<string | null>(null);
  const opened = memo(() => convos().find((c) => c.id === openId()) ?? null);
  const [problem, setProblem] = signal("");
  const fail = (e: Error) => setProblem(e.message);
  const loaded = () => loadProblem([convoDocs.error(), accountDocs.error()]);
  const [now, setNow] = signal(Date.now());
  const clock = setInterval(() => setNow(Date.now()), 60_000);
  onCleanup(() => clearInterval(clock));

  // Presence and typing, for now only: from the stream of each service with an account.
  const [presence, setPresence] = signal<Record<string, string>>({});
  const [typing, setTyping] = signal<Record<string, string[]>>({});
  const kinds = memo(() => kindsOf(accounts()).join(" "));
  const listening = new Map<string, () => void>();
  const listen = (kind: string) => {
    const stop = stream<PresenceEvent>(
      serviceName(kind),
      "presence",
      null,
      (e) => {
        if ("presence" in e) setPresence({ ...presence(), [personKey(kind, e.presence.user)]: e.presence.state });
        else setTyping({ ...typing(), [e.typing.conversation]: e.typing.users });
      },
      // It isn't running, or stopped: ask again in a while.
      () => {
        const again = setTimeout(() => listen(kind), LISTEN_AGAIN);
        listening.set(kind, () => clearTimeout(again));
      },
    );
    listening.set(kind, stop);
  };
  effect(() => {
    const now = kinds().split(" ").filter((k) => k !== "");
    untrack(() => {
      for (const [kind, stop] of [...listening]) {
        if (now.includes(kind)) continue;
        listening.delete(kind);
        stop();
      }
      for (const kind of now) if (!listening.has(kind)) listen(kind);
    });
  });
  onCleanup(() => listening.forEach((stop) => stop()));

  // Reading what's open: as it opens, and as messages come while it's open.
  effect(() => {
    const c = opened();
    const patch = c ? readPatch(c) : null;
    if (c && patch) db.update(c.id, patch).catch(fail);
  });

  // --- The rail ------------------------------------------------------------------

  const viewRow = (i: number) => {
    const v = () => views()[i];
    const count = () => (v() ? unreadIn(convos(), v()!) : 0);
    const state = () => (v()?.kind === "account" ? (v() as { state: string }).state : "");
    const iconOf = () => (state() ? "triangle-alert" : { all: "messages-square", direct: "user", space: "users", account: "at-sign" }[v()?.kind ?? "all"]);
    return hstack(
      { gap: 10, align: "center", padding: [0, 8], hidden: () => v() === undefined },
      icon({ name: iconOf, color: "$muted" }),
      label({ text: () => (v() ? viewName(v()!) : ""), truncate: true, grow: 1, weight: () => (count() > 0 ? "bold" : "normal") }),
      label({ text: () => state() || (count() > 0 ? String(count()) : ""), size: 12, color: "$muted" }),
    );
  };
  // Several are views of their own, above.
  const account = () => (accounts().length === 1 ? accounts()[0] : undefined);
  const rail = vstack(
    { gap: 8, padding: 10 },
    virtualList(
      {
        count: () => views().length,
        rowHeight: VIEW_ROW,
        grow: 1,
        selectable: "single",
        selected: () => {
          const i = views().findIndex((v) => viewKey(v) === viewId());
          return i >= 0 ? [i] : [];
        },
        onSelectionChange: (rows) => {
          const v = views()[rows[0] ?? -1];
          if (v) setViewId(viewKey(v));
        },
      },
      viewRow,
    ),
    label({ text: () => account()?.name || account()?.user || "", size: 12, color: "$muted", truncate: true, hidden: () => !account() }),
    label({ text: () => account()?.user ?? "", size: 12, color: "$muted", truncate: true, hidden: () => !account()?.name || account()?.service === MAC }),
  );

  // --- The conversations ---------------------------------------------------------

  const convoRow = (i: number) => {
    const c = () => shown()[i];
    const unread = () => (c()?.unread ?? 0) > 0 && !c()?.muted;
    const weight = () => (unread() ? "bold" : "normal");
    return hstack(
      { gap: 8, padding: [6, 12], hidden: () => c() === undefined },
      vstack({ w: 8, padding: [14, 0, 0, 0] }, rect({ w: 8, h: 8, radius: 4, color: "$accent", hidden: () => !unread() })),
      vstack({ padding: [5, 2, 0, 0] }, avatar(() => (c() ? faceFor(c()!, photos()) : null), 36)),
      vstack(
        { gap: 2, grow: 1 },
        hstack(
          { gap: 6, align: "center" },
          label({ text: () => (c() ? titleOf(c()!) : ""), weight, truncate: true, grow: 1 }),
          icon({ name: "lock", color: "$muted", hidden: () => !c()?.encrypted }),
          icon({ name: "bell-off", color: "$muted", hidden: () => !c()?.muted }),
          // In a row of their own, which doesn't shrink: a long title is cut instead.
          hstack(
            { gap: 6, align: "center" },
            label({ text: () => (c() ? networkName(c()!.network) : ""), size: 11, class: "badge" }),
            label({ text: () => whenShort(c()?.lastMessage?.sent ?? 0, now()), size: 12, color: "$muted" }),
          ),
        ),
        hstack(
          { gap: 6, align: "center" },
          label({ text: () => (c() ? previewText(c()!) : ""), size: 12, color: "$muted", truncate: true, grow: 1 }),
          label({ text: "@", size: 12, weight: "bold", class: "mention", hidden: () => (c()?.mentions ?? 0) === 0 }),
          label({ text: () => String(c()?.unread ?? 0), size: 11, class: () => (c()?.muted ? "count-muted" : "count"), hidden: () => (c()?.unread ?? 0) === 0 }),
        ),
      ),
    );
  };
  const emptiness = () => {
    if (!convoDocs.ready()) return "";
    if (convos().length === 0) return "No conversations yet.";
    if (shown().length === 0) return search().trim() ? "No conversations match." : `Nothing in ${viewName(view())}.`;
    return "";
  };
  const CONVO_MENU = ["Mark as read", "Mute", "Unmute"];
  const middle = vstack(
    { grow: 1 },
    hstack({ gap: 8, padding: 10, align: "center" }, label({ text: () => viewName(view()), size: 20, weight: "bold", grow: 1 })),
    hstack({ padding: [0, 10, 6, 10] }, textField({ search: true, placeholder: "Search", value: search, onChange: setSearch, grow: 1 })),
    listStatus({ loading: convoDocs.loading, empty: emptiness, padding: [4, 12] }),
    virtualList(
      {
        count: () => shown().length,
        rowHeight: CONVO_ROW,
        grow: 1,
        selectable: "single",
        selected: () => {
          const i = shown().findIndex((c) => c.id === openId());
          return i >= 0 ? [i] : [];
        },
        onSelectionChange: (rows) => {
          const c = shown()[rows[0] ?? -1];
          if (c && c.id !== openId()) setOpenId(c.id);
        },
        contextMenu: CONVO_MENU,
        onContextMenu: (item) => {
          const c = opened();
          if (!c) return;
          if (item === "Mark as read") {
            const patch = readPatch(c);
            if (patch) db.update(c.id, patch).catch(fail);
          } else if (item === "Mute" || item === "Unmute") {
            db.update(c.id, { muted: item === "Mute", pending: true }).catch(fail);
          }
        },
      },
      convoRow,
    ),
  );

  // --- The open conversation ---------------------------------------------------

  const timeline = (c: Conversation): UiNode => {
    const fields = ["conversation", "kind", "sender", "text", "truncated", "sent", "replyTo", "reactions", "attachments", "mentionsMe", "edited", "redacted", "outbox", "sendError", "pending", "syncError"];
    const where = { conversation: { $link: c.id } };
    const newest = (limit: number) => ({ limit, docs: db.live({ type: "Message", where, orderBy: [["sent", "desc"]], limit, fields }) });
    const [timed, setTimed] = signal(newest(PAGE));
    // The same with more older messages, on its way: shown once it's all here.
    const [longer, setLonger] = signal<ReturnType<typeof newest> | null>(null);
    const msgDocs = () => timed().docs();
    // Formatted bodies on their own, so a timeline of them stays within a bus message.
    const formattedDocs = db.live({ type: "Message", where: { ...where, formatted: { $exists: true } }, orderBy: [["sent", "desc"]], limit: FORMATTED, fields: ["formatted"] });
    onCleanup(() => {
      timed().docs.close();
      longer()?.docs.close();
      formattedDocs.close();
    });
    const asMessage = keeping(messageOf);
    const messages = memo(() => msgDocs().map(asMessage).reverse());
    const byKey = memo(() => new Map(messages().map((m) => [m.id, m])));
    const formatted = memo(() => new Map(formattedDocs().map((d) => [d.id, d.data.formatted])));
    const byId = (id: string | null) => (id ? byKey().get(id) : undefined);
    const current = () => opened() ?? c;
    const group = () => current().kind !== "direct";

    const toScroll = scrollControl();
    // To the newest message as it comes or changes, not as older ones do.
    let last = "";
    effect(() => {
      const d = msgDocs()[0];
      const now = d ? `${d.id} ${d.updated}` : "";
      if (now !== "" && now !== last) toScroll.scrollTo(1e9);
      last = now;
    });
    const showOlder = () => {
      const t = timed();
      const limit = t.docs.ready() && !longer() ? moreMessages(t.limit, t.docs().length) : null;
      if (limit !== null) setLonger(newest(limit));
    };
    effect(() => {
      const l = longer();
      if (!l || l.docs.loading()) return;
      untrack(() => {
        const shown = timed().docs;
        if (l.docs.ready()) {
          toScroll.holdPlace();
          setTimed(l);
          shown.close();
        } else l.docs.close();
        setLonger(null);
      });
    });

    // The composer: a new message, a reply, or an edit of the user's own.
    const [text, setText] = signal("");
    const [replying, setReplying] = signal<Message | null>(null);
    const [editing, setEditing] = signal<Message | null>(null);
    const [composeProblem, setComposeProblem] = signal("");
    const [deleting, setDeleting] = signal<Message | null>(null);
    const field = textControl();
    // Opening a conversation is to write in it.
    if (!c.readOnly) setTimeout(() => field.focus(), 0);
    let lastTyped = 0;
    const sayTyping = (yes: boolean) => {
      request(serviceName(current().service), "typing", { conversation: c.id, typing: yes }).catch(() => {});
    };
    const onType = (v: string) => {
      setText(v);
      setComposeProblem("");
      const t = Date.now();
      if (v !== "" && !editing() && t - lastTyped > TYPING_EVERY) {
        lastTyped = t;
        sayTyping(true);
      }
    };
    const clearComposer = () => {
      setText("");
      setReplying(null);
      setEditing(null);
      setComposeProblem("");
    };
    const send = () => {
      const e = editing();
      if (e) {
        const r = editPatch(e, text());
        if ("problem" in r) return setComposeProblem(r.problem);
        db.update(e.id, r.patch).then(clearComposer, (err: Error) => setComposeProblem(err.message));
        return;
      }
      const txn = `chat-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
      const r = outboxMessage(c.id, text(), replying()?.id ?? null, Date.now(), txn);
      if ("problem" in r) return setComposeProblem(r.problem);
      lastTyped = 0;
      sayTyping(false);
      db.put("Message", r.data).then(clearComposer, (err: Error) => setComposeProblem(`Couldn't keep it to send: ${err.message}`));
    };
    const act = (m: Message, action: string) => {
      const emoji = reactionOf(action);
      if (emoji) db.update(m.id, { reactions: toggledReactions(m.reactions, emoji), pending: true, syncError: null }).catch(fail);
      else if (action === REPLY) {
        setEditing(null);
        setReplying(m);
        field.focus();
      } else if (action === EDIT) {
        setReplying(null);
        setEditing(m);
        setText(m.text);
        field.focus();
      } else if (action === DELETE) setDeleting(m);
      else if (action === COPY) void setClipboard(m.text);
    };

    // A line such as "Ada joined", which nobody said.
    const systemLine = (m: () => Message | undefined) =>
      hstack({ justify: "center" }, label({ text: () => (m() ? `${m()!.text} · ${clockText(m()!.sent)}` : ""), size: 12, color: "$muted" }));

    const bubble = (m: () => Message | undefined) => {
      const mine = () => m()?.sender.me === true;
      const tree = () => (m() && !m()!.redacted ? formatted().get(m()!.id) : undefined);
      // Simple formatting as runs of a label, which follow the theme; the rest through the html node.
      const runs = memo(() => (tree() === undefined ? null : formattedRuns(tree())));
      const page = () => (tree() !== undefined && runs() === null ? tree() : undefined);
      const reactions = () => m()?.reactions ?? [];
      const said = vstack(
        { gap: 4, grow: 1, align: () => (mine() ? "end" : "start"), contextMenu: () => (m() ? messageActions(m()!, current()) : []), onContextMenu: (a) => m() && act(m()!, a) },
        label({ text: () => m()?.sender.name ?? "", size: 12, weight: "bold", color: "$muted", hidden: () => mine() || !group() }),
        vstack(
          { gap: 4, padding: [8, 12], max_w: 520, class: () => (mine() ? "bubble-mine" : m()?.mentionsMe ? "bubble-mention" : "bubble") },
          label({ text: () => quoteText(byId(m()?.replyTo ?? null)), size: 12, class: () => (mine() ? "quote-mine" : "quote"), hidden: () => !m()?.replyTo }),
          label({ text: () => (m()?.redacted ? "Message deleted" : m()?.text || ""), selectable: true, class: () => (m()?.redacted ? "quote" : ""), hidden: () => tree() !== undefined }),
          label({ runs: () => runs() ?? [], selectable: true, hidden: () => runs() === null }),
          html({ doc: () => page() ?? null, source: () => `chat ${m()?.id ?? ""}`, hidden: () => page() === undefined }),
          each(
            () => m()?.attachments ?? [],
            (a) => a.name,
            (a) => hstack({ gap: 6, align: "center" }, icon({ name: "paperclip", color: "$muted" }), label({ text: () => a().name, size: 12, color: "$muted" })),
            { gap: 2 },
          ),
          label({ text: "This message was too long to keep in full.", size: 12, color: "$muted", hidden: () => !m()?.truncated }),
        ),
        hstack(
          { gap: 4, hidden: () => reactions().length === 0 },
          each(
            reactions,
            (r) => r.emoji,
            (r) =>
              button({
                label: () => `${r().emoji} ${r().count}`,
                size: 12,
                class: () => (r().mine ? "reaction-mine" : ""),
                onClick: () => m() && canAct(current()) && act(m()!, `React ${r().emoji}`),
              }),
            {},
          ),
        ),
        hstack(
          { gap: 6, align: "center" },
          label({ text: () => (m() ? clockText(m()!.sent) : ""), size: 11, color: "$muted" }),
          label({ text: "edited", size: 11, color: "$muted", hidden: () => !m()?.edited || m()?.redacted === true }),
          label({ text: () => (m() ? statusLine(m()!) : ""), size: 11, class: () => (m()?.sendError || m()?.syncError ? "err" : ""), color: "$muted", hidden: () => !m() || statusLine(m()!) === "" }),
          button({ label: "Try again", size: 12, hidden: () => !m()?.sendError, onClick: () => m() && db.update(m()!.id, { sendError: null }).catch(fail) }),
          button({ label: "Discard", size: 12, hidden: () => !m()?.sendError, onClick: () => m() && db.remove(m()!.id).catch(fail) }),
          menu({ icon: "ellipsis", options: () => (m() ? messageActions(m()!, current()) : []), hidden: () => !m() || messageActions(m()!, current()).length === 0, onChoose: (a) => m() && act(m()!, a) }),
        ),
      );
      // In a group, the picture of whoever says it. Who that is doesn't change.
      if (mine() || !group()) return said;
      const from = () => m()?.sender;
      return hstack({ gap: 8, align: "start" }, avatar(() => faceOf(current(), from()?.id ?? "", from()?.name ?? "", photos()), 32), said);
    };

    return vstack(
      { grow: 1 },
      hstack(
        { gap: 10, padding: [10, 14], align: "center" },
        avatar(() => faceFor(current(), photos()), 40),
        vstack(
          { gap: 2, grow: 1 },
          label({ text: () => titleOf(current()), size: 20, weight: "bold", truncate: true }),
          label({ text: () => subtitle(current(), (u) => presence()[personKey(current().service, u)]), size: 12, color: "$muted" }),
        ),
      ),
      hstack({ padding: [0, 14], hidden: () => current().syncError === "" }, label({ text: () => current().syncError, class: "err" })),
      scroll(
        { grow: 1, gap: 12, padding: [6, 14, 14, 14], control: toScroll, onNearTop: showOlder },
        listStatus({ loading: () => timed().docs.loading(), empty: () => (timed().docs.ready() && messages().length === 0 ? "No messages yet." : "") }),
        each(
          messages,
          (m) => m.id,
          // A memo, so a message that hasn't changed isn't done again with those that have.
          (m) => (m().kind === "system" ? systemLine : bubble)(memo(m)),
          { gap: 12 },
        ),
      ),
      hstack({ padding: [0, 14], hidden: () => (typing()[c.id] ?? []).length === 0 }, label({ text: () => typingText(typing()[c.id] ?? []), size: 12, color: "$muted" })),
      hstack(
        { gap: 8, align: "center", padding: [6, 14], class: "replying", hidden: () => !replying() && !editing() },
        icon({ name: () => (editing() ? "pencil" : "reply"), color: "$muted" }),
        label({ text: () => (editing() ? "Editing your message" : `Replying to ${quoteText(replying() ?? undefined)}`), size: 12, truncate: true, grow: 1 }),
        button({ icon: "x", onClick: clearComposer }),
      ),
      hstack({ padding: [0, 14], hidden: () => composeProblem() === "" }, label({ text: composeProblem, class: "err" })),
      hstack(
        { gap: 8, padding: [8, 14, 14, 14], align: "center", hidden: () => current().readOnly },
        textField({ control: field, placeholder: () => `Message ${titleOf(current())}`, value: text, onChange: onType, onSubmit: send, grow: 1 }),
        button({ icon: "send", label: () => (editing() ? "Save" : "Send"), class: "primary", onClick: send }),
      ),
      hstack({ padding: [8, 14, 14, 14], hidden: () => !current().readOnly }, label({ text: READ_ONLY, size: 12, color: "$muted" })),
      dialog(
        { hidden: () => deleting() === null, onCancel: () => setDeleting(null), gap: 12, padding: 20, w: 420 },
        label({ text: "Delete this message?", size: 18, weight: "bold" }),
        label({ text: "It's deleted for everyone in the conversation.", color: "$muted" }),
        hstack(
          { gap: 8, justify: "end" },
          button({ label: "Cancel", onClick: () => setDeleting(null) }),
          button({
            label: "Delete",
            class: "danger",
            onClick: () => {
              const m = deleting();
              setDeleting(null);
              if (m) db.update(m.id, deletePatch()).catch(fail);
            },
          }),
        ),
      ),
    );
  };

  const first = () => firstSteps(convoDocs.ready() && accountDocs.ready(), accounts(), convos());
  const right = vstack(
    { grow: 1 },
    vstack({ padding: 20, hidden: () => opened() !== null || first() !== null }, label({ text: "No conversation open.", color: "$muted" })),
    vstack(
      { gap: 10, padding: 20, hidden: () => first() === null },
      label({ text: () => first()?.title ?? "", size: 18, weight: "bold" }),
      label({ text: () => first()?.text ?? "", color: "$muted" }),
      hstack({ hidden: () => accounts().length > 0 }, button({ label: "Open Settings", class: "primary", onClick: () => void opens.openUrl(CHAT_SETTINGS).catch(fail) })),
    ),
    each(
      () => (opened() ? [opened()!.id] : []),
      (id) => id,
      () => timeline(opened()!),
      { grow: 1 },
    ),
  );

  return vstack(
    { grow: 1 },
    hstack(
      { gap: 8, align: "center", padding: [8, 14], class: "banner", hidden: () => !accountDocs.ready() || bannerText(accounts()) === "" },
      icon({ name: "triangle-alert" }),
      label({ text: () => bannerText(accounts()), grow: 1 }),
    ),
    hstack({ padding: [4, 14], hidden: () => problem() === "" && loaded() === "" }, label({ text: () => problem() || loaded(), class: "err" })),
    split({ ratio: 0.16, grow: 1 }, rail, split({ ratio: 0.36, grow: 1 }, middle, right)),
  );
});
