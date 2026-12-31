// Documents opened in this app: session's `open` (from Files, Mail, search or
// `osctl open`) shows a document in the app whose manifest lists its type in
// `opens`, and grants the app read access to it. The app needs `service:session`
// to hear of them. Web addresses work the same way: `openUrl` shows one in the
// app whose manifest lists its scheme in `schemes` (the Web app), which hears
// of it through `onOpen`'s `onUrl`.

import { request, stream } from "./bus.ts";
import type { RequestError } from "./bus.ts";
import type { OpenedDoc, OpenedIn } from "./protocol.ts";

/**
 * Call `onOpen` with each document opened in this app (and where in it to go,
 * if the opener said), those opened before it
 * asked (the one it was started for) first, and `onUrl` with each web address
 * opened in it. Returns a function that stops. `onEnd` hears if session ends
 * the stream (with why, if it failed).
 */
export function onOpen(
  onOpen: (doc: string, type: string, at?: string) => void,
  onEnd?: (error?: RequestError) => void,
  onUrl?: (url: string) => void,
): () => void {
  return stream<OpenedDoc>(
    "session",
    "opens",
    null,
    (part) => {
      if (typeof part.url === "string") onUrl?.(part.url);
      else onOpen(part.doc, part.type, part.at ?? undefined);
    },
    onEnd,
  );
}

/** Show document `doc` in the app that opens its type, starting it if need
 * be, and at `at` in it if given: a place its app understands, such as a link's
 * fragment (`page=3&text=...` for a PDF). `app` picks which app, by id, when
 * more than one opens the type ("Open with"; see `appsOpening`). Resolves to
 * that app's id. The app needs `service:session`, and may open only a document
 * it may read. */
export async function open(doc: string, at?: string, app?: string): Promise<string> {
  const params: { doc: string; at?: string; app?: string } = { doc };
  if (at) params.at = at;
  if (app) params.app = app;
  const r = await request<OpenedIn>("session", "open", params);
  return r.app;
}

/** An installed app, as "Open with" lists it. */
export interface AppChoice {
  id: string;
  name: string;
}

/** The installed apps whose manifest lists `type` in `opens`, from their `App`
 * documents (the caller must be able to read those), by name: what "Open
 * with" offers for a document of that type. */
export function appsOpening(apps: readonly { data: Record<string, unknown> }[], type: string): AppChoice[] {
  const out: AppChoice[] = [];
  for (const a of apps) {
    const { id, name, opens } = a.data;
    if (typeof id !== "string" || !Array.isArray(opens) || !opens.includes(type)) continue;
    if (out.some((o) => o.id === id)) continue;
    out.push({ id, name: typeof name === "string" && name ? name : id });
  }
  return out.sort((x, y) => x.name.localeCompare(y.name) || x.id.localeCompare(y.id));
}

/** Show the web address `url` (`https:` or `http:`) in the app that opens
 * web pages, or start a message to a mail address (`mailto:`) in Mail, starting it if need be. Resolves to that app's id. The app needs
 * `service:session`. With `app`, it opens in that app (by id), which must list
 * such addresses in its manifest's `schemes`: Web Lite rather than Web, say. */
export async function openUrl(url: string, app?: string): Promise<string> {
  const r = await request<OpenedIn>("session", "open_url", app === undefined ? { url } : { url, app });
  return r.app;
}
