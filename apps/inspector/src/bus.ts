// What the Bus tab shows, apart from drawing it: rows made from the broker's
// tap_app parts, a request paired with its answer for the time between, which
// rows the peer filter and search keep, and how a row reads.

import type { InspectWindow, TapAppEvent } from "@idealos/sdk";
import { appOf } from "./logs.ts";
import { byteText } from "../../../sdk/src/bytes.ts";
import { countText } from "../../../sdk/src/count.ts";

/** Most rows the Inspector keeps while following; the oldest go first. */
export const MAX_ROWS = 2000;

/** The peer filter's choice that keeps every row. */
export const EVERY_PEER = "Every peer";

/** One tapped message, as the Bus tab lists it. */
export interface BusRow extends TapAppEvent {
  /** Its place in arrival order, from 0. */
  seq: number;
  /** When the Inspector got it. */
  at_ms: number;
  /** For an answer: how long after its request it came. */
  latency_ms?: number;
}

/** Why a window has no bus traffic to show, or "" when it has (an app's). */
export function noBusReason(w: InspectWindow | undefined): string {
  if (!w) return "No other windows are open.";
  if (appOf(w)) return "";
  if (w.owner) return "This app was run by hand, so the broker treats it as a tool; only apps' traffic can be followed.";
  return "This window is a system service's; only apps' traffic can be followed.";
}

/**
 * Requests waiting for their answer: the app's connection and request id, to
 * when it went out.
 */
export type Waiting = Map<string, number>;

/**
 * `e` as a row that came at `now`, noting in `waiting` a request that went out
 * and timing an answer against its request. A streamed request stays waiting
 * through its parts, each timed from the request, until its response.
 */
export function toRow(e: TapAppEvent, seq: number, now: number, waiting: Waiting): BusRow {
  const row: BusRow = { ...e, seq, at_ms: now };
  if (e.id === undefined || e.id === null) return row;
  const key = `${e.conn}:${e.id}`;
  if (e.dir === "out" && e.kind === "request") {
    waiting.set(key, now);
  } else if (e.dir === "out" && e.kind === "cancel") {
    waiting.delete(key);
  } else if (e.dir === "in" && (e.kind === "response" || e.kind === "stream")) {
    const sent = waiting.get(key);
    if (sent !== undefined) row.latency_ms = now - sent;
    if (e.kind === "response") waiting.delete(key);
  }
  return row;
}

/** `old`, then `incoming`, keeping the newest `MAX_ROWS`. */
export function append(old: BusRow[], incoming: BusRow[]): BusRow[] {
  const all = incoming.length === 0 ? old : old.concat(incoming);
  return all.length > MAX_ROWS ? all.slice(all.length - MAX_ROWS) : all;
}

/** The peers among `rows`, for the filter: every peer first, then by name. */
export function peers(rows: BusRow[]): string[] {
  return [EVERY_PEER, ...[...new Set(rows.map((r) => r.peer))].sort()];
}

/** Whether the peer filter and `search` (any case, over what and body) keep `r`. */
export function kept(r: BusRow, peer: string, search: string): boolean {
  if (peer !== EVERY_PEER && r.peer !== peer) return false;
  if (search === "") return true;
  const s = search.toLowerCase();
  return what(r).toLowerCase().includes(s) || (r.body ?? "").toLowerCase().includes(s);
}

/** Which way it went: → the app sent it, ← it came to the app. */
export function arrow(r: TapAppEvent): string {
  return r.dir === "out" ? "→" : "←";
}

/** What the message was, in a few words: `query #7`, `publish app.x.changed`. */
export function what(r: TapAppEvent): string {
  const id = r.id === undefined || r.id === null ? "" : ` #${r.id}`;
  switch (r.kind) {
    case "request":
      return `${r.method ?? "?"}${r.stream ? " (streamed)" : ""}${id}`;
    case "publish":
    case "subscribe":
    case "unsubscribe":
      return `${r.kind} ${r.topic ?? ""}`;
    default:
      return `${r.kind}${id}`;
  }
}

/** An answer's outcome: `ok`, its error code, or "" for anything else. */
export function outcome(r: TapAppEvent): string {
  if (r.ok === true) return "ok";
  if (r.ok === false) return r.error?.code ?? "error";
  return "";
}

/** A row's colour: errors stand out, and what the app sent is set apart. */
export function rowColor(r: TapAppEvent): string {
  if (r.ok === false) return "$danger";
  return r.dir === "out" ? "$accent" : "$text";
}

/** A size: `512 B`, `4.2 KB`, `1.3 MB`. */
export function size(bytes: number, locale?: string): string {
  return byteText(bytes, { locale, base: 1024, bytes: "B", decimals: "one", to: "MB" });
}

/** Milliseconds, or "" when there's no time. */
export function latency(ms: number | undefined): string {
  return ms === undefined ? "" : `${ms} ms`;
}

/**
 * All of a row the detail pane shows: what, with whom, its outcome, and its
 * body (indented when it's whole JSON).
 */
export function detail(r: BusRow): string {
  const head = [
    `${r.dir === "out" ? "Sent to" : "From"} ${r.peer}`,
    `connection ${r.conn}`,
    size(r.bytes),
    ...(r.fds ? [countText(r.fds, "descriptor", "descriptors")] : []),
    ...(r.latency_ms !== undefined ? [`${r.latency_ms} ms after its request`] : []),
  ].join(" · ");
  const lines = [head];
  if (r.error) lines.push(`${r.error.code}: ${r.error.message}`);
  if (r.redacted) lines.push("Traffic with the secrets service is shown without its body.");
  else if (r.body === undefined || r.body === null) lines.push("No body.");
  else if (r.truncated) lines.push(`Only its start; the whole is ${size(r.bytes)}:`, r.body);
  else lines.push(pretty(r.body));
  return lines.join("\n");
}

function pretty(json: string): string {
  try {
    return JSON.stringify(JSON.parse(json), null, 2);
  } catch {
    return json;
  }
}
