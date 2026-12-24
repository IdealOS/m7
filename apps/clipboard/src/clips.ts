// What the Clipboard app shows of clipboard history: the `Clip` documents the
// compositor keeps as things are copied (never a secret, such as a password
// copied in Passwords), read into items, grouped so the same thing copied twice
// shows once, and searched.

import type { ClipFile, Clipboard, Doc } from "@idealos/sdk";
import { countText } from "../../../sdk/src/count.ts";

/** One item of history, as the app shows it. */
export interface Clip {
  /** Every document holding this same item, newest first: copied again, it's kept again. */
  ids: string[];
  /** When it was last copied, in ms since the epoch. */
  copied: number;
  text: string;
  html?: string;
  image?: { blob: string; mime: string; width: number; height: number };
  /** Files (copied in Files), each by its blob. */
  files?: ClipFile[];
  /** The id of the app it was copied in, if known. */
  app?: string;
  /** The document it came from, if any. */
  doc?: string;
  /** Its text was cut short in history: copying it again gives only what was kept. */
  truncated: boolean;
}

const str = (v: unknown): string | undefined => (typeof v === "string" ? v : undefined);
const num = (v: unknown): number => (typeof v === "number" && Number.isFinite(v) ? v : 0);

/** A `Clip` document as an item, or null if it holds nothing to show. */
export function clipOf(d: Doc): Clip | null {
  const data = d.data;
  const text = str(data.text) ?? "";
  const html = str(data.html);
  const hash = str((data.image as { $blob?: unknown } | null | undefined)?.$blob);
  const image = hash ? { blob: hash, mime: str(data.mime) ?? "image/png", width: num(data.width), height: num(data.height) } : undefined;
  const files = Array.isArray(data.files)
    ? data.files.flatMap((f: unknown) => {
        const r = (typeof f === "object" && f !== null ? f : {}) as Record<string, unknown>;
        const blob = str((r.blob as { $blob?: unknown } | null | undefined)?.$blob);
        const name = str(r.name);
        return blob && name ? [{ name, mime: str(r.type) ?? "application/octet-stream", size: num(r.size), blob }] : [];
      })
    : [];
  if (text === "" && !html && !image && files.length === 0) return null;
  return {
    ids: [d.id],
    copied: d.created,
    text,
    ...(html ? { html } : {}),
    ...(image ? { image } : {}),
    ...(files.length > 0 ? { files } : {}),
    ...(str(data.app) ? { app: str(data.app) } : {}),
    ...(str(data.doc) ? { doc: str(data.doc) } : {}),
    truncated: data.truncated === true,
  };
}

/** What makes two items the same item. */
const sameness = (c: Clip) => JSON.stringify([c.text, c.html ?? null, c.image?.blob ?? null, (c.files ?? []).map((f) => f.blob)]);

/** The items of `docs`, newest first, each copied thing once (as last copied). */
export function history(docs: readonly Doc[]): Clip[] {
  const byKey = new Map<string, Clip>();
  const clips = docs
    .map(clipOf)
    .filter((c): c is Clip => c !== null)
    .sort((a, b) => b.copied - a.copied);
  const out: Clip[] = [];
  for (const c of clips) {
    const key = sameness(c);
    const seen = byKey.get(key);
    if (seen) {
      seen.ids.push(...c.ids);
    } else {
      byKey.set(key, c);
      out.push(c);
    }
  }
  return out;
}

/** The items whose text (or picture's description) has every word of `search`, ignoring case. */
export function matching(clips: readonly Clip[], search: string): Clip[] {
  const words = search.toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return [...clips];
  return clips.filter((c) => {
    const hay = `${c.text}\n${c.image ? "picture image" : ""}`.toLowerCase();
    return words.every((w) => hay.includes(w));
  });
}

/** The item's first line, cut to a row's length: or what it is, for a picture with no text. */
export function title(c: Clip): string {
  const line = c.text.split(/\r?\n/).find((l) => l.trim() !== "")?.trim() ?? "";
  if (line !== "") return line.length > 200 ? `${line.slice(0, 200)}…` : line;
  if (c.image) return pictureText(c);
  return "Styled text";
}

/** A picture's kind and size, as "Picture, 640 × 480". */
export function pictureText(c: Clip): string {
  const i = c.image;
  if (!i) return "";
  return i.width > 0 && i.height > 0 ? `Picture, ${i.width} × ${i.height}` : "Picture";
}

/** What the row says under the title: where it was copied and when, from `names` of apps by id. */
export function subtitle(c: Clip, names: ReadonlyMap<string, string>, ago: string, locale?: string): string {
  const where = c.app ? appName(c.app, names) : "";
  const n = c.files?.length ?? 0;
  const kind = n > 0 ? (n === 1 ? "File" : countText(n, "file", "files", locale)) : c.image && c.text.trim() !== "" ? "Picture" : c.html ? "Styled text" : "";
  return [where, kind, ago].filter(Boolean).join(" · ");
}

/** How many lines and characters the text has, as "3 lines, 120 characters". */
export function sizeText(c: Clip, locale?: string): string {
  if (c.text === "") return "";
  const chars = [...c.text].length;
  const lines = c.text.split(/\r?\n/).length;
  const size = countText(chars, "character", "characters", locale);
  return lines > 1 ? `${countText(lines, "line", "lines", locale)}, ${size}` : size;
}

/** The item as it goes back on the clipboard. */
export function clipboardOf(c: Clip): Clipboard {
  return {
    text: c.text,
    ...(c.html ? { html: c.html } : {}),
    ...(c.image ? { image: c.image } : {}),
    ...(c.files ? { files: c.files } : {}),
    ...(c.doc ? { doc: c.doc } : {}),
  };
}

/** Whether `c` is what's on the clipboard now, `now`. */
export function isCurrent(c: Clip, now: Clipboard | null): boolean {
  if (!now) return false;
  return c.text === now.text && (c.html ?? null) === (now.html ?? null) && (c.image?.blob ?? null) === (now.image?.blob ?? null);
}

/** App `id`'s name: from `names`, or else made from the id's last part ("org.idealos.reader" is "Reader"). */
export function appName(id: string, names: ReadonlyMap<string, string>): string {
  const known = names.get(id);
  if (known) return known;
  const last = id.split(".").pop() ?? id;
  return last === "" ? id : last[0]!.toUpperCase() + last.slice(1);
}

/** The app names by id, from the installed apps' `App` documents. */
export function appNames(apps: readonly Doc[]): Map<string, string> {
  const names = new Map<string, string>();
  for (const a of apps) {
    const id = str(a.data.id);
    const name = str(a.data.name);
    if (id && name) names.set(id, name);
  }
  return names;
}
