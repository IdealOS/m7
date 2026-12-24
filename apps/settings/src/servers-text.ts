// The Servers section's wording and checks: SSH servers the Editor opens
// files on, through remoted.

import type { RemoteServer } from "@idealos/sdk";

/** The form for a new server, as typed. */
export interface ServerForm {
  name: string;
  host: string;
  port: string;
  user: string;
}

export const EMPTY_FORM: ServerForm = { name: "", host: "", port: "", user: "" };

/** What's wrong with the form, or "" if it can be checked. */
export function formProblem(f: ServerForm): string {
  const host = f.host.trim();
  if (host === "") return "Type the server's name or address.";
  if (/\s/.test(host) || host.startsWith("-")) return "That isn't a server name or address.";
  if (f.user.trim() === "") return "Type the user to log in as.";
  if (/\s/.test(f.user.trim())) return "A user name has no spaces.";
  if (f.port.trim() !== "" && portOf(f.port) === undefined) return "A port is a number from 1 to 65535.";
  return "";
}

/** The port typed, if it is one; undefined for none or a bad one. */
export function portOf(text: string): number | undefined {
  const t = text.trim();
  if (!/^\d{1,5}$/.test(t)) return undefined;
  const n = Number(t);
  return n >= 1 && n <= 65535 ? n : undefined;
}

/** `josh@box.local`, with `:2222` when the port isn't 22. */
export function address(s: Pick<RemoteServer, "user" | "host" | "port">): string {
  return `${s.user}@${s.host}${s.port === 22 ? "" : `:${s.port}`}`;
}

/** The line to run on the server to see its host key's fingerprint, to
 * compare with the one shown. */
export const FINGERPRINT_HELP =
  "To check it, run ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub on the server (or ask whoever runs it). Add the server only if the two match.";

/** What a failed check or connection means, in words. */
export function problemText(code: string, message: string): string {
  switch (code) {
    case "unreachable":
      return `Couldn't reach the server: ${message}`;
    case "auth_failed":
      return "The server is the one you agreed to, but it doesn't accept this device's key yet. Sign in once with your password to add the key, or add the key above to ~/.ssh/authorized_keys on the server yourself.";
    case "host_key_changed":
      return "The server's host key (how it proves who it is) has changed since you added it. If you didn't expect that, someone may be pretending to be the server. Remove it and add it again only once you've checked.";
    default:
      return message;
  }
}

/** Whether a problem is one a password sign-in fixes: the server was the
 * right one, but didn't take the device's key. */
export function needsSignIn(code: string): boolean {
  return code === "auth_failed";
}

/** What a failed password sign-in means. */
export function signInProblem(code: string, message: string): string {
  if (code === "auth_failed") return "That password didn't work (or the server doesn't let this user sign in with one).";
  return problemText(code, message);
}

/** What signing in did. */
export function signedInText(keyAdded: boolean, addKey: boolean): string {
  if (keyAdded) return "Signed in, and this device's key was added: no password is needed from now on.";
  if (addKey) return "Signed in. The server already had this device's key.";
  return "Signed in for now. You'll need the password again next time.";
}

/** Under the password field: what happens with the password and the key. */
export const SIGN_IN_HELP =
  "The password is used for this one sign-in and isn't kept. Using this device's key adds it to ~/.ssh/authorized_keys on the server, as ssh-copy-id does.";

/** A request error's code and message, from whatever was thrown. */
export function codeOf(e: unknown): { code: string; message: string } {
  if (e && typeof e === "object") {
    const o = e as { code?: unknown; message?: unknown };
    return { code: typeof o.code === "string" ? o.code : "", message: typeof o.message === "string" ? o.message : String(e) };
  }
  return { code: "", message: String(e) };
}
