// The Servers section: SSH servers the Editor opens files on (#959). It
// shows this device's key to put in a server's authorized_keys, the servers
// added, and a form that checks a new server's host key before adding it. A
// server that doesn't take the key yet can be signed in to once with its
// password, which adds the key there (#971).

import {
  button,
  dialog,
  each,
  effect,
  hstack,
  label,
  remote,
  setClipboard,
  signal,
  textField,
  toggle,
  untrack,
  vstack,
  type RemoteServer,
  type UiNode,
} from "@idealos/sdk";
import {
  address,
  codeOf,
  EMPTY_FORM,
  FINGERPRINT_HELP,
  formProblem,
  portOf,
  needsSignIn,
  problemText,
  SIGN_IN_HELP,
  signedInText,
  signInProblem,
  type ServerForm,
} from "./servers-text.ts";

/** What testing a server found. */
interface Tested {
  ok: boolean;
  text: string;
  /** The server didn't take the device's key: signing in with the password
   * would add it. */
  signIn: boolean;
}

/** A server checked and waiting for the user to agree to its host key. */
interface Checked {
  form: ServerForm;
  hostKey: string;
  fingerprint: string;
}

export function serversSection(shown: () => boolean): UiNode {
  const [key, setKey] = signal("");
  const [servers, setServers] = signal<RemoteServer[]>([]);
  const [message, setMessage] = signal("");
  const [adding, setAdding] = signal(false);
  const [form, setForm] = signal<ServerForm>(EMPTY_FORM);
  const [formMessage, setFormMessage] = signal("");
  const [checking, setChecking] = signal(false);
  const [checked, setChecked] = signal<Checked | null>(null);
  // What testing each server found, by id: whether a password sign-in
  // would fix it, too.
  const [tested, setTested] = signal<ReadonlyMap<string, Tested>>(new Map());
  // The server being signed in to with a password, and the dialog's fields.
  const [signingIn, setSigningIn] = signal<RemoteServer | null>(null);
  const [password, setPassword] = signal("");
  const [addKey, setAddKey] = signal(true);
  const [signInMessage, setSignInMessage] = signal("");
  const [signInBusy, setSignInBusy] = signal(false);

  const problem = (e: unknown) => {
    const { code, message } = codeOf(e);
    return problemText(code, message);
  };
  const load = async () => {
    setMessage("");
    try {
      setKey((await remote.key()).public_key);
      setServers(await remote.servers());
    } catch (e) {
      setMessage(`Couldn't reach the remote files service: ${codeOf(e).message}`);
    }
  };
  effect(() => {
    if (shown()) untrack(() => void load());
  });

  const edit = (field: keyof ServerForm) => (value: string) => {
    setForm({ ...untrack(form), [field]: value });
    setFormMessage("");
  };
  const check = async () => {
    const f = untrack(form);
    const wrong = formProblem(f);
    if (wrong) return setFormMessage(wrong);
    setChecking(true);
    setFormMessage("");
    try {
      const p = await remote.probe(f.host.trim(), portOf(f.port));
      setChecked({ form: f, hostKey: p.host_key, fingerprint: p.fingerprint });
    } catch (e) {
      setFormMessage(problem(e));
    }
    setChecking(false);
  };
  const setResult = (id: string, result: Tested) => setTested(new Map([...untrack(tested), [id, result]]));
  const test = async (s: RemoteServer): Promise<Tested> => {
    let result: Tested;
    try {
      const home = await remote.list(s.id);
      result = { ok: true, text: `Connected: home is ${home.path}`, signIn: false };
    } catch (e) {
      result = { ok: false, text: problem(e), signIn: needsSignIn(codeOf(e).code) };
    }
    setResult(s.id, result);
    return result;
  };
  const askPassword = (s: RemoteServer) => {
    setPassword("");
    setAddKey(true);
    setSignInMessage("");
    setSigningIn(s);
  };
  const closeSignIn = () => {
    setSigningIn(null);
    setPassword("");
  };
  const signIn = async () => {
    const s = untrack(signingIn);
    const pw = untrack(password);
    if (!s || signInBusy()) return;
    if (pw === "") return setSignInMessage("Type the password.");
    const wantKey = untrack(addKey);
    setSignInBusy(true);
    setSignInMessage("");
    try {
      const r = await remote.signIn(s.id, pw, wantKey);
      closeSignIn();
      setResult(s.id, { ok: true, text: signedInText(r.key_added, wantKey), signIn: false });
    } catch (e) {
      const { code, message } = codeOf(e);
      setPassword("");
      setSignInMessage(signInProblem(code, message));
    }
    setSignInBusy(false);
  };
  const add = async () => {
    const c = untrack(checked);
    if (!c) return;
    setChecked(null);
    try {
      const port = portOf(c.form.port);
      const s = await remote.add({
        name: c.form.name.trim() || undefined,
        host: c.form.host.trim(),
        port,
        user: c.form.user.trim(),
        host_key: c.hostKey,
      });
      setAdding(false);
      setForm(EMPTY_FORM);
      setServers(await remote.servers());
      // A server that doesn't take the key yet asks for the password at once.
      if ((await test(s)).signIn) askPassword(s);
    } catch (e) {
      setFormMessage(problem(e));
    }
  };
  const removeServer = async (s: RemoteServer) => {
    try {
      await remote.remove(s.id);
      setServers(await remote.servers());
    } catch (e) {
      setMessage(problem(e));
    }
  };

  const muted = (text: () => string) => label({ text, color: "$muted", size: 13, hidden: () => text() === "" });
  const row = (s: () => RemoteServer): UiNode => {
    const result = () => tested().get(s().id);
    return hstack(
      { gap: 12, align: "center" },
      vstack(
        { gap: 2, grow: 1 },
        label({ text: () => s().name, weight: "bold", truncate: true }),
        muted(() => address(s())),
        label({ text: () => s().fingerprint, color: "$muted", size: 12, truncate: true }),
        label({
          text: () => result()?.text ?? "",
          size: 13,
          color: () => (result()?.ok === false ? "$danger" : "$muted"),
          hidden: () => !result(),
        }),
      ),
      button({ label: "Sign In…", hidden: () => !result()?.signIn, onClick: () => askPassword(s()) }),
      button({ label: "Test", onClick: () => void test(s()) }),
      button({ label: "Remove", onClick: () => void removeServer(s()) }),
    );
  };
  const field = (placeholder: string, name: keyof ServerForm, w: number) =>
    textField({ placeholder, value: () => form()[name], onChange: edit(name), onSubmit: () => void check(), w });

  return vstack(
    { gap: 12, hidden: () => !shown() },
    label({ text: "Servers", size: 18, weight: "bold" }),
    label({
      text: "The Editor can open files on other computers over SSH. Each server lets this device in with its key: sign in once with the server's password to add it there, or add the key below to ~/.ssh/authorized_keys yourself.",
      color: "$muted",
      size: 13,
    }),
    muted(message),
    label({ text: "This device's key", weight: "bold", size: 14 }),
    hstack(
      { gap: 12, align: "center" },
      label({ text: key, size: 12, truncate: true, selectable: true, grow: 1 }),
      button({ label: "Copy", hidden: () => key() === "", onClick: () => void setClipboard(untrack(key)) }),
    ),
    label({ text: "Servers", weight: "bold", size: 14 }),
    muted(() => (servers().length === 0 ? "No servers yet." : "")),
    each(servers, (s) => s.id, row, { gap: 14 }),
    button({ label: "Add a server…", hidden: adding, onClick: () => setAdding(true) }),
    vstack(
      { gap: 8, hidden: () => !adding() },
      hstack({ gap: 8 }, field("Host or address", "host", 220), field("Port (22)", "port", 90)),
      hstack({ gap: 8 }, field("User", "user", 150), field("Name (optional)", "name", 160)),
      label({ text: formMessage, color: "$danger", size: 13, hidden: () => formMessage() === "" }),
      hstack(
        { gap: 8 },
        button({
          label: "Cancel",
          onClick: () => {
            setAdding(false);
            setForm(EMPTY_FORM);
            setFormMessage("");
          },
        }),
        button({ label: "Check", hidden: checking, onClick: () => void check() }),
        label({ text: "Checking…", color: "$muted", size: 13, hidden: () => !checking() }),
      ),
    ),
    dialog(
      { hidden: () => checked() === null, onCancel: () => setChecked(null), gap: 10, padding: 16, w: 460 },
      label({ text: () => `Is this ${checked()?.form.host.trim() ?? ""}?`, size: 16, weight: "bold" }),
      label({ text: "The server showed this host key fingerprint:", size: 13 }),
      label({ text: () => checked()?.fingerprint ?? "", size: 13, selectable: true }),
      label({ text: FINGERPRINT_HELP, color: "$muted", size: 13 }),
      hstack(
        { gap: 8 },
        button({ label: "Cancel", onClick: () => setChecked(null) }),
        button({ label: "Add server", onClick: () => void add() }),
      ),
    ),
    dialog(
      { hidden: () => signingIn() === null, onCancel: closeSignIn, gap: 10, padding: 16, w: 460 },
      label({ text: () => `Sign in to ${signingIn()?.name ?? ""}`, size: 16, weight: "bold" }),
      label({
        text: () => {
          const s = signingIn();
          return s ? `${address(s)} doesn't accept this device's key yet. Type the password for ${s.user} on the server.` : "";
        },
        size: 13,
      }),
      textField({
        placeholder: "Password",
        secret: true,
        value: password,
        onChange: (v) => {
          setPassword(v);
          setSignInMessage("");
        },
        onSubmit: () => void signIn(),
        w: 300,
      }),
      toggle({ label: "Use this device's key from now on", checked: addKey, onChange: setAddKey }),
      label({ text: SIGN_IN_HELP, color: "$muted", size: 13 }),
      label({ text: signInMessage, color: "$danger", size: 13, hidden: () => signInMessage() === "" }),
      hstack(
        { gap: 8, align: "center" },
        button({ label: "Cancel", onClick: closeSignIn }),
        button({ label: "Sign In", hidden: signInBusy, onClick: () => void signIn() }),
        label({ text: "Signing in…", color: "$muted", size: 13, hidden: () => !signInBusy() }),
      ),
    ),
  );
}
