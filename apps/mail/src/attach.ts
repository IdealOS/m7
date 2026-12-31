// What the Attach dialog lists, apart from the widgets so it can be tested: the
// user's documents and pictures, and what's on USB drives and network shares.

import type { Doc, Entry, Login, RemoteShare, Source, UsbDrive } from "moxonkit";
import { fileType, iconOf, inside, modifiedText, driveName } from "../../files/src/places.ts";
import { pictureEnding, sizeText, type DraftFile } from "./mail.ts";

/** Where files are picked from. */
export type Place =
  | { kind: "documents" | "pictures"; key: string; name: string; icon: string }
  | { kind: "source"; key: string; name: string; icon: string; source: Source };

/** A computer the user is logged in to (in Files), and a share it offers. */
export interface OpenShare {
  computer: string;
  login: Login;
  port?: number;
  share: RemoteShare;
}

/** The places to pick from: the database's, the USB drives plugged in, then the shares. */
export function placesOf(drives: readonly UsbDrive[], shares: readonly OpenShare[]): Place[] {
  return [
    { kind: "documents", key: "documents", name: "Documents", icon: "file-text" },
    { kind: "pictures", key: "pictures", name: "Pictures", icon: "image" },
    ...drives.map((d): Place => ({ kind: "source", key: `usb:${d.serial}`, name: driveName(d), icon: "usb", source: { drive: { serial: d.serial } } })),
    ...shares.map(({ computer, login, port, share }): Place => ({
      kind: "source",
      key: `smb:${login.host}:${port ?? ""}:${login.user}:${share.name}`,
      name: `${share.name} on ${computer}`,
      icon: "folder",
      source: { share: { host: login.host, user: login.user, share: share.name, ...(port ? { port } : {}) } },
    })),
  ];
}

/** One row of the dialog: a folder to open, a file in the database, or one on a drive or share. */
export interface Pick {
  key: string;
  name: string;
  icon: string;
  /** What it is, for the row's second column. */
  kind: string;
  /** Its size and date, for people. */
  detail: string;
  size?: number;
  /** A small picture of it, by its blob. */
  thumb?: string;
  from: { folder: string } | { file: DraftFile } | { path: string };
}

const text = (v: unknown): string => (typeof v === "string" ? v.trim() : "");
const blobOf = (v: unknown): string => text((v as { $blob?: unknown } | null | undefined)?.$blob);

const WORD = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
const EXCEL = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
/** The endings of the files Sheets saves, by their types. */
const SHEET_ENDINGS: Record<string, string> = { "text/csv": "csv", "text/tab-separated-values": "tsv", [EXCEL]: "xlsx" };

/** The types of document with a file in them, for each place in the database. */
export const DOCUMENT_TYPES = ["Document", "WordFile", "SheetFile"] as const;

/** The fields the dialog reads. */
export const PICK_FIELDS = ["blob", "type", "title", "caption", "size", "source", "thumb", "thumbnail"];

/** `name` ending in `.end`, as a file's name: nothing in it that a file's can't have. */
function named(name: string, end: string): string {
  const clean = name.replace(/[\u0000-\u001f/\\]+/g, " ").trim();
  return clean.toLowerCase().endsWith(`.${end}`) ? clean : `${clean}.${end}`;
}

/** Document `d`'s file, as it'd be attached: by the name it had when it was imported, else
 * its title and its type's ending. Null if it has none. */
export function fileOf(d: Doc): DraftFile | null {
  const blob = blobOf(d.data.blob);
  if (!blob) return null;
  const was = text((d.data.source as { path?: unknown } | undefined)?.path).split("/").pop() ?? "";
  const size = typeof d.data.size === "number" ? { size: d.data.size } : {};
  const made = (type: string, end: string, name: string): DraftFile => ({ name: was || named(name, end), type, blob, ...size });
  const title = text(d.data.title) || "Untitled";
  switch (d.type) {
    case "Image": {
      const type = text(d.data.type) || "application/octet-stream";
      return made(type, pictureEnding(type), text(d.data.caption) || "Picture");
    }
    case "Document":
      return made("application/pdf", "pdf", title);
    case "WordFile":
      return made(WORD, "docx", title);
    case "SheetFile": {
      const type = text(d.data.type);
      return SHEET_ENDINGS[type] ? made(type, SHEET_ENDINGS[type], title) : null;
    }
    default:
      return null;
  }
}

/** The rows for documents `docs`, last changed first. */
export function docPicks(docs: readonly Doc[], now: number, locale?: string): Pick[] {
  return [...docs]
    .sort((a, b) => b.updated - a.updated)
    .flatMap((d) => {
      const file = fileOf(d);
      if (!file) return [];
      const entry: Entry = { name: file.name, kind: d.type === "Image" ? "image" : "other", size: file.size ?? 0 };
      const thumb = blobOf(d.data.thumb) || blobOf(d.data.thumbnail);
      return [{
        key: d.id,
        name: file.name,
        icon: d.type === "Image" ? "image" : d.type === "SheetFile" ? "table" : "file-text",
        kind: fileType(entry),
        detail: detailOf(file.size, d.updated, now, locale),
        ...(file.size === undefined ? {} : { size: file.size }),
        ...(thumb ? { thumb } : {}),
        from: { file },
      }];
    });
}

/** The rows for folder `path` of a drive or share. */
export function entryPicks(path: string, entries: readonly Entry[], now: number, locale?: string): Pick[] {
  return entries.map((e) => {
    const at = inside(path, e.name);
    const folder = e.kind === "folder";
    return {
      key: at,
      name: e.name,
      icon: iconOf(e),
      kind: fileType(e),
      detail: folder ? "" : detailOf(e.size, e.modified, now, locale),
      ...(folder ? {} : { size: e.size }),
      from: folder ? { folder: at } : { path: at },
    };
  });
}

function detailOf(size: number | undefined, when: number | null | undefined, now: number, locale?: string): string {
  return [size === undefined ? "" : sizeText(size, locale), modifiedText(when, now, locale)].filter(Boolean).join(" · ");
}

/** The rows of `picks` whose names have every word of `search`. */
export function matching(picks: readonly Pick[], search: string): Pick[] {
  const words = search.toLowerCase().split(/\s+/).filter(Boolean);
  return picks.filter((p) => words.every((w) => p.name.toLowerCase().includes(w)));
}
