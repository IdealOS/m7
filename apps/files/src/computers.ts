// Computers on the network: found with Bonjour while the window is open and
// shown as buttons. Choosing one asks for your account on it (and its password,
// unless importd kept one from before), then lists the folders it shares;
// choosing a folder opens it. importd keeps a password that worked, under the
// same name a share's address uses, so opening the folder needs no second ask.

import {
  button,
  each,
  hstack,
  label,
  onCleanup,
  request,
  signal,
  textField,
  vstack,
  type Computer,
  type ComputersResult,
  type RemoteShare,
  type SharesResult,
  type Source,
  type UiNode,
} from "@idealos/sdk";
import { reachOf, shareOn } from "./places.ts";

const IMPORT = "import";
/** How often to ask the network again (each look takes a second or two). */
const LOOK_EVERY_MS = 15_000;
/** Signing in to a computer that's slow to answer can take a while. */
const SLOW = { timeoutMs: 60_000 };

export interface ComputersProps {
  /** Open the share the user chose. */
  open: (source: Source) => void;
  /** Say something under the address bar (or clear it with ""). */
  say: (text: string) => void;
}

export function computersPanel(props: ComputersProps): UiNode {
  const [computers, setComputers] = signal<Computer[]>([]);
  const [picked, setPicked] = signal<Computer | null>(null);
  const [account, setAccount] = signal("");
  const [password, setPassword] = signal("");
  const [shares, setShares] = signal<RemoteShare[]>([]);
  const [asking, setAsking] = signal(false);

  // Only a change is set, so the buttons aren't rebuilt every time.
  const look = () =>
    request<ComputersResult>(IMPORT, "computers", null, SLOW).then(
      (r) => {
        if (JSON.stringify(r.computers) !== JSON.stringify(computers())) setComputers(r.computers);
      },
      () => {},
    );
  void look();
  const timer = setInterval(() => void look(), LOOK_EVERY_MS);
  onCleanup(() => clearInterval(timer));

  const pick = (c: Computer) => {
    setPicked(c);
    setShares([]);
    props.say("");
  };
  const cancel = () => {
    setPicked(null);
    setShares([]);
    setPassword("");
    props.say("");
  };

  const list = async () => {
    const c = picked();
    const user = account().trim();
    if (!c || asking()) return;
    if (!user) return props.say(`Type your account name on ${c.name}.`);
    setAsking(true);
    props.say(`Signing in to ${c.name}…`);
    try {
      const params = { ...reachOf(c), user, ...(password() ? { password: password() } : {}) };
      const r = await request<SharesResult>(IMPORT, "shares", params, SLOW);
      setPassword("");
      setShares(r.shares);
      props.say(r.shares.length === 0 ? `${c.name} shares no folders with ${user}.` : "");
    } catch (e) {
      const m = (e as Error).message;
      props.say(/^no password/.test(m) ? `Type the password for ${user} on ${c.name}.` : m);
    } finally {
      setAsking(false);
    }
  };

  const openShare = (s: RemoteShare) => {
    const c = picked();
    if (c) props.open(shareOn(c, account().trim(), s.name));
  };

  return vstack(
    { gap: 8, hidden: () => computers().length === 0 && picked() === null },
    hstack(
      { gap: 8, align: "center", hidden: () => computers().length === 0 },
      label({ text: "On the network", color: "$muted", size: 12 }),
      each(
        computers,
        (c) => c.name + c.host,
        (c) =>
          button({
            icon: "monitor",
            label: () => c().name,
            // The one being signed in to stands out.
            class: () => (picked()?.name === c().name && picked()?.host === c().host ? "primary" : ""),
            onClick: () => pick(c()),
          }),
        { gap: 8 },
      ),
    ),
    hstack(
      { gap: 8, align: "center", hidden: () => picked() === null },
      label({ text: "Sign in", color: "$muted", size: 12 }),
      textField({ placeholder: "Your account", value: account, onChange: setAccount, onSubmit: () => void list(), grow: 1 }),
      textField({ placeholder: "Password", secret: true, value: password, onChange: setPassword, onSubmit: () => void list(), grow: 1 }),
      button({ label: () => (asking() ? "Signing in…" : "Show shares"), class: "primary", onClick: () => void list() }),
      button({ label: "Cancel", onClick: cancel }),
    ),
    hstack(
      { gap: 8, align: "center", hidden: () => shares().length === 0 },
      label({ text: "Shares", color: "$muted", size: 12 }),
      each(
        shares,
        (s) => s.name,
        (s) => button({ icon: "folder", label: () => s().name, onClick: () => openShare(s()) }),
        { gap: 8 },
      ),
    ),
  );
}
