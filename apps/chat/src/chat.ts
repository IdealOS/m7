// What the Chat app works out apart from the UI, so it can be tested:
// accounts, conversations and messages read from their documents, which
// conversations a view shows, how lists and banners read, and the documents
// that act on chat. The app is built against the chat service interface
// (crates/protocol/src/chat.rs, docs/chat-service.md), not any one service:
// it reads documents, and changes them to act.

import type { Doc } from "@idealos/sdk";
import { CHAT_MAX_TEXT_BYTES, CHAT_SERVICE_PREFIX } from "../../../sdk/src/protocol.ts";
import { timeText, whenText } from "../../../sdk/src/date.ts";

/** Someone in a conversation. */
export interface Member {
  id: string;
  name: string;
  /** The blob of a small picture of them, or empty. */
  photo: string;
}

/** A `Conversation` document, as the app uses it. */
export interface Conversation {
  id: string;
  /** Its `ChatAccount`'s id. */
  account: string;
  /** The kind of chat service that keeps it (`ChatAccount.service`). */
  service: string;
  name: string;
  kind: "direct" | "group" | "channel";
  /** `matrix`, or the network it's bridged from. */
  network: string;
  space: { id: string; name: string } | null;
  members: Member[];
  memberCount: number;
  lastMessage: { text: string; sender: string; sent: number } | null;
  unread: number;
  mentions: number;
  muted: boolean;
  encrypted: boolean;
  readUpTo: number;
  pending: boolean;
  syncError: string;
  /** It can only be read and muted here: the messages of a Mac that doesn't let this device send. */
  readOnly: boolean;
  /** Only new messages can be sent: no answers to one, reactions, edits or deletions. */
  textOnly: boolean;
}

export interface Reaction {
  emoji: string;
  count: number;
  mine: boolean;
}

export interface Attachment {
  name: string;
  type: string;
  size: number;
}

/** A `Message` document, as the app uses it. */
export interface Message {
  id: string;
  conversation: string;
  kind: "text" | "emote" | "notice" | "system";
  sender: { id: string; name: string; me: boolean };
  text: string;
  truncated: boolean;
  sent: number;
  replyTo: string | null;
  reactions: Reaction[];
  attachments: Attachment[];
  mentionsMe: boolean;
  edited: number | null;
  redacted: boolean;
  outbox: boolean;
  sendError: string;
  pending: boolean;
  syncError: string;
}

export interface Bridge {
  network: string;
  status: "connected" | "disconnected" | "needsLogin";
  error: string;
}

/** A `ChatAccount` document, as the app uses it. */
export interface Account {
  id: string;
  service: string;
  user: string;
  name: string;
  signedOut: boolean;
  error: string;
  bridges: Bridge[];
}

/** The bus name of the chat service of this kind (`ChatAccount.service`). */
export function serviceName(kind: string): string {
  return CHAT_SERVICE_PREFIX + kind;
}

/** The kinds of chat service that keep `accounts`, each once, in order. */
export function kindsOf(accounts: readonly Account[]): string[] {
  return [...new Set(accounts.map((a) => a.service).filter((s) => s !== ""))].sort();
}

/** A person's key among everyone's presence: the same id on two services is two people. */
export function personKey(kind: string, user: string): string {
  return `${kind} ${user}`;
}

const str = (v: unknown): string => (typeof v === "string" ? v : "");
const num = (v: unknown): number => (typeof v === "number" && Number.isFinite(v) ? v : 0);
const obj = (v: unknown): Record<string, unknown> => (v !== null && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : {});
const list = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);

/** The document id a link holds (`{"$link": id}`), if it is one. */
export function linkId(v: unknown): string | null {
  const id = obj(v).$link;
  return typeof id === "string" ? id : null;
}

export function conversationOf(d: Doc): Conversation {
  const x = d.data;
  const kind = x.kind === "group" || x.kind === "channel" ? x.kind : "direct";
  const space = obj(x.space);
  const last = obj(x.lastMessage);
  return {
    id: d.id,
    account: linkId(x.account) ?? "",
    service: str(x.service),
    name: str(x.name) || "Conversation",
    kind,
    network: str(x.network) || "matrix",
    space: str(space.id) ? { id: str(space.id), name: str(space.name) || str(space.id) } : null,
    members: list(x.members).map((m) => ({ id: str(obj(m).id), name: str(obj(m).name) || str(obj(m).id), photo: str(obj(obj(m).photo).$blob) })),
    memberCount: num(x.memberCount),
    lastMessage: x.lastMessage ? { text: str(last.text), sender: str(last.sender), sent: num(last.sent) } : null,
    unread: num(x.unread),
    mentions: num(x.mentions),
    muted: x.muted === true,
    encrypted: x.encrypted === true,
    readUpTo: num(x.readUpTo),
    pending: x.pending === true,
    syncError: str(x.syncError),
    readOnly: x.readOnly === true,
    textOnly: x.textOnly === true,
  };
}

/** Someone's picture: a photo's blob, or else the letters to stand for it. */
export interface Face {
  photo: string;
  /** Empty for someone known only by a number, or nobody. */
  initials: string;
}

/** The first letters of a name's first and last words. */
export function initialsOf(name: string): string {
  if (name.includes("@")) return "";
  const letters = name.split(/\s+/).flatMap((w) => /^\P{L}*(\p{L})/u.exec(w)?.[1] ?? []);
  const two = letters.length > 1 ? letters[0]! + letters[letters.length - 1]! : (letters[0] ?? "");
  return two.toLocaleUpperCase();
}

/** Contacts' photos, by email address and phone number. */
export type Photos = ReadonlyMap<string, string>;

const isPhone = (s: string) => /^\+?[\d\s().-]+$/.test(s);
/** A phone number's digits, after a + if they start with the country's code. */
function phoneKey(number: string): string {
  const digits = number.replace(/\D/g, "");
  if (number.trim().startsWith("+")) return `+${digits}`;
  return digits.startsWith("00") ? `+${digits.slice(2)}` : digits.replace(/^0/, "");
}

/** The photos in `contacts`, except by an address of two with different ones. */
export function photosOf(contacts: Doc[]): Photos {
  const photos = new Map<string, string>();
  for (const { data } of contacts) {
    const photo = str(obj(data.photo).$blob);
    if (!photo) continue;
    const values = (v: unknown) => list(v).map((e) => str(obj(e).value).trim());
    const keys = [...values(data.emails).map((e) => e.toLowerCase()), ...values(data.phones).filter(isPhone).map(phoneKey)];
    for (const k of keys) if (k) photos.set(k, (photos.get(k) ?? photo) === photo ? photo : "");
  }
  return photos;
}

/** The photo of whoever is at `address`. A number in a contact may lack its
 * country's code, of up to three digits. */
export function photoAt(photos: Photos, address: string): string {
  if (!isPhone(address)) return photos.get(address.toLowerCase()) ?? "";
  const key = phoneKey(address);
  const digits = key.replace("+", "");
  const codes = key.startsWith("+") ? [0, 1, 2, 3].filter((n) => digits.length - n >= 8) : [];
  const found = new Set([key, ...codes.map((n) => digits.slice(n))].flatMap((k) => photos.get(k) ?? []));
  return found.size === 1 ? [...found][0]! : "";
}

/** The picture of member `id` of `c`, who's called `name` if they aren't among those listed:
 * their own photo, or else the one in `photos`. */
export function faceOf(c: Conversation, id: string, name: string, photos: Photos): Face {
  const m = c.members.find((m) => m.id === id);
  return { photo: m?.photo || photoAt(photos, id), initials: initialsOf(m?.name ?? name) };
}

/** What stands for a conversation: a direct one's other person. Null for a group. */
export function faceFor(c: Conversation, photos: Photos): Face | null {
  if (c.kind !== "direct") return null;
  const m = c.members[0];
  return m ? faceOf(c, m.id, m.name, photos) : { photo: "", initials: initialsOf(c.name) };
}

/** `read`, keeping what each document read as: a live query keeps the same
 * `Doc` for one that hasn't changed, so only what shows a changed one is redone. */
export function keeping<T extends object>(read: (d: Doc) => T): (d: Doc) => T {
  const kept = new WeakMap<Doc, T>();
  return (d) => {
    let t = kept.get(d);
    if (!t) kept.set(d, (t = read(d)));
    return t;
  };
}

/** The newest this many messages of a conversation show at first, this many more
 * each time it's scrolled near the oldest of them, up to `MOST_MESSAGES`. */
export const PAGE = 40;
export const MOST_MESSAGES = 200;

/** How many messages to show next when `limit` were asked for and `got` came:
 * null if those are all there are, or the most shown. */
export function moreMessages(limit: number, got: number): number | null {
  return got < limit || limit >= MOST_MESSAGES ? null : Math.min(limit + PAGE, MOST_MESSAGES);
}

export function messageOf(d: Doc): Message {
  const x = d.data;
  const sender = obj(x.sender);
  const kind = x.kind === "emote" || x.kind === "notice" || x.kind === "system" ? x.kind : "text";
  return {
    id: d.id,
    conversation: linkId(x.conversation) ?? "",
    kind,
    sender: { id: str(sender.id), name: str(sender.name) || str(sender.id) || "Someone", me: sender.me === true },
    text: str(x.text),
    truncated: x.truncated === true,
    sent: num(x.sent),
    replyTo: linkId(x.replyTo),
    reactions: list(x.reactions).map((r) => ({ emoji: str(obj(r).emoji), count: num(obj(r).count), mine: obj(r).mine === true })),
    attachments: list(x.attachments).map((a) => ({ name: str(obj(a).name), type: str(obj(a).type), size: num(obj(a).size) })),
    mentionsMe: x.mentionsMe === true,
    edited: typeof x.edited === "number" ? x.edited : null,
    redacted: x.redacted === true,
    outbox: x.outbox === true,
    sendError: str(x.sendError),
    pending: x.pending === true,
    syncError: str(x.syncError),
  };
}

export function accountOf(d: Doc): Account {
  const x = d.data;
  return {
    id: d.id,
    service: str(x.service),
    user: str(x.user),
    name: str(x.name),
    signedOut: x.signedOut === true,
    error: str(x.error),
    bridges: list(x.bridges).map((b) => {
      const s = obj(b).status;
      return {
        network: str(obj(b).network),
        status: s === "disconnected" || s === "needsLogin" ? s : "connected",
        error: str(obj(b).error),
      };
    }),
  };
}

/** What the rail shows: every conversation, direct ones, a space's, or an account's. */
export type View =
  | { kind: "all" }
  | { kind: "direct" }
  | { kind: "space"; id: string; name: string }
  | { kind: "account"; id: string; name: string; state: string };

export function viewKey(v: View): string {
  return "id" in v ? `${v.kind}:${v.id}` : v.kind;
}

/** What an account is called: its user's id on its network, or the Mac's name. */
export function accountTitle(a: Account): string {
  return a.service === MAC ? a.name || "Mac" : a.user;
}

/** How an account is, when that needs saying; "" when all is well. */
export function accountState(a: Account): string {
  return a.signedOut ? "Signed out" : a.error ? "Can't sync" : "";
}

export function viewName(v: View): string {
  return v.kind === "all" ? "All chats" : v.kind === "direct" ? "Direct messages" : v.name;
}

/** The views: All, Direct, then each space the conversations are in, by name, then each
 * account, if there are several. */
export function viewsOf(convs: readonly Conversation[], accounts: readonly Account[]): View[] {
  const spaces = new Map<string, string>();
  for (const c of convs) if (c.space) spaces.set(c.space.id, c.space.name);
  const sorted = [...spaces].sort((a, b) => a[1].localeCompare(b[1]));
  const each = accounts.length > 1 ? accounts.map((a): View => ({ kind: "account", id: a.id, name: accountTitle(a), state: accountState(a) })) : [];
  const names = each.sort((a, b) => viewName(a).localeCompare(viewName(b)));
  return [{ kind: "all" }, { kind: "direct" }, ...sorted.map(([id, name]): View => ({ kind: "space", id, name })), ...names];
}

export function inView(c: Conversation, v: View): boolean {
  if (v.kind === "all") return true;
  if (v.kind === "direct") return c.kind === "direct";
  if (v.kind === "account") return c.account === v.id;
  return c.space?.id === v.id;
}

/** How many conversations in view `v` have something unread, leaving out muted ones. */
export function unreadIn(convs: readonly Conversation[], v: View): number {
  return convs.filter((c) => inView(c, v) && !c.muted && c.unread > 0).length;
}

/** The words of a search, lowercased. */
export function words(search: string): string[] {
  return search.toLowerCase().split(/\s+/).filter((w) => w !== "");
}

/** Whether conversation `c` has every word in its name, members or last message. */
export function matches(c: Conversation, ws: readonly string[]): boolean {
  const hay = [c.name, c.lastMessage?.text ?? "", ...c.members.map((m) => m.name)].join(" ").toLowerCase();
  return ws.every((w) => hay.includes(w));
}

/** Newest first. */
export function byActivity(convs: readonly Conversation[]): Conversation[] {
  return [...convs].sort((a, b) => (b.lastMessage?.sent ?? 0) - (a.lastMessage?.sent ?? 0));
}

const NETWORKS: Record<string, string> = {
  matrix: "Matrix",
  whatsapp: "WhatsApp",
  signal: "Signal",
  telegram: "Telegram",
  imessage: "iMessage",
  instagram: "Instagram",
  messenger: "Messenger",
  sms: "SMS",
  rcs: "RCS",
  discord: "Discord",
  slack: "Slack",
  linkedin: "LinkedIn",
};

/** A network's name as people write it. */
export function networkName(network: string): string {
  return NETWORKS[network] ?? (network ? network[0]!.toUpperCase() + network.slice(1) : "Chat");
}

/** A conversation's name in a list: channels with a #. */
export function titleOf(c: Conversation): string {
  return c.kind === "channel" ? `# ${c.name}` : c.name;
}

/** The last message for a list: who said it (but in a direct chat with them), then what. */
export function previewText(c: Conversation): string {
  const last = c.lastMessage;
  if (!last) return "No messages yet";
  const first = last.sender.split(" ")[0] ?? "";
  const who = last.sender === "You" ? "You" : c.kind === "direct" ? "" : first;
  return who ? `${who}: ${last.text}` : last.text;
}

/** When, briefly: a time today, else a day. */
export function whenShort(ms: number, now: number, locale?: string): string {
  return ms > 0 ? whenText(ms, now, locale) : "";
}

/** A message's time. */
export function clockText(ms: number, locale?: string): string {
  return timeText(ms, locale);
}

/** What to do when there's no conversation at all; null if there is one, or they aren't loaded. */
export function firstSteps(ready: boolean, accounts: readonly Account[], convs: readonly Conversation[]): { title: string; text: string } | null {
  if (!ready || convs.length > 0) return null;
  if (accounts.length > 0) {
    const mac = accounts.every((a) => a.service === MAC);
    return {
      title: "No conversations yet",
      text: mac ? "In the Companion app on your Mac, open Messages and choose which conversations to read here." : "They show here as they come.",
    };
  }
  return {
    title: "Add your chats",
    text: "In Settings, under Chat, sign in to a chat account, or turn on your Mac's messages to show its iMessage and SMS conversations here.",
  };
}

/** `ChatAccount.service` for a Mac's messages, whose `user` is a key, for no one to read. */
export const MAC = "imessage";

/** The Settings section where accounts are added. */
export const CHAT_SETTINGS = "settings:chat";

/** Why nothing can be typed in a conversation that's read-only. */
export const READ_ONLY = "To answer here, turn on Allow replies in the Companion app on your Mac.";

/** What's wrong with the accounts and their bridges, to show above everything; "" if nothing. */
export function bannerText(accounts: readonly Account[]): string {
  const lines: string[] = [];
  for (const a of accounts) {
    if (a.signedOut) lines.push(`${accountTitle(a)} is signed out.`);
    else if (a.error) lines.push(`${accountTitle(a)} can't sync: ${a.error}`);
    for (const b of a.bridges) {
      if (b.status === "needsLogin") lines.push(b.error || `${networkName(b.network)} needs you to sign in again.`);
      else if (b.status === "disconnected") lines.push(b.error || `${networkName(b.network)} is disconnected.`);
    }
  }
  return lines.join(" ");
}

/** The change that marks `c` read up to its newest message; null if it's read, or being marked. */
export function readPatch(c: Conversation): { readUpTo: number; pending: true } | null {
  const last = c.lastMessage?.sent ?? 0;
  if (c.unread === 0 && c.mentions === 0) return null;
  if (c.readUpTo >= last && c.pending) return null;
  return { readUpTo: Math.max(c.readUpTo, last), pending: true };
}

/** Bytes of `text` in UTF-8. */
function utf8Length(text: string): number {
  let n = 0;
  for (const ch of text) {
    const c = ch.codePointAt(0)!;
    n += c < 0x80 ? 1 : c < 0x800 ? 2 : c < 0x10000 ? 3 : 4;
  }
  return n;
}

/** What's wrong with `text` as a message; "" if nothing. */
export function textProblem(text: string): string {
  if (text.trim() === "") return "Type a message first.";
  if (utf8Length(text) > CHAT_MAX_TEXT_BYTES) return "That's too long to send as one message.";
  return "";
}

/** The `Message` that sends `text` to conversation `conversation`, for the service to send. */
export function outboxMessage(
  conversation: string,
  text: string,
  replyTo: string | null,
  now: number,
  txnId: string,
): { problem: string } | { data: Record<string, unknown> } {
  const problem = textProblem(text);
  if (problem) return { problem };
  const data: Record<string, unknown> = { conversation: { $link: conversation }, outbox: true, text: text.trim(), sent: now, txnId };
  if (replyTo) data.replyTo = { $link: replyTo };
  return { data };
}

/** The change that edits message `m` to `text`. */
export function editPatch(m: Message, text: string): { problem: string } | { patch: Record<string, unknown> } {
  const problem = textProblem(text);
  if (problem) return { problem };
  if (!m.sender.me || m.redacted || m.outbox) return { problem: "Only your own sent messages can be edited." };
  return { patch: { text: text.trim(), pending: true, syncError: null } };
}

/** The change that deletes message `m`. */
export function deletePatch(): Record<string, unknown> {
  return { redacted: true, pending: true, syncError: null };
}

/** `reactions` with the user's `emoji` reaction turned on or off. */
export function toggledReactions(reactions: readonly Reaction[], emoji: string): Reaction[] {
  const at = reactions.findIndex((r) => r.emoji === emoji);
  if (at < 0) return [...reactions, { emoji, count: 1, mine: true }];
  const r = reactions[at]!;
  const next = r.mine ? { ...r, mine: false, count: r.count - 1 } : { ...r, mine: true, count: r.count + 1 };
  return reactions.map((x, i) => (i === at ? next : x)).filter((x) => x.count > 0);
}

/** Reactions offered in a message's menu. */
export const QUICK_REACTIONS = ["👍", "❤️", "😂", "🎉"];
export const REPLY = "Reply";
export const EDIT = "Edit";
export const DELETE = "Delete";
export const COPY = "Copy text";

/** Whether messages in `c` can be answered, reacted to, and changed. */
export function canAct(c: Pick<Conversation, "readOnly" | "textOnly">): boolean {
  return !c.readOnly && !c.textOnly;
}

/** What a message's menu offers, in conversation `c`. */
export function messageActions(m: Message, c: Pick<Conversation, "readOnly" | "textOnly">): string[] {
  if (m.redacted) return [];
  if (m.outbox || !canAct(c)) return m.text ? [COPY] : [];
  const own = m.sender.me ? [EDIT, DELETE] : [];
  return [...QUICK_REACTIONS.map((e) => `React ${e}`), REPLY, COPY, ...own];
}

/** The emoji a "React ..." action reacts with, if it is one. */
export function reactionOf(action: string): string | null {
  return action.startsWith("React ") ? action.slice("React ".length) : null;
}

/** Who is typing, in a line; "" for nobody. */
export function typingText(users: readonly string[]): string {
  const first = (n: string) => n.split(" ")[0] ?? n;
  if (users.length === 0) return "";
  if (users.length === 1) return `${first(users[0]!)} is typing…`;
  if (users.length === 2) return `${first(users[0]!)} and ${first(users[1]!)} are typing…`;
  return "Several people are typing…";
}

/** A presence, in words. */
export function presenceText(state: string | undefined): string {
  return state === "online" ? "Online" : state === "unavailable" ? "Away" : state === "offline" ? "Offline" : "";
}

/** The line under a conversation's name: presence in a direct chat, else who's in it. */
export function subtitle(c: Conversation, presence: (user: string) => string | undefined): string {
  const net = networkName(c.network);
  const security = c.encrypted ? " · Encrypted" : "";
  if (c.kind === "direct") {
    const p = presenceText(presence(c.members[0]?.id ?? ""));
    return `${net}${p ? ` · ${p}` : ""}${security}`;
  }
  const n = Math.max(c.memberCount, c.members.length);
  return `${net} · ${n} ${n === 1 ? "member" : "members"}${security}`;
}

/** A quoted message, in a line: "Ada: Are we still on?". */
export function quoteText(m: Message | undefined): string {
  if (!m) return "A message that isn't loaded";
  if (m.redacted) return `${m.sender.name}: Message deleted`;
  const text = m.text.split("\n")[0] ?? "";
  return `${m.sender.name}: ${text.length > 80 ? `${text.slice(0, 79)}…` : text}`;
}

/** What a message's status line says: sending, not sent, edited, or a refused change. */
export function statusLine(m: Message): string {
  if (m.outbox) return m.sendError ? `Not sent: ${m.sendError}` : "Sending…";
  if (m.syncError) return m.syncError;
  if (m.pending) return "Saving…";
  return "";
}

/** A loading problem from live queries, in a line; "" if none. */
export function loadProblem(errors: readonly (Error | undefined)[]): string {
  const e = errors.find((x) => x !== undefined);
  return e ? `Couldn’t load chat: ${e.message}` : "";
}

/** A run of formatted text, as a label's `runs` take it. */
export interface Run {
  text: string;
  weight?: "bold";
  italic?: boolean;
  font?: string;
  color?: string;
}

/** Roles of simple formatting: what reads as one paragraph or a few. */
const SIMPLE_ROLES = new Set(["Generic", "Document", "Paragraph", "Link", "Code", "Emphasis", "Strong", "Deletion", "Insertion", "Mark"]);

/**
 * A message's `formatted` tree (simplehtml's, as JSON) as runs of text for a
 * label: bold, italic, code and links, which is what chat formatting mostly is.
 * A label follows the theme and the app's text size, where the `html` node draws
 * as a page does. Null for a tree with more than that (lists, tables, pictures),
 * which the app shows with the `html` node instead.
 */
export function formattedRuns(tree: unknown): Run[] | null {
  const t = obj(tree);
  const nodes = list(t.nodes).map(obj);
  const styles = list(t.styles).map(obj);
  if (nodes.length === 0) return null;
  const runs: Run[] = [];
  const add = (r: Run) => {
    const last = runs[runs.length - 1];
    if (last && last.weight === r.weight && last.italic === r.italic && last.font === r.font && last.color === r.color) last.text += r.text;
    else runs.push(r);
  };
  let simple = true;
  const visit = (i: number, depth: number, link: boolean) => {
    const n = nodes[i];
    if (!n || depth > 64 || !simple) return;
    const role = typeof n.role === "string" ? n.role : "Generic";
    const kind = n.kind;
    if (!SIMPLE_ROLES.has(role) && role !== "Text") return void (simple = false);
    if (kind === "Break") return add({ text: "\n" });
    if (kind !== undefined && kind !== "Element" && !("Text" in obj(kind))) return void (simple = false);
    const style = styles[num(n.style)] ?? {};
    const inLink = link || role === "Link";
    const text = obj(kind).Text;
    if (typeof text === "string") {
      const r: Run = { text };
      if (num(style.font_weight) >= 600) r.weight = "bold";
      if (style.italic === true) r.italic = true;
      if (style.family === "Mono") r.font = "monospace";
      if (inLink) r.color = "$accent";
      add(r);
    }
    for (const c of list(n.children)) visit(num(c), depth + 1, inLink);
    if (role === "Paragraph" && runs.length > 0) add({ text: "\n" });
  };
  visit(0, 0, false);
  if (!simple) return null;
  const last = runs[runs.length - 1];
  if (last) last.text = last.text.replace(/\n+$/, "");
  return runs.filter((r) => r.text !== "");
}
