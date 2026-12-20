// Ask: questions for the language model on this computer.
//
// Each conversation is kept as an `AskConversation` document: chats down the
// left, newest first; the open one on the right, the person's questions in
// tinted bubbles and the model's answers as plain text. modeld's streamed `chat`
// answers (see docs/api.md): the first question loads the model (seconds on a
// Pi), and the answer appears as it's written, a few words a second. Stop ends
// it where it is; the answer so far is kept, and marked as stopped. Nothing
// leaves the computer.

import style from "./style.css";
import {
  agoText,
  button,
  db,
  each,
  effect,
  hstack,
  label,
  listStatus,
  memo,
  onCleanup,
  openWindow,
  progressBar,
  request,
  requestWithProgress,
  scroll,
  scrollControl,
  signal,
  split,
  stream,
  textControl,
  textField,
  virtualList,
  vstack,
  type Progress,
  type RequestError,
} from "@idealos/sdk";
import {
  answerNote,
  conversationOf,
  CONVERSATION_TYPE,
  failureText,
  forModel,
  installText,
  MAX_CONVERSATIONS,
  phaseAfter,
  phaseText,
  textOf,
  titleOf,
  type Conversation,
  type Install,
  updateAvailable,
  type ModelDownload,
  type Message,
  type Phase,
} from "./chat.ts";

const ROW = 48;

await openWindow({ title: "Ask", width: 860, height: 640, style }, () => {
  const docs = db.live({ type: CONVERSATION_TYPE, orderBy: [["updated", "desc"]], limit: MAX_CONVERSATIONS });
  onCleanup(() => docs.close());
  const conversations = memo(() =>
    docs()
      .map((d) => conversationOf(d.id, d.data))
      .filter((c): c is Conversation => c !== null),
  );

  // The open conversation: its id once it's saved, and its messages, which this
  // window keeps while it's open (an answer streams into the last one).
  const [openId, setOpenId] = signal<string | null>(null);
  const [messages, setMessages] = signal<Message[]>([]);
  const [question, setQuestion] = signal("");
  const [phase, setPhase] = signal<Phase>({ kind: "idle" });
  const [model, setModel] = signal<string | null | undefined>(undefined);
  const [now, setNow] = signal(Date.now());
  const clock = setInterval(() => setNow(Date.now()), 30_000);
  onCleanup(() => clearInterval(clock));
  let cancel: (() => void) | null = null;
  let stopping = false;
  const input = textControl();
  const scroller = scrollControl();

  const busy = () => {
    const k = phase().kind;
    return k === "loading" || k === "reading" || k === "writing";
  };

  // What can be installed, and how installing it is going.
  const [download, setDownload] = signal<ModelDownload | null>(null);
  const [install, setInstall] = signal<Install>({ kind: "idle" });
  const [installed, setInstalled] = signal<Progress | null>(null);
  let installing: { cancel(): void } | null = null;
  onCleanup(() => installing?.cancel());
  const checkModel = () =>
    void request<{ model: string | null; download?: ModelDownload }>("model", "chat_status")
      .then((s) => {
        setModel(s.model);
        setDownload(s.download ?? null);
      })
      .catch(() => setModel(undefined));
  const update = () => updateAvailable(model(), download());
  const installModel = () => {
    if (installing) return;
    setInstall({ kind: "installing" });
    setInstalled(null);
    const req = requestWithProgress<{ model: string }>("model", "install_model", null, (p) => setInstalled(p));
    installing = req;
    req.result.then(
      () => {
        installing = null;
        setInstall({ kind: "idle" });
        checkModel();
      },
      (e: RequestError) => {
        installing = null;
        setInstall({ kind: "failed", message: e.message });
      },
    );
  };
  const cancelInstall = () => {
    installing?.cancel();
    installing = null;
    setInstall({ kind: "idle" });
  };
  checkModel();

  // Keep the newest words in view as they come.
  effect(() => {
    messages();
    scroller.scrollTo(1e9);
  });

  const save = async (list: Message[]) => {
    const data = { title: titleOf(list.find((m) => m.role === "user")?.content ?? ""), messages: list, updated: Date.now() };
    try {
      const id = openId();
      if (id) await db.update(id, data);
      else setOpenId((await db.put(CONVERSATION_TYPE, data)).id);
    } catch (err) {
      setPhase({ kind: "failed", message: `Couldn't save the conversation: ${(err as Error).message}` });
    }
  };

  /** Ask about `list`, which ends with the person's message. */
  const answer = (list: Message[]) => {
    const started = Date.now();
    stopping = false;
    setMessages([...list, { role: "assistant", content: "" }]);
    setPhase({ kind: "reading" });
    const update = (change: (m: Message) => Message) =>
      setMessages((ms) => [...ms.slice(0, -1), change(ms[ms.length - 1]!)]);
    cancel = stream<unknown, { tokens?: number; seconds?: number }>(
      "model",
      "chat",
      { messages: forModel(list) },
      (part) => {
        setPhase((p) => phaseAfter(part, p));
        const text = textOf(part);
        if (text) update((m) => ({ ...m, content: m.content + text }));
      },
      (error?: RequestError, result?) => {
        cancel = null;
        if (stopping) return;
        if (error) {
          // Keep the question, so it can be asked again; drop the empty answer.
          setMessages((ms) => (ms[ms.length - 1]?.content ? ms : ms.slice(0, -1)));
          setPhase({ kind: "failed", message: failureText(error.code, error.message) });
          if (error.code === "no_model") checkModel();
        } else {
          update((m) => ({ ...m, content: m.content.trim(), seconds: result?.seconds ?? (Date.now() - started) / 1000, tokens: result?.tokens }));
          setPhase({ kind: "idle" });
          setModel((m) => m ?? "a model");
        }
        void save(messages());
      },
    );
  };

  const send = () => {
    const q = question().trim();
    if (!q || busy()) return;
    setQuestion("");
    answer([...messages(), { role: "user", content: q }]);
  };
  const stop = () => {
    if (!cancel) return;
    stopping = true;
    cancel();
    cancel = null;
    setMessages((ms) => {
      const last = ms[ms.length - 1]!;
      return last.content ? [...ms.slice(0, -1), { ...last, content: last.content.trim(), stopped: true }] : ms.slice(0, -1);
    });
    setPhase({ kind: "idle" });
    void save(messages());
  };
  const tryAgain = () => {
    const ms = messages();
    if (ms[ms.length - 1]?.role === "user") answer(ms);
  };
  const open = (c: Conversation | null) => {
    if (busy()) stop();
    setOpenId(c?.id ?? null);
    setMessages(c?.messages ?? []);
    setPhase({ kind: "idle" });
    input.select(0, 0);
  };
  const remove = async () => {
    const id = openId();
    if (busy()) stop();
    open(null);
    if (id) await db.remove(id).catch(() => {});
  };

  // --- The list of chats ---------------------------------------------------------

  const row = (i: number) => {
    const c = () => conversations()[i];
    return vstack(
      { gap: 2, padding: [6, 12], justify: "center", hidden: () => c() === undefined },
      label({ text: () => c()?.title ?? "", truncate: true }),
      label({ text: () => (c() ? agoText(c()!.updated, now()) : ""), size: 12, color: "$muted", truncate: true }),
    );
  };
  const left = vstack(
    { grow: 1, min_w: 200 },
    hstack(
      { gap: 8, padding: 10, align: "center" },
      label({ text: "Ask", size: 20, weight: "bold", grow: 1 }),
      button({ icon: "square-pen", label: "New Chat", onClick: () => open(null) }),
    ),
    listStatus({
      loading: docs.loading,
      empty: () => (docs.ready() && conversations().length === 0 ? "Your chats show here." : ""),
      padding: [8, 12],
    }),
    virtualList(
      {
        count: () => conversations().length,
        rowHeight: ROW,
        grow: 1,
        selectable: "single",
        selected: () => {
          const i = conversations().findIndex((c) => c.id === openId());
          return i >= 0 ? [i] : [];
        },
        onSelectionChange: (rows) => {
          const c = conversations()[rows[0] ?? -1];
          if (c && c.id !== openId()) open(c);
        },
      },
      row,
    ),
  );

  // --- The open conversation -----------------------------------------------------

  const bubble = (m: () => Message, last: () => boolean) =>
    m().role === "user"
      ? hstack({ justify: "end", padding: [4, 0] }, vstack({ class: "question", padding: [8, 12], max_w: 520 }, label({ text: () => m().content, selectable: true })))
      : vstack(
          { gap: 4, padding: [4, 0] },
          label({
            text: () => m().content || (last() && busy() ? "…" : ""),
            selectable: true,
            color: () => (m().content ? "" : "$muted"),
          }),
          label({ text: () => answerNote(m()), size: 12, color: "$muted", hidden: () => !answerNote(m()) }),
        );
  const indexed = () => messages().map((m, i) => ({ m, i }));
  const welcome = vstack(
    { gap: 8, padding: [40, 24], align: "center", hidden: () => messages().length > 0 },
    label({ text: "Ask anything", size: 22, weight: "bold" }),
    label({
      text: "A small language model answers, here on this computer: nothing you ask leaves it. It knows a lot, but can be wrong, so check what matters.",
      color: "$muted",
      align: "center",
      max_w: 440,
    }),
    vstack(
      { gap: 8, align: "center", hidden: () => model() !== null && !update(), max_w: 440 },
      label({
        text: () => installText(install(), download(), update()),
        class: () => (install().kind === "failed" || !download() ? "err" : ""),
        color: "$muted",
        align: "center",
      }),
      hstack(
        { gap: 8 },
        button({
          label: () => (install().kind === "failed" ? "Try again" : update() ? "Update the model" : "Install the model"),
          icon: "download",
          class: "primary",
          hidden: () => !download() || install().kind === "installing",
          onClick: installModel,
        }),
        button({ label: "Cancel", hidden: () => install().kind !== "installing", onClick: cancelInstall }),
      ),
      progressBar({ value: installed, w: 320, hidden: () => install().kind !== "installing" }),
    ),
  );
  const right = vstack(
    { grow: 1 },
    hstack(
      { gap: 8, padding: [10, 16], align: "center", min_h: 52 },
      label({ text: () => (messages().length ? titleOf(messages()[0]!.content) : "New chat"), size: 16, weight: "bold", truncate: true, grow: 1 }),
      button({ icon: "trash-2", label: "Delete", onClick: () => void remove(), hidden: () => openId() === null }),
    ),
    scroll(
      { grow: 1, control: scroller, padding: [8, 20] },
      welcome,
      each(indexed, ({ i }) => String(i), (x) => bubble(() => x().m, () => x().i === messages().length - 1), { gap: 6 }),
    ),
    hstack(
      { gap: 8, padding: [4, 16], align: "center", hidden: () => phase().kind === "idle" },
      label({ text: () => phaseText(phase()), size: 13, color: () => (phase().kind === "failed" ? "" : "$muted"), class: () => (phase().kind === "failed" ? "err" : ""), grow: 1 }),
      button({ label: "Try Again", onClick: tryAgain, hidden: () => phase().kind !== "failed" || messages()[messages().length - 1]?.role !== "user" }),
    ),
    hstack(
      { gap: 8, padding: [8, 16, 14, 16], align: "center" },
      textField({ placeholder: "Ask a question", value: question, onChange: setQuestion, onSubmit: send, control: input, grow: 1 }),
      button({ icon: "arrow-up", label: "Ask", onClick: send, hidden: busy }),
      button({ icon: "square", label: "Stop", onClick: stop, hidden: () => !busy() }),
    ),
  );

  return split({ ratio: 0.3 }, left, right);
});
