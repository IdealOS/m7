// Remote files in the Editor, apart from the widgets so it can be tested: paths
// on a server, how a remote document's place and writing state read, and what
// remoted's errors mean to the user.

import type { RemoteEntry, RemoteServer, RemoteSource, RemoteState, RemoteStatus } from "@idealos/sdk";
import { byteText } from "../../../sdk/src/bytes.ts";
import { relativeDayText, timeText, whenText } from "../../../sdk/src/date.ts";

/** The folder above `path` (a full path on the server); `/` stays `/`. */
export function parentOf(path: string): string {
  const trimmed = path.replace(/\/+$/, "");
  const cut = trimmed.lastIndexOf("/");
  return cut <= 0 ? "/" : trimmed.slice(0, cut);
}

/** `name` inside folder `dir`. */
export function joinPath(dir: string, name: string): string {
  return dir.endsWith("/") ? `${dir}${name}` : `${dir}/${name}`;
}

/** A row of a server's folder tree: an entry and its full path, which names
 * the row (what stays open and chosen). */
export interface RemoteItem {
  path: string;
  entry: RemoteEntry;
}

/** A folder's entries as rows, each with its full path. */
export function itemsIn(dir: string, entries: readonly RemoteEntry[]): RemoteItem[] {
  return entries.map((entry) => ({ path: joinPath(dir, entry.name), entry }));
}

/** When an entry last changed (`mtime` in seconds), as a listing shows it:
 * the time for today, the date otherwise. */
export function modifiedText(mtime: number | undefined, now: number, locale?: string): string {
  if (!mtime || mtime <= 0) return "";
  const ms = mtime * 1000;
  if (new Date(ms).toDateString() === new Date(now).toDateString()) return `${relativeDayText(0, locale)} ${timeText(ms, locale)}`;
  return whenText(ms, now, locale);
}

/** A document's `remote` field, if it's a file from a server. */
export function sourceOf(data: Record<string, unknown> | undefined): RemoteSource | undefined {
  const r = data?.remote;
  if (!r || typeof r !== "object") return undefined;
  const s = r as Partial<RemoteSource>;
  return typeof s.server === "string" && typeof s.path === "string" ? (s as RemoteSource) : undefined;
}

/** Where a remote document's file is: `name: path`, or the server's id when
 * it's been removed. */
export function placeOf(source: RemoteSource, servers: readonly RemoteServer[]): string {
  const server = servers.find((s) => s.id === source.server);
  return `${server ? server.name : "A removed server"}: ${source.path}`;
}

const STATES: Record<RemoteState, string> = {
  saved: "Saved",
  unsaved: "Not saved yet",
  saving: "Saving…",
  offline: "Can't reach the server; trying again",
  conflict: "Changed on the server too",
};

/** How a remote document's writing state reads in its status line. */
export function stateText(s: RemoteStatus | null): string {
  if (!s) return "Connecting…";
  const said = STATES[s.state] ?? s.state;
  return s.error && s.state !== "saved" ? `${said} (${s.error})` : said;
}

/** A file's size, as a folder listing shows it. */
export function sizeText(bytes: number | undefined, locale?: string): string {
  if (bytes === undefined) return "";
  return byteText(bytes, { locale, base: 1024, bytes: "B", wholeKB: true, decimals: "one", to: "MB" });
}

/** What one of remoted's errors means, for someone opening a file. */
/** The address that opens Settings at its Servers section. */
export const SERVERS_SETTINGS = "settings:servers";

export function openProblem(code: string, message: string): string {
  switch (code) {
    case "unreachable":
      return `Couldn't reach the server: ${message}`;
    case "auth_failed":
      return "The server doesn't accept this device's key yet. In Manage Servers…, test the server and sign in once with its password to add the key.";
    case "host_key_changed":
      return "The server's host key has changed since it was added, so it wasn't trusted. Check with whoever runs it, then remove and add it again in Manage Servers….";
    case "not_text":
      return "That file isn't text, so the Editor can't open it.";
    case "too_big":
      return "That file is too big to open here (over 10 MB).";
    case "no_such_file":
      return "There's no such file or folder on the server.";
    case "no_such_server":
      return "That server has been removed. Add it again in Manage Servers….";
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
