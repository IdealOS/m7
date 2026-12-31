// The Backup section's offsite part, in words: the recovery code shown at setup and
// typed back, the upload rates offered, and lines about the last backup and one in
// progress. The UI is in main.ts (backupSection).

import type { BackupPlace, OffsiteBackedUp, Progress, SyncStatus } from "moxonkit";
import { countText } from "../../../sdk/src/count.ts";

/** The recovery code's twelve words, from backupd's numbered display of them. */
export function codeWords(display: string): string[] {
  return display
    .toLowerCase()
    .split(/[^a-z]+/)
    .filter((w) => w !== "");
}

/**
 * Whether `typed` is the code `words`, as backupd reads a code: any case, any
 * separators or numbering, each word whole or its first four letters. Returns null
 * if it is, else what's wrong.
 */
export function typedBackProblem(typed: string, words: readonly string[]): string | null {
  const tokens = codeWords(typed);
  if (tokens.length !== words.length) {
    return `That's ${countText(tokens.length, "word", "words")}; the code has ${words.length}.`;
  }
  const wrong = tokens.findIndex((t, i) => !(t === words[i] || (t.length >= 4 && words[i].startsWith(t))));
  return wrong < 0 ? null : `Word ${wrong + 1} isn't right.`;
}

/** Upload rates offered, in bytes a second (0: no limit). */
export const LIMITS: readonly [number, string][] = [
  [250_000, "250 KB/s"],
  [500_000, "500 KB/s"],
  [1_000_000, "1 MB/s"],
  [2_000_000, "2 MB/s"],
  [5_000_000, "5 MB/s"],
  [10_000_000, "10 MB/s"],
  [0, "No limit"],
];

export function limitLabel(limit: number): string {
  return LIMITS.find(([n]) => n === limit)?.[1] ?? `${Math.round(limit / 1000)} KB/s`;
}

export function limitFrom(label: string): number | undefined {
  return LIMITS.find(([, l]) => l === label)?.[0];
}

/** How the backups in a place are, in a line; `when` formats a time. */
export function backupPlaceLine(p: BackupPlace, when: (ms: number) => string): string {
  const name = p.place === "drive" ? "USB drive" : "Backup server";
  if (p.good == null) return `${name}: none yet`;
  const tested = p.restored == null ? "" : ` · test restore worked ${when(p.restored)}`;
  return `${name}: ${when(p.good)}${tested}`;
}

/** The last offsite backup, in a line; `when` and `size` format a time and bytes. */
export function lastLine(last: OffsiteBackedUp, when: (ms: number) => string, size: (n: number) => string): string {
  const files = countText(last.blobs, "file", "files");
  const docs = countText(last.docs, "document", "documents");
  const mail = last.left_out_docs > 0 ? ` Mail and messages left out: ${last.left_out_docs} items, ${size(last.left_out_bytes)}.` : "";
  return `Last backup ${when(last.taken)}: ${docs} and ${files}, ${size(last.bytes_total)} in all; ${size(last.bytes_uploaded)} sent.${mail}`;
}

/** What can sync, each with a switch: a name and its document types. To-dos are the
 * Todo app's to-dos, projects and areas; notes are what the Editor edits; the
 * library is everything with a file, which the other devices download when it's opened;
 * a file sent here is imported once (backupd's incoming.rs). Feeds go with their articles,
 * which the other devices only read: feedd fetches what's subscribed to there. */
export const SYNC_KINDS = [
  { label: "Sync to-dos", types: ["Todo", "Project", "Area"] },
  { label: "Sync notes", types: ["TextDocument"] },
  { label: "Sync photos, videos, music and documents", types: ["Document", "Image", "Album", "Video", "Sound", "Track", "Playlist"] },
  { label: "Sync feeds", types: ["Feed", "FeedItem"] },
  { label: "Import files sent from my other computers", types: ["SentFile"] },
] as const;

/** Whether everything `kind` covers is syncing. */
export function kindSyncs(s: SyncStatus | null, kind: (typeof SYNC_KINDS)[number]): boolean {
  return (s?.on ?? false) && kind.types.every((t) => s?.types.includes(t));
}

/** What to ask backupd for to turn `kind` on or off, leaving the others as they
 * are: sync is on while anything syncs. Turning the last one off keeps its types,
 * so what's deleted meanwhile is still deleted elsewhere once it's back on. */
export function syncChange(s: SyncStatus | null, kind: (typeof SYNC_KINDS)[number], on: boolean): { on: boolean; types: string[] } {
  const mine: readonly string[] = kind.types;
  const others = (s?.on ? s.types : []).filter((t) => !mine.includes(t));
  const types = on ? [...others, ...mine] : others;
  return types.length > 0 ? { on: true, types } : { on: false, types: [...(s?.types ?? [])] };
}

/** Sync with the vault's other devices, in a line; `when` formats a time. */
export function syncLine(s: SyncStatus, when: (ms: number) => string): string {
  if (!s.on) return "Off.";
  if (s.busy) return "Syncing…";
  if (s.error) return `Sync failed: ${s.error}`;
  const last = s.last;
  if (!last) return "Not synced yet.";
  const parts = [`${last.sent} sent`, `${last.received} received`];
  if (last.skipped > 0) parts.push(`${last.skipped} couldn't be read`);
  return `Synced ${when(last.at)}: ${parts.join(", ")}.`;
}

/** An offsite backup in progress, in a line. */
export function progressLine(p: Progress, size: (n: number) => string): string {
  if (!p.total) return "Backing up offsite: looking for what changed…";
  const pct = Math.floor((100 * p.done) / p.total);
  return `Backing up offsite: ${pct}% (${size(p.done)} of ${size(p.total)})`;
}

/** What the recovery code is for, and whether it needs checking to reset passwords. */
export function recoveryCodeText(resetsPasswords: boolean): string {
  const what = "The twelve words shown when the backup server was set up get your backups back on a new device";
  return resetsPasswords
    ? `${what}, and reset a forgotten passphrase for your saved passwords.`
    : `${what}. Check them once, and they can also reset a forgotten passphrase for your saved passwords.`;
}
