// The Files app's logic, apart from the widgets so it can be tested: sources
// written as text, paths inside them, and how entries and progress read.

import type { Computer, Entry, ImportStatus, Login, RemoteShare, Sort, Source, UsbDrive } from "moxonkit";
import { byteText } from "../../../sdk/src/bytes.ts";
import { countText } from "../../../sdk/src/count.ts";
import { relativeDayText, timeText, whenText } from "../../../sdk/src/date.ts";

/**
 * A source from what was typed: `smb://user@host[:port]/share` (as importd's
 * own names are written), `usb:1A2B-3C4D` (a USB drive by its serial number)
 * or `dir:/path` (a folder importd allows, on a development machine). Null when
 * it's none of them.
 */
export function parseSource(text: string): Source | null {
  const t = text.trim();
  if (t.startsWith("dir:")) return t.length > 4 ? { dir: { path: t.slice(4) } } : null;
  const usb = /^usb:([0-9a-f]{4}-[0-9a-f]{4})$/i.exec(t);
  if (usb) return { drive: { serial: usb[1].toUpperCase() } };
  const m = /^smb:\/\/([^@/]+)@(\[[^\]]+\]|[^:/]+)(?::(\d+))?\/([^/]+)\/?$/.exec(t);
  if (!m) return null;
  const [, user, host, port, share] = m;
  const source: Source = { share: { host: host.replace(/^\[|\]$/g, ""), share, user } };
  if (port) {
    const p = Number(port);
    if (!(p > 0 && p < 65536)) return null;
    source.share.port = p;
  }
  return source;
}

/** How computer `c` is reached: its IPv4 address (the device can't look up
 * `.local` names itself), or its name if it gave none, and its port if not
 * SMB's own. */
export function reachOf(c: Computer): { host: string; port?: number } {
  const host = c.address ?? c.host;
  return c.port && c.port !== 445 ? { host, port: c.port } : { host };
}

/** Share `share` on computer `c`, as `user`. */
export function shareOn(c: Computer, user: string, share: string): Source {
  return { share: { ...reachOf(c), share, user } };
}

/** A source written out the way `parseSource` reads it back. */
export function addressOf(source: Source): string {
  if ("drive" in source) return `usb:${source.drive.serial}`;
  if ("dir" in source) return `dir:${source.dir.path}`;
  const { user, host, port, share } = source.share;
  const h = host.includes(":") ? `[${host}]` : host;
  return `smb://${user}@${h}${port ? `:${port}` : ""}/${share}`;
}

/** The computer and user a share's password is kept for. */
export function loginOf(source: Source): { host: string; user: string } | null {
  return "share" in source ? { host: source.share.host, user: source.share.user } : null;
}

/** A USB drive, for people: its name (or "USB drive" if it has none) and size. */
export function driveName(d: UsbDrive): string {
  return `${d.label ?? "USB drive"} · ${size(d.bytes)}`;
}

/** What the top of `source` is called: a share on its computer, a drive by its
 * name (from `drives`, the ones plugged in), or a folder's path. */
export function topOf(source: Source, drives: readonly UsbDrive[]): string {
  if ("share" in source) return `${source.share.share} on ${source.share.host}`;
  if ("drive" in source) return drives.find((d) => d.serial === source.drive.serial)?.label ?? "USB drive";
  return source.dir.path;
}

/** Folder `name` inside `path` ("" is the top). */
export function inside(path: string, name: string): string {
  return path ? `${path}/${name}` : name;
}

/** The folder holding `path`. */
export function up(path: string): string {
  const i = path.lastIndexOf("/");
  return i < 0 ? "" : path.slice(0, i);
}

/** Where `path` is, for people: "Music › Enya", or the share's top. */
export function trail(path: string, top: string): string {
  return path ? [top, ...path.split("/")].join(" › ") : top;
}

export function size(bytes: number, locale?: string): string {
  return byteText(bytes, { locale, base: 1024, bytes: "B", decimals: "one", to: "GB" });
}

/** What files are, by their extension, for the Type column. */
const TYPES: Record<string, string> = {
  jpg: "JPEG image",
  jpeg: "JPEG image",
  png: "PNG image",
  gif: "GIF image",
  webp: "WebP image",
  heic: "HEIC image",
  tif: "TIFF image",
  tiff: "TIFF image",
  bmp: "BMP image",
  svg: "SVG image",
  mp3: "MP3 audio",
  m4a: "AAC audio",
  aac: "AAC audio",
  flac: "FLAC audio",
  wav: "WAV audio",
  ogg: "Ogg audio",
  opus: "Opus audio",
  mp4: "MPEG-4 video",
  m4v: "MPEG-4 video",
  mov: "QuickTime movie",
  mkv: "Matroska video",
  avi: "AVI video",
  pdf: "PDF document",
  txt: "Plain text",
  md: "Markdown text",
  rtf: "Rich text",
  doc: "Word document",
  docx: "Word document",
  docm: "Word document",
  xls: "Excel spreadsheet",
  xlsx: "Excel spreadsheet",
  xlsm: "Excel spreadsheet",
  ppt: "PowerPoint deck",
  pptx: "PowerPoint deck",
  pages: "Pages document",
  numbers: "Numbers spreadsheet",
  key: "Keynote deck",
  csv: "CSV table",
  tsv: "Table",
  json: "JSON data",
  html: "Web page",
  htm: "Web page",
  zip: "ZIP archive",
  gz: "Gzip archive",
  tar: "Tar archive",
  dmg: "Disk image",
  iso: "Disk image",
  epub: "EPUB book",
};

/** What each kind importd knows is called when its extension isn't in `TYPES`. */
const KIND_TYPES: Record<Entry["kind"], string> = {
  folder: "Folder",
  text: "Text",
  table: "Table",
  image: "Picture",
  audio: "Music",
  pdf: "PDF document",
  word: "Word document",
  excel: "Excel spreadsheet",
  video: "Video",
  other: "File",
};

/** A name's extension, lower case ("" if it has none). */
function extension(name: string): string {
  const i = name.lastIndexOf(".");
  return i > 0 ? name.slice(i + 1).toLowerCase() : "";
}

/** What an entry likely is, for people: "JPEG image", "Folder", "ZIP archive". */
export function fileType(e: Entry): string {
  if (e.kind === "folder") return "Folder";
  const ext = extension(e.name);
  return TYPES[ext] ?? (e.kind === "other" && ext ? `${ext.toUpperCase()} file` : KIND_TYPES[e.kind]);
}

/** The icon an entry is shown with (Lucide's names). */
export function iconOf(e: Entry): string {
  switch (e.kind) {
    case "folder":
      return "folder";
    case "text":
    case "word":
      return "file-text";
    case "table":
    case "excel":
      return "table";
    case "image":
      return "image";
    case "audio":
      return "music";
    case "pdf":
      return "file-text";
    case "video":
      return "film";
    default:
      return ["zip", "gz", "tar", "dmg", "iso"].includes(extension(e.name)) ? "file-archive" : "file";
  }
}

/** Whether importing the entry makes anything (a folder may hold things that do). A table
 * is only opened: one may be a file of passwords. */
export function importable(e: Entry): boolean {
  return e.kind !== "other" && e.kind !== "table";
}

/** Whether an entry can be opened from here: a PDF, Word, Excel or CSV file, which importd imports
 * (once: it goes by the contents) and session opens in the Reader, Writer or Sheets. */
export function openable(e: Entry): boolean {
  return e.kind === "pdf" || e.kind === "word" || e.kind === "excel" || e.kind === "table";
}

/** An entry's size for the Size column: "" for a folder. */
export function sizeText(e: Entry): string {
  return e.kind === "folder" ? "" : size(e.size);
}

/** When an entry last changed, for the Modified column: "Today 9:41 AM", "Nov 30", "Nov 30, 2024". */
export function modifiedText(ms: number | null | undefined, now: number, locale?: string): string {
  if (!ms || ms <= 0) return "";
  if (new Date(ms).toDateString() === new Date(now).toDateString()) return `${relativeDayText(0, locale)} ${timeText(ms, locale)}`;
  return whenText(ms, now, locale);
}

/**
 * A folder's entries in the order of column `sort`, folders always first. Equal
 * ones, and folders by a column they have nothing in (Type and Size), go by name.
 */
export function sortEntries<T>(items: readonly T[], entry: (item: T) => Entry, sort: Sort): T[] {
  const dir = sort.dir === "desc" ? -1 : 1;
  const byName = (a: Entry, b: Entry) => a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: "base" });
  const order = (a: Entry, b: Entry): number => {
    const folders = Number(b.kind === "folder") - Number(a.kind === "folder");
    if (folders !== 0) return folders;
    switch (sort.key) {
      case "type":
        return dir * fileType(a).localeCompare(fileType(b)) || byName(a, b);
      case "size":
        return (a.kind === "folder" ? 0 : dir * (a.size - b.size)) || byName(a, b);
      case "modified":
        return dir * ((a.modified ?? 0) - (b.modified ?? 0)) || byName(a, b);
      default:
        return dir * byName(a, b);
    }
  };
  return [...items].sort((a, b) => order(entry(a), entry(b)));
}

/** Names a computer in the sidebar, the same from one look at the network to the next. */
export function computerKey(c: Computer): string {
  return `${c.name}\0${c.host}`;
}

/** The login importd keeps for computer `c`, if any (the first, if there are several). */
export function loginFor(c: Computer, logins: readonly Login[]): Login | undefined {
  const { host } = reachOf(c);
  return logins.find((l) => l.host === host);
}

/** A computer typed in by address (one Bonjour didn't find): `nas.local`, `10.0.2.2:1445`. */
export function typedComputer(text: string): Computer | null {
  const m = /^(?:smb:\/\/)?(\[[^\]]+\]|[^\s:/@[\]]+)(?::(\d+))?\/?$/.exec(text.trim());
  if (!m) return null;
  const host = m[1]!.replace(/^\[|\]$/g, "");
  const port = m[2] ? Number(m[2]) : 445;
  if (!(port > 0 && port < 65536)) return null;
  return { name: host, host, port, address: host };
}

/** What a sidebar row is. */
export type Place =
  | { kind: "heading"; key: string; text: string }
  | { kind: "note"; key: string; text: string }
  | { kind: "drive"; key: string; drive: UsbDrive }
  | { kind: "computer"; key: string; computer: Computer; login?: Login }
  | { kind: "share"; key: string; computer: Computer; login: Login; share: RemoteShare };

/** What the sidebar knows about a computer's shares: listed, being listed, or why not. */
export type SharesState = readonly RemoteShare[] | "loading" | { failed: string };

/**
 * The sidebar's rows: USB drives plugged in, then each computer on the network
 * with, under it, the shares it offers the account logged in to it.
 */
export function sidebarRows(
  drives: readonly UsbDrive[],
  computers: readonly Computer[],
  logins: readonly Login[],
  shares: ReadonlyMap<string, SharesState>,
): Place[] {
  const rows: Place[] = [];
  if (drives.length > 0) {
    rows.push({ kind: "heading", key: "h:usb", text: "USB drives" });
    for (const d of drives) rows.push({ kind: "drive", key: `usb:${d.serial}`, drive: d });
  }
  rows.push({ kind: "heading", key: "h:net", text: "Network" });
  if (computers.length === 0) rows.push({ kind: "note", key: "n:none", text: "Looking for computers…" });
  for (const c of computers) {
    const key = computerKey(c);
    const login = loginFor(c, logins);
    rows.push({ kind: "computer", key, computer: c, ...(login ? { login } : {}) });
    if (!login) continue;
    const s = shares.get(key);
    if (s === "loading") rows.push({ kind: "note", key: `${key}\0loading`, text: "Listing shares…" });
    else if (s !== undefined && "failed" in s) rows.push({ kind: "note", key: `${key}\0failed`, text: "Couldn't list shares" });
    else for (const share of s ?? []) rows.push({ kind: "share", key: `${key}\0${share.name}`, computer: c, login, share });
  }
  return rows;
}

/** An import's progress in a line. */
export function progress(s: ImportStatus): string {
  if (s.total === 0 && !s.running) return "";
  const parts = [`${s.imported} imported`];
  if (s.skipped) parts.push(`${s.skipped} already here`);
  if (s.failed) parts.push(`${s.failed} failed`);
  if (s.ignored) parts.push(`${s.ignored} not imported`);
  const head = s.running ? `Importing ${s.done} of ${s.total}` : `Done: ${countText(s.total, "file", "files")}`;
  return `${head} · ${parts.join(", ")}`;
}

/** Most failures {@link failedText} tells of. */
const MAX_FAILURES = 3;

/** Why an import's files failed, once it's done: the last few, and how many more. */
export function failedText(s: ImportStatus): string {
  // A refresh (no source) reads pictures again: it doesn't import.
  const errors = s.errors ?? [];
  if (s.running || s.source === undefined || errors.length === 0) return "";
  const told = errors.slice(-MAX_FAILURES);
  const more = s.failed - told.length;
  return `Couldn't import ${told.join("; ")}${more > 0 ? `; and ${more} more` : ""}`;
}

/** Why `item` couldn't be opened: importd's reason starts with its path, which is said once. */
export function openFailed(item: { path: string; entry: Entry }, reason: string): string {
  const path = `${item.path}: `;
  return `${item.entry.name} couldn't be opened: ${reason.startsWith(path) ? reason.slice(path.length) : reason}`;
}

/** Most files one Copy takes. */
export const MAX_COPY = 20;

/**
 * The files Copy puts on the clipboard, as paths: the ticked ones that are
 * files (`entryOf` finds each, if it's listed), else the chosen row if it's a
 * file. Folders aren't copied. At most {@link MAX_COPY}.
 */
export function copyPaths(ticked: Iterable<string>, chosen: { path: string; entry: Entry } | undefined, entryOf: (path: string) => Entry | undefined): string[] {
  const t = [...ticked].filter((p) => entryOf(p)?.kind !== undefined && entryOf(p)?.kind !== "folder");
  const paths = t.length > 0 ? t : chosen && chosen.entry.kind !== "folder" ? [chosen.path] : [];
  return paths.slice(0, MAX_COPY);
}

/** What Copy says when it's done: `copied` files on the clipboard, and what failed. */
export function copiedText(copied: number, failed: readonly string[]): string {
  const done = copied > 0 ? `Copied ${countText(copied, "file", "files")}: paste ${copied === 1 ? "it" : "them"} into a message in Mail.` : "";
  return failed.length > 0 ? `${done}${done ? " " : ""}Couldn't copy ${failed.join("; ")}` : done;
}
