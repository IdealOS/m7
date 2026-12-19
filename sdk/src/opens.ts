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
 * fragment (`page=3&text=...` for a PDF). Resolves to that app's id. The app
 * needs `service:session`, and may open only a document it may read. */
export async function open(doc: string, at?: string): Promise<string> {
  const r = await request<OpenedIn>("session", "open", at ? { doc, at } : { doc });
  return r.app;
}

/** Show the web address `url` (`https:` or `http:`) in the app that opens
 * web pages, starting it if need be. Resolves to that app's id. The app needs
 * `service:session`. */
export async function openUrl(url: string): Promise<string> {
  const r = await request<OpenedIn>("session", "open_url", { url });
  return r.app;
}
