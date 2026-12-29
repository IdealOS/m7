// The Network section's "Remote login" part: signing in to this device over SSH,
// through netd's `ssh_*` methods.

import {
  button,
  hstack,
  label,
  request,
  signal,
  toggle,
  vstack,
  type SshOnResult,
  type SshStatus,
  type UiNode,
} from "@idealos/sdk";
import { sshCommand, sshSummary } from "./format.ts";

const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));
const muted = (text: string | (() => string)) => label({ text, color: "$muted", size: 13 });

/**
 * Signing in to this device over SSH: on or off, and once it's turned on, the command
 * to run on another computer and the password, which netd makes and shows only then.
 * `address` is this computer's (none while it has no network).
 */
export function remoteLogin(address: () => string | null): UiNode {
  const [status, setStatus] = signal<SshStatus | null>(null);
  const [login, setLogin] = signal<SshOnResult | null>(null);
  const [busy, setBusy] = signal(false);
  const [message, setMessage] = signal("");
  const load = async () => setStatus(await request<SshStatus>("net", "ssh_status", null));
  const attempt = async (work: () => Promise<void>) => {
    if (busy()) return;
    setBusy(true);
    setMessage("");
    try {
      await work();
      await load();
    } catch (e) {
      setMessage(errorText(e));
    }
    setBusy(false);
  };
  void attempt(async () => {});
  const turn = (want: boolean) =>
    attempt(async () => {
      setLogin(want ? await request<SshOnResult>("net", "ssh_on", null) : null);
      if (!want) await request("net", "ssh_off", null);
    });
  const state = () => status()?.state ?? "unavailable";
  return vstack(
    { gap: 10, padding: [12, 0, 0, 0], hidden: () => state() === "unavailable" },
    label({ text: "Remote login", weight: "bold", size: 14 }),
    toggle({
      label: "Allow SSH",
      checked: () => state() === "on",
      onChange: (want) => void turn(want),
      hidden: () => state() === "always",
    }),
    muted(() => sshSummary(state())),
    vstack(
      { gap: 6, hidden: () => login() === null },
      muted("To sign in from another computer, run this there:"),
      label({ text: () => sshCommand(login()?.user ?? "root", address()), size: 13, debug: "sshCommand" }),
      muted("and give this password. Write it down: it isn't shown again."),
      label({ text: () => login()?.password ?? "", size: 15, weight: "bold", debug: "sshPassword" }),
    ),
    hstack(
      { hidden: () => state() !== "on" || login() !== null },
      button({ label: "Make a new password", onClick: () => void turn(true) }),
    ),
    label({ text: message, color: "$danger", size: 13, hidden: () => message() === "" }),
  );
}
