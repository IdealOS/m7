// The Chat section: the chat accounts signed in to here, signing in and out of them, and
// the Mac whose messages are shown in Chat.

import {
  button,
  CHAT_SERVICE_PREFIX,
  db,
  dialog,
  each,
  hstack,
  label,
  opens,
  request,
  signal,
  onCleanup,
  stream,
  textField,
  vstack,
  type ChatSignInEvent,
  type ChatStatus,
  type Doc,
  type UiNode,
} from "moxonkit";
import { accountLine, canAdd, EMPTY_SIGN_IN, fieldsFor, kindName, KINDS, listed, signInFailed, signInParams, unverified, type SignInForm, USUAL_SERVER } from "./chat-text.ts";
import { verifyDialog } from "./chat-verify.ts";
import { messagesPart } from "./computers-part.ts";
import { live } from "./live.ts";

/** How long until a chat service that isn't running is asked for again. */
const ASK_AGAIN = 5000;

const muted = (text: string | (() => string)) => label({ text, color: "$muted", size: 13 });
const problemLabel = (text: () => string) => label({ text, color: "$danger", size: 13, hidden: () => text() === "" });
const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));

export function chatSection(shown: () => boolean): UiNode {
  const docs = live({ type: "ChatAccount", limit: 100 });
  const accounts = () => listed(docs());
  // Each service that's running, by kind.
  const [services, setServices] = signal<Readonly<Record<string, ChatStatus>>>({});
  const stops = new Map<string, () => void>();
  let here = true;
  const follow = (kind: string): void => {
    const stop = stream<ChatStatus>(CHAT_SERVICE_PREFIX + kind, "watch", null, (s) => setServices({ ...services(), [kind]: s }), () => {
      if (!here) return;
      const { [kind]: _, ...rest } = services();
      if (kind in services()) setServices(rest);
      const again = setTimeout(() => follow(kind), ASK_AGAIN);
      stops.set(kind, () => clearTimeout(again));
    });
    stops.set(kind, stop);
  };
  onCleanup(() => {
    here = false;
    stops.forEach((stop) => stop());
  });
  Object.keys(KINDS).forEach(follow);
  const [problem, setProblem] = signal("");

  // The sign-in under way: to which service, what's typed, and the page to approve it on.
  const [adding, setAdding] = signal<string | null>(null);
  const [form, setForm] = signal<SignInForm>(EMPTY_SIGN_IN);
  const [needsPassword, setNeedsPassword] = signal(false);
  const [formProblem, setFormProblem] = signal("");
  const [busy, setBusy] = signal(false);
  const [approve, setApprove] = signal<{ url: string; code: string } | null>(null);
  let giveUp: (() => void) | null = null;
  const reset = () => {
    giveUp?.();
    giveUp = null;
    setBusy(false);
    setApprove(null);
    setFormProblem("");
  };
  const close = () => {
    reset();
    setAdding(null);
    setNeedsPassword(false);
    setForm(EMPTY_SIGN_IN);
  };
  const start = (kind: string, from?: Doc) => {
    close();
    const of = (v: unknown) => (typeof v === "string" ? v : "");
    setForm({ server: of(from?.data.server) || (USUAL_SERVER[kind] ?? ""), user: of(from?.data.user), password: "" });
    setAdding(kind);
  };
  const how = () => services()[adding() ?? ""]?.sign_in ?? "companion";
  const fields = () => fieldsFor(how(), needsPassword());
  const signIn = () => {
    const kind = adding();
    if (kind === null || busy()) return;
    const r = signInParams(form(), fields());
    if ("problem" in r) return setFormProblem(r.problem);
    reset();
    setBusy(true);
    giveUp = stream<ChatSignInEvent, ChatStatus>(
      CHAT_SERVICE_PREFIX + kind,
      "sign_in",
      r.params,
      (e) => setApprove(e.approve),
      (e) => {
        giveUp = null;
        if (!e) return close();
        setBusy(false);
        setApprove(null);
        const code = (e as { code?: string }).code ?? "";
        if (code === "needs_password") setNeedsPassword(true);
        setFormProblem(signInFailed(code, errorText(e)));
      },
    );
  };
  const signOut = (a: Doc) => {
    setProblem("");
    request(`${CHAT_SERVICE_PREFIX}${String(a.data.service)}`, "sign_out", { account: a.id }).catch((e) => setProblem(errorText(e)));
  };

  const field = (name: keyof SignInForm, placeholder: string) =>
    textField({
      placeholder,
      secret: name === "password",
      value: () => form()[name],
      onChange: (v) => {
        setForm({ ...form(), [name]: v });
        setFormProblem("");
      },
      onSubmit: signIn,
      hidden: () => !fields().includes(name),
      w: 300,
    });
  const verify = verifyDialog();
  const toVerify = (a: Doc) => !signedOut(a) && unverified(services()[String(a.data.service)], a.id);
  const signedOut = (a: Doc) => a.data.signedOut === true;
  return vstack(
    { gap: 10, hidden: () => !shown() },
    label({ text: "Chat", size: 18, weight: "bold" }),
    label({ text: "Accounts", weight: "bold", size: 14 }),
    vstack({ hidden: () => accounts().length > 0 }, muted("No chat accounts yet.")),
    each(
      accounts,
      (a) => a.id,
      (a) =>
        hstack(
          { gap: 10, align: "center", padding: [5, 0] },
          vstack({ gap: 2, grow: 1 }, label({ text: () => String(a().data.user), size: 14, truncate: true }), muted(() => accountLine(a(), Date.now())), vstack({ hidden: () => !toVerify(a()) }, muted("Not verified, so older encrypted messages may not be readable."))),
          button({ label: "Verify…", hidden: () => !toVerify(a()), onClick: () => verify.open(a()) }),
          button({ label: "Sign in again", class: "primary", hidden: () => !signedOut(a()) || !canAdd(services()[String(a().data.service)]), onClick: () => start(String(a().data.service), a()) }),
          button({ label: "Sign out", hidden: () => signedOut(a()), onClick: () => signOut(a()) }),
        ),
    ),
    each(
      () => Object.keys(KINDS).filter((k) => canAdd(services()[k])),
      (k) => k,
      (k) => hstack({}, button({ label: `Add ${kindName(k())} account…`, onClick: () => start(k()) })),
    ),
    problemLabel(problem),
    label({ text: "Your Mac's messages", weight: "bold", size: 14 }),
    messagesPart(),
    verify.node,
    dialog(
      { hidden: () => adding() === null, onCancel: close, gap: 12, padding: 20, w: 420 },
      label({ text: () => `Sign in to ${kindName(adding() ?? "")}`, size: 18, weight: "bold" }),
      vstack(
        { gap: 10, hidden: () => approve() !== null },
        field("server", "Server, such as matrix.org"),
        field("user", "User name"),
        field("password", "Password"),
      ),
      vstack(
        { gap: 10, hidden: () => approve() === null },
        label({ text: "Open the sign-in page here, or type its address in a browser on another computer. Sign in there, and check that it shows this code:" }),
        label({ text: () => approve()?.code ?? "", size: 24, weight: "bold", selectable: true }),
        label({ text: () => approve()?.url ?? "", size: 12, color: "$muted", selectable: true }),
        hstack({}, button({ label: "Open the sign-in page", class: "primary", onClick: () => void opens.openUrl(approve()?.url ?? "").catch((e) => setFormProblem(errorText(e))) })),
      ),
      problemLabel(formProblem),
      hstack(
        { gap: 8, align: "center", justify: "end" },
        vstack({ grow: 1, hidden: () => !busy() }, muted(() => (approve() ? "Waiting for you to approve it there…" : "Signing in…"))),
        button({ label: "Cancel", onClick: close }),
        button({ label: "Sign in", class: "primary", hidden: busy, onClick: signIn }),
      ),
    ),
  );
}
