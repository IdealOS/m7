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
      return "The server didn't accept this device's key. Add the key above to ~/.ssh/authorized_keys for that user on the server.";
    case "host_key_changed":
      return "The server's host key has changed since you added it. If you didn't expect that, someone may be pretending to be the server. Remove it and add it again only once you've checked.";
    default:
      return message;
  }
}

/** A request error's code and message, from whatever was thrown. */
export function codeOf(e: unknown): { code: string; message: string } {
  if (e && typeof e === "object") {
    const o = e as { code?: unknown; message?: unknown };
    return { code: typeof o.code === "string" ? o.code : "", message: typeof o.message === "string" ? o.message : String(e) };
  }
  return { code: "", message: String(e) };
}
