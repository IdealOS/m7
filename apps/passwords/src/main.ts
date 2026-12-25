// Passwords: the website logins in the password vault (passwordsd), to look up,
// copy, add, change and delete.
//
// The logins down the left (by name, searchable), the one chosen on the right,
// which Edit turns into a form. The vault is locked until the person types its
// passphrase, in the system's own prompt (the compositor's `ask_passphrase`),
// which hands it to the vault: this app never sees it. Unlock asks for it. The
// window checks every few seconds whether the vault is still open (it locks
// itself when the display sleeps, or after an hour unused), and Lock locks it.
// A copied password is taken off the clipboard after a minute, if it's still
// there.

import style from "./style.css";
import {
  button,
  clipboard,
  countText,
  dialog,
  each,
  findAction,
  hstack,
  icon,
  label,
  listStatus,
  memo,
  onCleanup,
  openWindow,
  request,
  scroll,
  setClipboard,
  signal,
  split,
  textArea,
  textControl,
  textField,
  virtualList,
  vstack,
  type AppAction,
  type LoginSummary,
  type PutLoginResult,
  type SavedLogin,
  type SavedLoginsResult,
  type UiNode,
  type VaultStatus,
  type AskPassphraseResult,
} from "@idealos/sdk";
import { exporter } from "./exporter.ts";
import { importer } from "./importer.ts";
import {
  badge,
  CLEAR_AFTER_MS,
  draftOf,
  emptyDraft,
  hidden,
  hostOf,
  isLockedError,
  listed,
  phaseOf,
  putOf,
  restoreOf,
  SERVICE,
  sitesText,
  subtitle,
  whenText,
  type Draft,
} from "./logins.ts";

/** The compositor, which asks for the passphrase in its trusted layer. */
const SYSTEM = "compositor";

/** A login's row: two lines and its badge. */
const ROW = 54;
/** How often a locked window checks whether the vault was unlocked. */
const POLL_MS = 3000;

/** A login's first letter in a rounded square, `size` across. */
function letterBadge(text: () => string, size: number): UiNode {
  return vstack(
    { class: "badge", w: size, h: size, align: "center", justify: "center" },
    label({ text, size: Math.round(size * 0.42), weight: "bold", class: "badge-text" }),
  );
}

/** What the window does by name, set once it's built: a function, so it
 * follows what's shown. */
let actions = (): AppAction[] => [];

await openWindow({ title: "Passwords", width: 940, height: 640, style, menu: [{ action: "find" }], actions: () => actions() }, () => {
  const [status, setStatus] = signal<VaultStatus | null>(null);
  const [logins, setLogins] = signal<LoginSummary[]>([]);
  const [loaded, setLoaded] = signal(false);
  const [search, setSearch] = signal("");
  const [openId, setOpenId] = signal<string | null>(null);
  /** The open login, whole (with its password), once fetched. */
  const [full, setFull] = signal<SavedLogin | null>(null);
  const [showPassword, setShowPassword] = signal(false);
  /** The login being edited (no id: a new one) and its draft. */
  const [editing, setEditing] = signal<{ id: string | null; draft: Draft } | null>(null);
  const [showDraftPassword, setShowDraftPassword] = signal(false);
  const [problem, setProblem] = signal("");
  const [notice, setNotice] = signal("");
  const [confirming, setConfirming] = signal(false);
  /** The last login deleted, which Undo brings back. */
  const [deleted, setDeleted] = signal<SavedLogin | null>(null);
  const [now, setNow] = signal(Date.now());

  const phase = memo(() => phaseOf(status()));
  const searchField = textControl();
  actions = () => [findAction(searchField, "Find Password", { enabled: phase() === "unlocked" })];
  const shown = memo(() => listed(logins(), search()));
  const opened = (): LoginSummary | null => logins().find((l) => l.id === openId()) ?? null;

  const importing = importer(
    () => void load(),
    (err) => {
      if (!isLockedError(err)) return false;
      forget();
      void refresh();
      return true;
    },
  );

  /** The vault went locked under us: forget everything it showed. */
  const forget = () => {
    setLogins([]);
    setFull(null);
    setEditing(null);
    setShowPassword(false);
    setDeleted(null);
    setLoaded(false);
    importing.close();
  };
  const fail = (what: string, err: unknown) => {
    if (isLockedError(err)) {
      forget();
      void refresh();
      return;
    }
    setProblem(`${what}: ${(err as Error).message}`);
  };

  const load = async () => {
    try {
      const r = await request<SavedLoginsResult>(SERVICE, "list");
      setLogins(r.entries);
      setLoaded(true);
      if (openId() && !r.entries.some((l) => l.id === openId())) setOpenId(null);
    } catch (err) {
      fail("Couldn't read the logins", err);
    }
  };
  const refresh = async () => {
    try {
      const s = await request<VaultStatus>(SERVICE, "status");
      const was = phase();
      setStatus(s);
      if (phaseOf(s) === "unlocked" && (was !== "unlocked" || !loaded())) await load();
      if (phaseOf(s) !== "unlocked") forget();
    } catch (err) {
      setStatus(null);
      setProblem(`Couldn't reach the password vault: ${(err as Error).message}`);
    }
  };
  void refresh();
  const poll = setInterval(() => {
    setNow(Date.now());
    void refresh();
  }, POLL_MS);

  /** Ask for the passphrase in the system's prompt; the vault opens if it's right. */
  const [asking, setAsking] = signal(false);
  const unlock = async () => {
    if (asking()) return;
    setAsking(true);
    setProblem("");
    try {
      await request(SYSTEM, "ask_passphrase", { setup: phase() === "not_set_up" });
    } catch (err) {
      setProblem(`Couldn't ask for the passphrase: ${(err as Error).message}`);
    } finally {
      setAsking(false);
      await refresh();
    }
  };
  onCleanup(() => clearInterval(poll));

  const exporting = exporter(async (options) => {
    try {
      const r = await request<AskPassphraseResult>(SYSTEM, "ask_passphrase", { setup: false }, options);
      return r.unlocked;
    } finally {
      await refresh();
    }
  });

  /** Open login `id`, fetching its password and notes. */
  const open = async (id: string | null) => {
    setOpenId(id);
    setFull(null);
    setShowPassword(false);
    setProblem("");
    if (!id) return;
    try {
      const l = await request<SavedLogin>(SERVICE, "get", { id });
      if (openId() === id) setFull(l);
    } catch (err) {
      fail("Couldn't open it", err);
    }
  };

  const lock = async () => {
    try {
      await request(SERVICE, "lock");
    } finally {
      forget();
      void refresh();
    }
  };

  // Copy, and take a copied password off the clipboard again after a while.
  let clearTimer: ReturnType<typeof setTimeout> | undefined;
  const stopTimer = () => {
    if (clearTimer !== undefined) clearTimeout(clearTimer);
  };
  onCleanup(stopTimer);
  const copy = async (text: string, what: string, secret: boolean) => {
    try {
      // A secret is marked so: clipboard history never keeps it (nor anything Passwords copies).
      await setClipboard(secret ? { text, sensitive: true } : text);
      setNotice(secret ? `${what} copied; it's cleared from the clipboard in a minute.` : `${what} copied.`);
      stopTimer();
      if (secret) {
        clearTimer = setTimeout(() => {
          void clipboard()
            .then((c) => (c.text === text ? setClipboard("") : undefined))
            .catch(() => undefined);
          setNotice("");
        }, CLEAR_AFTER_MS);
      }
    } catch (err) {
      setProblem(`Couldn't copy it: ${(err as Error).message}`);
    }
  };

  // --- Editing ---------------------------------------------------------------------

  const startNew = () => {
    setProblem("");
    setShowDraftPassword(false);
    setEditing({ id: null, draft: emptyDraft() });
  };
  const startEdit = () => {
    const l = full();
    if (!l) return;
    setProblem("");
    setShowDraftPassword(false);
    setEditing({ id: l.id, draft: draftOf(l) });
  };
  const change = (f: (d: Draft) => Draft) => setEditing((e) => (e ? { ...e, draft: f(e.draft) } : e));
  const cancel = () => {
    setEditing(null);
    setProblem("");
  };
  const save = async () => {
    const e = editing();
    if (!e) return;
    const ready = putOf(e.draft, e.id);
    if ("problem" in ready) return setProblem(ready.problem);
    try {
      const r = await request<PutLoginResult>(SERVICE, "put", ready.params);
      setEditing(null);
      setProblem("");
      await load();
      await open(r.id);
    } catch (err) {
      fail("Couldn't save it", err);
    }
  };
  /** Delete the open login, opening the next, with Undo. */
  const remove = async () => {
    setConfirming(false);
    const l = full();
    if (!l) return;
    const list = shown();
    const i = list.findIndex((x) => x.id === l.id);
    const next = list[i + 1] ?? list[i - 1];
    try {
      await request(SERVICE, "delete", { id: l.id });
      setDeleted(l);
      await load();
      await open(next && next.id !== l.id ? next.id : null);
    } catch (err) {
      fail("Couldn't delete it", err);
    }
  };
  const undo = async () => {
    const l = deleted();
    if (!l) return;
    try {
      const r = await request<PutLoginResult>(SERVICE, "put", restoreOf(l));
      setDeleted(null);
      await load();
      await open(r.id);
    } catch (err) {
      fail("Couldn't bring it back", err);
    }
  };

  // --- Locked, or not set up ---------------------------------------------------------

  const closed = vstack(
    { grow: 1, align: "center", justify: "center", gap: 14, padding: 40, hidden: () => phase() === "unlocked" },
    icon({ name: () => (phase() === "not_set_up" ? "shield-check" : "lock"), size: 48, color: "$muted" }),
    label({
      text: () =>
        phase() === "loading" ? "Opening the password vault…" : phase() === "not_set_up" ? "Set up your password vault" : "Passwords are locked",
      size: 22,
      weight: "bold",
    }),
    label({
      text: () =>
        phase() === "not_set_up"
          ? "The vault keeps your website logins, locked with a passphrase only you know. Choose one to begin."
          : phase() === "locked"
            ? "Unlock the vault with your passphrase to see your logins."
            : "",
      color: "$muted",
      hidden: () => phase() === "loading",
    }),
    button({
      icon: () => (phase() === "not_set_up" ? "shield-check" : "lock-open"),
      label: () => (phase() === "not_set_up" ? "Choose a Passphrase…" : "Unlock…"),
      class: "primary",
      hidden: () => phase() === "loading",
      onClick: () => void unlock(),
    }),
    label({ text: problem, class: "err", hidden: () => problem() === "" }),
  );

  // --- The list ----------------------------------------------------------------------

  const row = (i: number) => {
    const l = () => shown()[i];
    return hstack(
      { gap: 10, align: "center", padding: [0, 12], hidden: () => l() === undefined },
      letterBadge(() => (l() ? badge(l()!) : ""), 34),
      vstack(
        { gap: 2, grow: 1 },
        label({ text: () => l()?.title ?? "", weight: "bold", truncate: true }),
        label({ text: () => (l() ? subtitle(l()!) : ""), size: 12, color: "$muted", truncate: true }),
      ),
    );
  };
  const emptiness = () => {
    if (!loaded()) return "";
    if (logins().length === 0) return "No passwords yet.";
    if (shown().length === 0) return "No passwords match.";
    return "";
  };
  const left = vstack(
    { grow: 1 },
    hstack(
      { gap: 8, padding: 10, align: "center" },
      label({ text: "Passwords", size: 20, weight: "bold", grow: 1 }),
      button({ icon: "lock", label: "Lock", onClick: () => void lock() }),
      button({ icon: "plus", label: "New", class: "primary", onClick: startNew }),
    ),
    hstack({ padding: [0, 10, 6, 10] }, textField({ search: true, placeholder: "Search", control: searchField, value: search, onChange: setSearch, grow: 1 })),
    listStatus({ loading: () => !loaded(), empty: emptiness }),
    virtualList(
      {
        count: () => shown().length,
        rowHeight: ROW,
        grow: 1,
        selectable: "single",
        selected: () => {
          const i = shown().findIndex((l) => l.id === openId());
          return i >= 0 ? [i] : [];
        },
        onSelectionChange: (rows) => {
          const l = shown()[rows[0]];
          if (l && l.id !== openId()) {
            cancel();
            void open(l.id);
          }
        },
      },
      row,
    ),
    hstack(
      { padding: 10, gap: 8, align: "center" },
      label({ text: () => countText(logins().length, "password", "passwords"), size: 12, color: "$muted", grow: 1 }),
      button({ icon: "download", label: "Import…", onClick: importing.open }),
      button({ icon: "upload", label: "Export…", hidden: () => logins().length === 0, onClick: exporting.open }),
    ),
  );

  // --- The detail ----------------------------------------------------------------------

  const field = (name: string, value: () => string, extra: UiNode[], props: { mono?: boolean } = {}) =>
    vstack(
      { gap: 4 },
      label({ text: name, size: 12, color: "$muted" }),
      hstack(
        { gap: 8, align: "center" },
        label({ text: value, grow: 1, truncate: true, ...(props.mono ? { class: "mono" } : {}) }),
        ...extra,
      ),
    );
  const detail = scroll(
    { grow: 1, hidden: () => editing() !== null || opened() === null },
    vstack(
      { gap: 18, padding: 24 },
      hstack(
        { gap: 16, align: "center" },
        letterBadge(() => (opened() ? badge(opened()!) : ""), 56),
        vstack(
          { gap: 4, grow: 1 },
          label({ text: () => opened()?.title ?? "", size: 24, weight: "bold", truncate: true }),
          label({ text: () => sitesText(opened()?.origins ?? []), color: "$muted", truncate: true }),
        ),
        button({ icon: "pencil", label: "Edit", onClick: startEdit }),
        button({ icon: "trash-2", label: "Delete", onClick: () => setConfirming(true) }),
      ),
      label({ text: problem, class: "err", hidden: () => problem() === "" || editing() !== null }),
      field("Username", () => full()?.username || "—", [
        button({ icon: "copy", label: "Copy", hidden: () => !full()?.username, onClick: () => void copy(full()!.username, "Username", false) }),
      ]),
      field(
        "Password",
        () => (full() ? (showPassword() ? full()!.password : hidden(full()!.password)) : ""),
        [
          button({
            icon: () => (showPassword() ? "eye-off" : "eye"),
            label: () => (showPassword() ? "Hide" : "Show"),
            onClick: () => setShowPassword((v) => !v),
          }),
          button({ icon: "copy", label: "Copy", onClick: () => full() && void copy(full()!.password, "Password", true) }),
        ],
        { mono: true },
      ),
      vstack(
        { gap: 4 },
        label({ text: "Websites", size: 12, color: "$muted" }),
        label({ text: "None", color: "$muted", hidden: () => (opened()?.origins.length ?? 0) > 0 }),
        each(
          () => opened()?.origins ?? [],
          (o) => o,
          (o) =>
            hstack(
              { gap: 8, align: "center" },
              icon({ name: "globe", size: 14, color: "$muted" }),
              label({ text: () => hostOf(o()), grow: 1 }),
              label({ text: () => (o().startsWith("http:") ? "not secure" : ""), size: 12, class: "err" }),
            ),
          { gap: 6 },
        ),
      ),
      vstack(
        { gap: 4, hidden: () => !full()?.notes },
        label({ text: "Notes", size: 12, color: "$muted" }),
        label({ text: () => full()?.notes ?? "" }),
      ),
      label({
        text: () => `Changed ${whenText(opened()?.modified, now())} · last filled in ${whenText(opened()?.last_used, now())}`,
        size: 12,
        color: "$muted",
      }),
    ),
  );

  // --- The form ----------------------------------------------------------------------

  const draft = () => editing()?.draft;
  const text = (key: "title" | "username", placeholder: string) =>
    textField({
      placeholder,
      value: () => draft()?.[key] ?? "",
      onChange: (v) => change((d) => ({ ...d, [key]: v })),
      onSubmit: () => void save(),
      grow: 1,
    });
  const form = scroll(
    { grow: 1, hidden: () => editing() === null },
    vstack(
      { gap: 14, padding: 24 },
      hstack(
        { gap: 8, align: "center" },
        label({ text: () => (editing()?.id ? "Edit password" : "New password"), size: 20, weight: "bold", grow: 1 }),
        button({ label: "Cancel", onClick: cancel }),
        button({ label: "Save", class: "primary", onClick: () => void save() }),
      ),
      label({ text: problem, class: "err", hidden: () => problem() === "" }),
      vstack({ gap: 6 }, label({ text: "Name", size: 12, color: "$muted" }), hstack({}, text("title", "Bluesky (the website, if left empty)"))),
      vstack(
        { gap: 6 },
        label({ text: "Websites, one per line", size: 12, color: "$muted" }),
        textArea({ value: () => draft()?.sites ?? "", onChange: (v) => change((d) => ({ ...d, sites: v })), placeholder: "bsky.app", h: 64 }),
      ),
      vstack({ gap: 6 }, label({ text: "Username", size: 12, color: "$muted" }), hstack({}, text("username", "Username or email"))),
      vstack(
        { gap: 6 },
        label({ text: "Password", size: 12, color: "$muted" }),
        hstack(
          { gap: 8, align: "center" },
          // A field's secret is fixed when it's made: one hides, one shows.
          ...[true, false].map((secret) =>
            textField({
              secret,
              hidden: () => showDraftPassword() === secret,
              value: () => draft()?.password ?? "",
              onChange: (v) => change((d) => ({ ...d, password: v })),
              onSubmit: () => void save(),
              grow: 1,
            }),
          ),
          button({
            icon: () => (showDraftPassword() ? "eye-off" : "eye"),
            label: () => (showDraftPassword() ? "Hide" : "Show"),
            onClick: () => setShowDraftPassword((v) => !v),
          }),
        ),
      ),
      vstack(
        { gap: 6 },
        label({ text: "Notes", size: 12, color: "$muted" }),
        textArea({ value: () => draft()?.notes ?? "", onChange: (v) => change((d) => ({ ...d, notes: v })), h: 90 }),
      ),
    ),
  );

  const nothing = vstack(
    { grow: 1, align: "center", justify: "center", hidden: () => editing() !== null || opened() !== null },
    label({ text: () => (logins().length === 0 ? "Add your first password with New, or bring yours from another password manager with Import…" : "Choose a password."), color: "$muted" }),
  );

  // Copied, or deleted with a way back.
  const bar = hstack(
    { gap: 10, align: "center", padding: [8, 14], class: "bar", hidden: () => notice() === "" && deleted() === null },
    label({ text: () => (deleted() ? `Deleted ${deleted()!.title}.` : notice()), grow: 1, truncate: true }),
    button({ icon: "undo-2", label: "Undo", hidden: () => deleted() === null, onClick: () => void undo() }),
    button({
      icon: "x",
      label: "Dismiss",
      onClick: () => {
        setDeleted(null);
        setNotice("");
      },
    }),
  );

  const confirm = dialog(
    { hidden: () => !confirming(), onCancel: () => setConfirming(false), gap: 14, padding: 20, w: 400 },
    label({ text: () => `Delete ${opened()?.title ?? "this password"}?`, size: 18, weight: "bold" }),
    label({ text: "Its username and password are removed from the vault. Undo brings it back until you close Passwords." }),
    hstack(
      { gap: 8, justify: "end" },
      button({ label: "Cancel", onClick: () => setConfirming(false) }),
      button({ label: "Delete", class: "danger", onClick: () => void remove() }),
    ),
  );

  const unlocked = vstack(
    { grow: 1, hidden: () => phase() !== "unlocked" },
    split({ ratio: 0.36, grow: 1 }, left, vstack({ grow: 1 }, detail, form, nothing)),
    bar,
  );

  return vstack({ grow: 1 }, closed, unlocked, confirm, importing.node, exporting.node);
});
