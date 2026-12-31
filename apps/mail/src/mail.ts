// What the Mail app works out apart from the UI, so it can be tested: threads and
// emails read from their documents, which mailbox a thread is in, unread counts,
// how senders and dates read, the drafts that replying and forwarding start, and
// the documents that change mail. The app needs only the database: maild syncs
// whether it's open or not, and tells Gmail what the app changes (see
// crates/protocol/src/mail.rs).

import type { Doc, PasteEvent, Progress, printing } from "moxonkit";
import { byteText } from "../../../sdk/src/bytes.ts";
import { countText } from "../../../sdk/src/count.ts";
import { dateTimeText, dayText, whenText } from "../../../sdk/src/date.ts";
import { inviteOf, type Invite } from "./invite.ts";

/** An email address, with the name shown for it. */
export interface Address {
  name?: string;
  address: string;
}

/** A `Thread` document, as the app uses it. */
export interface Thread {
  id: string;
  threadId: string;
  subject: string;
  snippet: string;
  from: Address[];
  date: number;
  count: number;
  unread: number;
  labels: string[];
  attachments: boolean;
}

/** Whether thread `t` has label `id`; it's "UNREAD" while any of its mail is. */
export const inLabels = (t: Thread, id: string): boolean => (id === "UNREAD" ? t.unread > 0 : t.labels.includes(id));

export interface Attachment {
  name: string;
  type: string;
  size: number;
}

/** An `Email` document, as the app uses it. */
export interface Email {
  id: string;
  threadId: string;
  from: Address;
  to: Address[];
  cc: Address[];
  date: number;
  subject: string;
  text: string;
  labels: string[];
  read: boolean;
  truncated: boolean;
  attachments: Attachment[];
  /** Made here and not yet sent. */
  outbox: boolean;
  /** Why Gmail wouldn't send it. */
  sendError: string;
  /** The user asked to see the pictures its HTML loads from the web. */
  showWebImages: boolean;
  /** What kind of mail the language model said it is, when asked: "" if not. */
  category: string;
  /** Those pictures, once maild has fetched them: blob hashes by URL. */
  webImages: Record<string, string>;
  /** The meeting invite in it, if it has one. */
  invite: Invite | null;
}

const str = (v: unknown): string => (typeof v === "string" ? v : "");
/** Text on one line: runs of whitespace, line breaks included, as one space. */
export const oneLine = (s: string): string => s.replace(/\s+/g, " ").trim();
const num = (v: unknown): number => (typeof v === "number" && Number.isFinite(v) ? v : 0);
const strings = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : []);

function addressOf(v: unknown): Address | null {
  if (typeof v !== "object" || v === null) return null;
  const a = v as Record<string, unknown>;
  const address = str(a.address);
  if (!address) return null;
  const name = str(a.name);
  return name ? { name, address } : { address };
}

const addresses = (v: unknown): Address[] => (Array.isArray(v) ? v.map(addressOf).filter((a): a is Address => a !== null) : []);

export function threadOf(doc: Doc): Thread {
  const d = doc.data;
  return {
    id: doc.id,
    threadId: str(d.threadId),
    subject: str(d.subject),
    snippet: oneLine(str(d.snippet)),
    from: addresses(d.from),
    date: num(d.date),
    count: num(d.count),
    unread: num(d.unread),
    labels: strings(d.labels),
    attachments: d.attachments === true,
  };
}

export function emailOf(doc: Doc): Email {
  const d = doc.data;
  const attachments = Array.isArray(d.attachments)
    ? d.attachments.map((a) => {
        const r = (typeof a === "object" && a !== null ? a : {}) as Record<string, unknown>;
        return { name: str(r.name), type: str(r.type), size: num(r.size) };
      })
    : [];
  return {
    id: doc.id,
    threadId: str(d.threadId),
    from: addressOf(d.from) ?? { address: "" },
    to: addresses(d.to),
    cc: addresses(d.cc),
    date: num(d.date),
    subject: str(d.subject),
    text: str(d.text),
    labels: strings(d.labels),
    read: d.read !== false,
    truncated: d.truncated === true,
    attachments,
    outbox: d.outbox === true,
    sendError: str(d.sendError),
    showWebImages: d.showWebImages === true,
    category: str(d.category),
    webImages: htmlImages(d.webImages),
    invite: inviteOf(d.invite),
  };
}

/** An email's labels with `add` added and `remove` removed, and the fields of
 * its document that change with them: what the app writes to change mail,
 * marked pending so maild tells Gmail. Null if nothing would change. */
export function relabeled(labels: readonly string[], add: readonly string[], remove: readonly string[]): Record<string, unknown> | null {
  const next = labels.filter((l) => !remove.includes(l));
  for (const l of add) if (!next.includes(l)) next.push(l);
  const same = next.length === labels.length && next.every((l) => labels.includes(l));
  return same ? null : { labels: next, read: !next.includes("UNREAD"), pending: true };
}

/** How much mail is stored here and how far back, from the account's document:
 * "2,000 emails · 184 MB · back to 29 Oct 2026, getting older mail…" ("" before
 * the first sync). */
export function storageText(account: Doc | undefined): string {
  const st = account?.data.stored as { emails?: unknown; bytes?: unknown } | undefined;
  if (!st) return "";
  const parts = [countText(num(st.emails), "email", "emails"), sizeText(num(st.bytes))];
  const b = (account!.data.backfill ?? {}) as Record<string, unknown>;
  const before = num(b.before);
  if (before) {
    const day = dayText(before);
    parts.push(b.done === true || b.off === true ? `back to ${day}` : `back to ${day}, getting older mail…`);
  }
  return parts.join(" · ");
}

/** What the status line says, from the account's document (none: no account)
 * and how far a sync has got, which maild tells as it goes (`mail.watch`). */
export function statusText(account: Doc | undefined, now: number, progress?: Progress | null): string {
  if (!account || account.data.signedOut === true) return "Not signed in. Sign in to Gmail in Settings, Mail.";
  const p = progress;
  if (account.data.syncing === true) return p && p.total ? `Syncing ${p.done} of ${p.total}…` : "Syncing…";
  if (str(account.data.error)) return `Couldn't sync: ${str(account.data.error)}`;
  const last = num(account.data.lastSync);
  return last ? `Up to date · last change ${dateText(last, now)}` : "Up to date";
}

/** A place mail is shown from: one of Gmail's own, or a label of the user's. */
/** What to say when Gmail refused a change since `since` (ms since the epoch):
 * maild has put the thread back as it was. "" if it hasn't. */
export function refusedText(account: Doc | undefined, since: number): string {
  const r = account?.data.refused as { at?: unknown; subject?: unknown; why?: unknown } | undefined;
  if (!r || num(r.at) <= since) return "";
  return `Gmail refused the change to “${str(r.subject) || "(no subject)"}”, so it was put back: ${str(r.why)}`;
}

/** What to show when one of the window's live queries ended with an error (its
 * list would otherwise just stay empty); "" when none did. */
export function loadProblem(errors: readonly (Error | undefined)[]): string {
  const e = errors.find((x) => x !== undefined);
  return e ? `Couldn’t load mail: ${e.message}` : "";
}

export interface Mailbox {
  key: string;
  name: string;
  icon: string;
  /** The Gmail label a thread needs to be here; none for All Mail. */
  label?: string;
  /** Its count of unread threads is shown. */
  counted: boolean;
  /** A saved search: what it finds, in all mail but spam and trash. */
  query?: string;
}

export const MAILBOXES: Mailbox[] = [
  { key: "INBOX", name: "Inbox", icon: "inbox", label: "INBOX", counted: true },
  { key: "STARRED", name: "Starred", icon: "star", label: "STARRED", counted: false },
  { key: "SENT", name: "Sent", icon: "send", label: "SENT", counted: false },
  { key: "ALL", name: "All Mail", icon: "mails", counted: false },
  { key: "SPAM", name: "Spam", icon: "shield-alert", label: "SPAM", counted: true },
  { key: "TRASH", name: "Trash", icon: "trash-2", label: "TRASH", counted: false },
];

/** The user's labels, by name, as mailboxes. */
export function labelBoxes(labels: Doc[]): Mailbox[] {
  return labels
    .filter((l) => l.data.kind === "user" && str(l.data.gmailId) && str(l.data.name))
    .map((l) => ({ key: str(l.data.gmailId), name: str(l.data.name), icon: "tag", label: str(l.data.gmailId), counted: true }))
    .sort((a, b) => a.name.localeCompare(b.name));
}

/** The user's labels whose names have every word of `search` in them (any
 * case), in name order: what the label picker lists. */
export function matchingLabels(labels: readonly Mailbox[], search: string): Mailbox[] {
  const ws = words(search);
  return labels.filter((l) => ws.every((w) => l.name.toLowerCase().includes(w)));
}

/** The label change that toggles label `id` on thread `t` ("Label as"), and
 * the one that moves it there ("Move to": the label on, out of the Inbox). */
export function toggleLabel(t: Thread, id: string): { add: string[]; remove: string[] } {
  return t.labels.includes(id) ? { add: [], remove: [id] } : { add: [id], remove: [] };
}
export const moveToLabel = (id: string): { add: string[]; remove: string[] } => ({ add: [id], remove: ["INBOX"] });

/** Whether thread `t` shows in mailbox `m`. Spam and trash show only in their own. */
export function inMailbox(t: Thread, m: Mailbox): boolean {
  const binned = t.labels.includes("TRASH") || t.labels.includes("SPAM");
  if (m.label === "TRASH" || m.label === "SPAM") return t.labels.includes(m.label);
  if (binned) return false;
  return m.label === undefined || t.labels.includes(m.label);
}

/** The mailbox to show thread `t` in, for an email opened in Mail from
 * elsewhere: `current` if it's there, or else the first of `boxes` it's in
 * (the Inbox, Sent, All Mail, Spam, Trash). */
export function boxFor(t: Thread, current: Mailbox, boxes: readonly Mailbox[]): Mailbox {
  // A saved search may not find it.
  return current.query === undefined && inMailbox(t, current) ? current : (boxes.find((b) => inMailbox(t, b)) ?? current);
}

/** How many threads each of `boxes` has with unread mail, by its key,
 * counted in one pass over the threads. */
export function unreadCounts(threads: readonly Thread[], boxes: readonly Mailbox[]): ReadonlyMap<string, number> {
  const labels = new Map<string, number>();
  const more = (key: string) => labels.set(key, (labels.get(key) ?? 0) + 1);
  let all = 0;
  for (const t of threads) {
    if (t.unread === 0) continue;
    if (t.labels.includes("TRASH") || t.labels.includes("SPAM")) {
      // These show only in their own.
      for (const l of ["TRASH", "SPAM"]) if (t.labels.includes(l)) more(l);
      continue;
    }
    all++;
    for (const l of t.labels) more(l);
  }
  return new Map(boxes.map((b) => [b.key, b.label === undefined ? all : (labels.get(b.label) ?? 0)]));
}

/** `threadOf`, the same thread each time for the same document: a live query
 * keeps the documents that didn't change, and thousands needn't be read again. */
export function threadReader(): (doc: Doc) => Thread {
  const read = new WeakMap<Doc, Thread>();
  return (doc) => {
    let t = read.get(doc);
    if (!t) read.set(doc, (t = threadOf(doc)));
    return t;
  };
}

/** What an email's HTML goes with, to fetch it again only when it may have
 * changed: reading, labelling or starring an email leaves it as it was. */
export const htmlKey = (e: Email): string => JSON.stringify([e.id, e.outbox, e.truncated, e.text]);

/** The words of a search, lowercased. */
export const words = (search: string): string[] => search.toLowerCase().split(/\s+/).filter(Boolean);

/** Whether every word is in the thread's subject, snippet or senders. */
export function matches(t: Thread, ws: readonly string[]): boolean {
  if (ws.length === 0) return true;
  const hay = [t.subject, t.snippet, ...t.from.flatMap((a) => [a.name ?? "", a.address])].join(" ").toLowerCase();
  return ws.every((w) => hay.includes(w));
}

/** A person's short name: their first name, or the address before the @. */
export function shortName(a: Address): string {
  const name = (a.name ?? "").trim();
  if (name) return name.split(/\s+/)[0];
  return a.address.split("@")[0];
}

/** Who wrote in a thread, for its row: one sender in full ("The Corner
 * Bookshop"), several by first name ("Rosa, me"). */
export function who(t: Thread, me: string): string {
  const mine = (a: Address) => a.address.toLowerCase() === me.toLowerCase();
  if (t.from.length === 1) return mine(t.from[0]) ? "me" : t.from[0].name?.trim() || t.from[0].address;
  const names = t.from.map((a) => (mine(a) ? "me" : shortName(a)));
  if (names.length === 0) return "(nobody)";
  return names.length <= 3 ? names.join(", ") : `${names[0]} … ${names.slice(-2).join(", ")}`;
}

/** A date in a list: the time if it's today, the day and month this year, the year too before. */
export function dateText(ms: number, now: number, locale?: string): string {
  return whenText(ms, now, locale);
}

/** A date in full: "Mon, 30 Nov 2026, 09:12". */
export function fullDate(ms: number, locale?: string): string {
  return dateTimeText(ms, locale);
}

/** A size in bytes, briefly: "2.4 MB". */
export function sizeText(bytes: number, locale?: string): string {
  return byteText(bytes, { locale, base: 1024, bytes: "B", decimals: "one", wholeKB: true, to: "MB" });
}

/** An address as typed in a "To" field: `Rosa Mendes <rosa@example.com>`. */
export function formatAddress(a: Address): string {
  return a.name ? `${a.name} <${a.address}>` : a.address;
}

const ADDRESS = /^[^\s@<>,"]+@[^\s@<>,"]+\.[^\s@<>,"]+$/;

/** Addresses typed into a field, separated by commas or semicolons; what
 * didn't read as one is in `bad`. */
export function parseAddresses(text: string): { ok: Address[]; bad: string[] } {
  const items: string[] = [];
  let item = "";
  let quoted = false;
  let angle = false;
  for (const c of text) {
    if (c === '"' && !angle) quoted = !quoted;
    else if (c === "<" && !quoted) angle = true;
    else if (c === ">" && !quoted) angle = false;
    if ((c === "," || c === ";") && !quoted && !angle) {
      items.push(item);
      item = "";
    } else item += c;
  }
  items.push(item);
  const ok: Address[] = [];
  const bad: string[] = [];
  for (const raw of items.map((i) => i.trim()).filter(Boolean)) {
    const m = /^(.*)<([^<>]*)>$/.exec(raw);
    const address = (m ? m[2] : raw).trim();
    const name = m ? m[1].trim().replace(/^"(.*)"$/, "$1").trim() : "";
    if (ADDRESS.test(address)) ok.push(name ? { name, address } : { address });
    else bad.push(raw);
  }
  return { ok, bad };
}

/** A message being written. */
export interface Draft {
  title: string;
  to: string;
  cc: string;
  subject: string;
  text: string;
  /** The email it answers, so it goes in that thread. */
  replyTo?: string;
  /** That email's thread. */
  threadId?: string;
  /** Files sent with it: picked with Attach, or pasted in. */
  attachments?: DraftFile[];
}

/** A file sent with a draft, by the blob db holds it in. */
export interface DraftFile {
  name: string;
  type: string;
  /** The blob's hash. */
  blob: string;
  /** Its bytes, if known (maild finds out when it sends). */
  size?: number;
}

/** Most files sent with one message (as maild takes). */
export const MAX_DRAFT_FILES = 20;

/** Most bytes of files sent with one message (as maild takes: Gmail's limit). */
export const MAX_DRAFT_BYTES = 25_000_000;

/** What's wrong with sending `files` together, or "": too many, or too big. A size that
 * isn't known counts as nothing. */
export function tooMuch(files: readonly { size?: number }[]): string {
  if (files.length > MAX_DRAFT_FILES) return `A message can carry ${MAX_DRAFT_FILES} files, and this is ${files.length}.`;
  const bytes = files.reduce((n, f) => n + (f.size ?? 0), 0);
  return bytes <= MAX_DRAFT_BYTES ? "" : "That's too much to send. Gmail takes at most 25 MB with a message.";
}

/** File name endings for the picture types the clipboard holds. */
const PICTURE_ENDINGS: Record<string, string> = { "image/png": "png", "image/jpeg": "jpg", "image/gif": "gif", "image/webp": "webp", "image/heic": "heic" };

/** `name`, or with " 2", " 3", … before its ending if `taken` has it already. */
export function freeName(name: string, taken: readonly string[]): string {
  if (!taken.includes(name)) return name;
  const dot = name.lastIndexOf(".");
  const [stem, end] = dot > 0 ? [name.slice(0, dot), name.slice(dot)] : [name, ""];
  for (let n = 2; ; n++) if (!taken.includes(`${stem} ${n}${end}`)) return `${stem} ${n}${end}`;
}

/** Draft files `have` and those `added`, each with a name of its own. */
export function withFiles(have: readonly DraftFile[], added: readonly DraftFile[]): DraftFile[] {
  const all = [...have];
  for (const f of added) all.push({ ...f, name: freeName(f.name, all.map((h) => h.name)) });
  return all;
}

/** A name ending for a picture of type `mime`. */
export const pictureEnding = (mime: string): string => PICTURE_ENDINGS[mime] ?? "img";

/** The files a paste adds to draft files `have`: its picture, if it has one,
 * named for its type ("Picture.jpg"), and its files (copied in Files), by
 * their names. Only as many as there's room for. */
export function pastedFiles(e: PasteEvent, have: readonly DraftFile[]): DraftFile[] {
  const pasted: DraftFile[] = (e.files ?? []).map((f) => ({ name: f.name, type: f.mime, blob: f.blob, size: f.size }));
  if (e.image) pasted.unshift({ name: `Picture.${pictureEnding(e.image.mime)}`, type: e.image.mime, blob: e.image.blob });
  return withFiles(have, pasted).slice(have.length, Math.max(have.length, MAX_DRAFT_FILES));
}

/** How big messages' text can be, as shares of the size they ask for. */
export const TEXT_SCALES = [0.85, 1, 1.15, 1.3, 1.5, 1.75, 2];

/** A text size as it was stored, or 1 if that's none of them. */
export const textScaleFrom = (v: unknown): number => (typeof v === "number" && TEXT_SCALES.includes(v) ? v : 1);

/** The size `by` steps from `scale`, staying at the last one. */
export const nextTextScale = (scale: number, by: number): number =>
  TEXT_SCALES[Math.max(0, Math.min(TEXT_SCALES.length - 1, TEXT_SCALES.indexOf(scale) + by))];

/** Whether the user wrote anything in draft `d`, which started as `start`. */
export const edited = (d: Draft, start: Draft): boolean =>
  d.to !== start.to ||
  d.cc !== start.cc ||
  d.subject !== start.subject ||
  d.text !== start.text ||
  (d.attachments?.length ?? 0) !== (start.attachments?.length ?? 0);

export const newDraft = (): Draft => ({ title: "New message", to: "", cc: "", subject: "", text: "" });

/** What following a link in an email does: a `mailto:` starts a message to
 * that address; a web link opens in the web browser; any other kind of link
 * does nothing. */
export type LinkAction = { kind: "compose"; draft: Draft } | { kind: "open"; href: string } | null;

/** `%`-escapes undone, or the text as written if they're broken. */
function unescaped(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

/** The pictures an email's HTML shows by `cid:`, from its `htmlImages`
 * (`{"$blob": hash}`), or from the web, from its `webImages` (cached blobs'
 * hashes, as plain strings): blob hashes by Content-ID or URL, for the html
 * node. Anything else is left out. */
export function htmlImages(v: unknown): Record<string, string> {
  const out: Record<string, string> = {};
  if (!v || typeof v !== "object" || Array.isArray(v)) return out;
  for (const [cid, ref] of Object.entries(v as Record<string, unknown>)) {
    const hash = typeof ref === "string" ? ref : (ref as { $blob?: unknown } | null)?.$blob;
    if (typeof hash === "string" && /^[0-9a-f]{64}$/.test(hash)) out[cid] = hash;
  }
  return out;
}

export function linkAction(href: string): LinkAction {
  const lower = href.toLowerCase();
  if (lower.startsWith("mailto:")) {
    const [to, query = ""] = href.slice(7).split("?", 2);
    const params = new Map<string, string>();
    for (const pair of query.split("&")) {
      const [k, v = ""] = pair.split("=", 2);
      if (k) params.set(unescaped(k).toLowerCase(), unescaped(v.replace(/\+/g, " ")));
    }
    const draft = { ...newDraft(), to: unescaped(to), subject: params.get("subject") ?? "", text: params.get("body") ?? "" };
    return { kind: "compose", draft };
  }
  if (lower.startsWith("https:") || lower.startsWith("http:")) return { kind: "open", href };
  return null;
}

const prefixed = (prefix: string, subject: string) =>
  subject.toLowerCase().startsWith(prefix.toLowerCase()) ? subject : `${prefix} ${subject}`;

const quoted = (text: string) =>
  text
    .split("\n")
    .map((l) => (l ? `> ${l}` : ">"))
    .join("\n");

const sameAddress = (a: Address, b: string) => a.address.toLowerCase() === b.toLowerCase();

/** A reply to `e` from `me`: to its sender (or, for mail `me` sent, its
 * recipients), and with `all` everyone else it went to as well. */
export function replyDraft(e: Email, me: string, all: boolean): Draft {
  const mine = sameAddress(e.from, me);
  const others = e.to.filter((a) => !sameAddress(a, me));
  const to = mine ? (others.length > 0 ? others : e.to) : [e.from];
  const cc = all ? [...(mine ? [] : e.to), ...e.cc].filter((a) => !sameAddress(a, me) && !to.some((t) => sameAddress(t, a.address))) : [];
  const said = `On ${fullDate(e.date)}, ${e.from.name ?? e.from.address} wrote:`;
  return {
    title: all ? "Reply all" : "Reply",
    to: to.map(formatAddress).join(", "),
    cc: cc.map(formatAddress).join(", "),
    subject: prefixed("Re:", e.subject),
    text: `\n\n${said}\n${quoted(e.text)}`,
    replyTo: e.id,
    threadId: e.threadId,
  };
}

/** `e` forwarded: its headers and text below a line, to someone new. */
export function forwardDraft(e: Email): Draft {
  const head = [
    "---------- Forwarded message ----------",
    `From: ${formatAddress(e.from)}`,
    `Date: ${fullDate(e.date)}`,
    `Subject: ${e.subject}`,
    `To: ${e.to.map(formatAddress).join(", ")}`,
  ];
  return { title: "Forward", to: "", cc: "", subject: prefixed("Fwd:", e.subject), text: `\n\n${head.join("\n")}\n\n${e.text}` };
}

/** The outbox `Email` that sends draft `d` from `me` at `now`, or what's wrong
 * with it. A reply goes in its thread; something new in a thread of its own
 * until Gmail gives it one (`thread` names it). */
export function outboxEmail(d: Draft, me: string, now: number, thread: string): { data: Record<string, unknown> } | { problem: string } {
  const to = parseAddresses(d.to);
  const cc = parseAddresses(d.cc);
  const bad = [...to.bad, ...cc.bad];
  if (bad.length > 0) return { problem: `Not an address: ${bad.join(", ")}` };
  if (to.ok.length + cc.ok.length === 0) return { problem: "Who is it to?" };
  if (!me) return { problem: "No mail account is signed in." };
  const over = tooMuch(d.attachments ?? []);
  if (over) return { problem: over };
  const data: Record<string, unknown> = {
    outbox: true,
    from: { address: me },
    to: to.ok,
    cc: cc.ok,
    subject: d.subject.trim(),
    text: d.text,
    date: now,
    threadId: d.threadId ?? thread,
    labels: ["SENT"],
    read: true,
  };
  if (d.replyTo) data.replyTo = { $link: d.replyTo };
  if (d.attachments?.length) {
    data.attachments = d.attachments.map((f) => ({
      name: f.name,
      type: f.type,
      ...(f.size === undefined ? {} : { size: f.size }),
      blob: { $blob: f.blob },
    }));
  }
  return { data };
}

/** `e` to print: its sender, recipients and date above its HTML (`tree`, with its
 * pictures), or its text if it has none. */
export function printPage(e: Email, tree: unknown, images: Record<string, string>): printing.PrintPage {
  const line = (label: string, text: string) => (text ? [{ label, text }] : []);
  return {
    title: e.subject || "(no subject)",
    heading: [
      ...line("From:", formatAddress(e.from)),
      ...line("To:", e.to.map(formatAddress).join(", ")),
      ...line("Cc:", e.cc.map(formatAddress).join(", ")),
      ...line("Date:", fullDate(e.date)),
    ],
    ...(tree ? { html: tree, images } : { text: e.text || "(no text)" }),
  };
}

/** Whether an HTML tree (a `simplehtml` Doc, as JSON) shows any picture from
 * the web. Mail doesn't load those until asked: loading one tells the sender
 * that the email was opened. */
export function hasWebPictures(tree: unknown): boolean {
  const nodes = (tree as { nodes?: unknown } | null)?.nodes;
  if (!Array.isArray(nodes)) return false;
  return nodes.some((n) => {
    const src = (n as { kind?: { Image?: { src?: unknown } } } | null)?.kind?.Image?.src;
    return typeof src === "object" && src !== null && typeof (src as { Remote?: unknown }).Remote === "string";
  });
}

/** The categories the language model sorts mail into, as Mail shows them. */
export const CATEGORY_NAMES: Record<string, string> = {
  personal: "Personal",
  social: "Social",
  promotions: "Promotions",
  updates: "Updates",
  forums: "Forums",
};

/** What modeld's classify_email reads of an email. */
export function classifyParams(e: Email): { from: string; subject: string; text: string } {
  const from = e.from.name ? `${e.from.name} <${e.from.address}>` : `<${e.from.address}>`;
  // modeld reads only the start; no need to send a long one whole.
  return { from, subject: e.subject, text: e.text.slice(0, 6000) };
}

/** What modeld's summarize reads of an email: its subject as a title, then its text. */
export function summarizeParams(e: Email): { text: string } {
  return { text: `${e.subject}\n\n${e.text}`.trim().slice(0, 6000) };
}

/** What to say when summarizing fails, by its error code. */
export function summaryFailure(code: string | undefined, message: string): string {
  return code === "no_model" || code === "low_memory" || code === "not_found" || code === "no_such_service"
    ? classifyFailure(code, message).replace("so mail can't be classified", "so mail can't be summarized")
    : `This message couldn't be summarized: ${message}`;
}

/** Whether an attachment opens from Mail: a PDF, Word, Excel or CSV file, which maild fetches and
 * importd imports (once) for the Reader, Writer or Sheets to show. */
export function opensHere(a: Attachment): boolean {
  const types = ["application/pdf", "application/msword", "application/vnd.openxmlformats-officedocument.wordprocessingml.document", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", "text/csv"];
  return types.includes(a.type.toLowerCase()) || /\.(pdf|docx?|docm|xlsx?|xlsm|csv|tsv)$/i.test(a.name);
}

/** What to say when opening an attachment fails, by its error code. */
export function openFailure(name: string, code: string | undefined, message: string): string {
  switch (code) {
    case "busy":
      return `${name} can't be opened while an import is running. Try again when it's done.`;
    case "no_such_service":
      return `${name} can't be opened: the import service isn't running.`;
    case "not_connected":
    case "unreachable":
      return `${name} couldn't be fetched from Gmail: ${message}`;
    default:
      return `${name} couldn't be opened: ${message}`;
  }
}

/** What to say when classifying fails, by its error code. */
export function classifyFailure(code: string | undefined, message: string): string {
  switch (code) {
    case "no_model":
      return "No language model is installed, so mail can't be classified.";
    case "low_memory":
      return "There isn't enough free memory to load the language model now.";
    case "not_found":
    case "no_such_service":
      return "The model service isn't running.";
    default:
      return `This message couldn't be classified: ${message}`;
  }
}
