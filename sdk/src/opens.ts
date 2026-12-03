// Documents opened in this app: session's `open` (from Files, Mail, search or
// `osctl open`) shows a document in the app whose manifest lists its type in
// `opens`, and grants the app read access to it. The app needs `service:session`
// to hear of them.

import { stream } from "./bus.ts";
import type { RequestError } from "./bus.ts";
import type { OpenedDoc } from "./protocol.ts";

/**
 * Call `onOpen` with each document opened in this app, those opened before it
 * asked (the one it was started for) first. Returns a function that stops.
 * `onEnd` hears if session ends the stream (with why, if it failed).
 */
export function onOpen(onOpen: (doc: string, type: string) => void, onEnd?: (error?: RequestError) => void): () => void {
  return stream<OpenedDoc>("session", "opens", null, (part) => onOpen(part.doc, part.type), onEnd);
}
