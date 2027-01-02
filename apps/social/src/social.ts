// What the Social app works out apart from the UI, so it can be tested: the
// accounts sociald answers with, how long a post is as Bluesky counts it, what
// may be posted where, the history kept as SocialPost documents, and errors in
// words. The service is sociald (see crates/protocol/src/social.rs); the app
// never sees a token or a password beyond passing one to `connect_bluesky`.

import type { Doc } from "moxonkit";
import { countText as counted } from "../../../sdk/src/count.ts";
import { dateTimeText, parseIsoDate, whenText } from "../../../sdk/src/date.ts";
import { addMinutes, formatIsoTime, parseIsoTime } from "../../../sdk/src/time.ts";
import { keptPictures, type Sent, sentOf } from "./pictures.ts";

/** The most characters a Bluesky post may have (graphemes). */
export const BLUESKY_MAX = 300;

/** A connected account, as `accounts` answers. */
export interface Account {
  id: string;
  network: "bluesky";
  handle: string;
  signedOut: boolean;
}

const str = (v: unknown): string => (typeof v === "string" ? v : "");
const num = (v: unknown): number => (typeof v === "number" && Number.isFinite(v) ? v : 0);

/** The accounts in `accounts`' answer, leaving out any that make no sense. */
export function accountsOf(answer: unknown): Account[] {
  const list = (answer as { accounts?: unknown } | null)?.accounts;
  if (!Array.isArray(list)) return [];
  return list.flatMap((a: Record<string, unknown>): Account[] =>
    a && typeof a.id === "string" && a.network === "bluesky" && typeof a.handle === "string"
      ? [{ id: a.id, network: "bluesky", handle: a.handle, signedOut: a.signed_out === true }]
      : [],
  );
}

/** Whether `cp` joins onto the character before it rather than starting one:
 * combining marks, variation selectors, skin tones, emoji tags. */
function joins(cp: number): boolean {
  return (
    (cp >= 0x300 && cp <= 0x36f) ||
    (cp >= 0x1ab0 && cp <= 0x1aff) ||
    (cp >= 0x1dc0 && cp <= 0x1dff) ||
    (cp >= 0x20d0 && cp <= 0x20ff) ||
    (cp >= 0xfe00 && cp <= 0xfe0f) ||
    (cp >= 0xfe20 && cp <= 0xfe2f) ||
    (cp >= 0x1f3fb && cp <= 0x1f3ff) ||
    (cp >= 0xe0020 && cp <= 0xe007f) ||
    (cp >= 0xe0100 && cp <= 0xe01ef)
  );
}

const isRegional = (cp: number) => cp >= 0x1f1e6 && cp <= 0x1f1ff;

/**
 * How many characters `text` is as Bluesky counts them: graphemes, what a
 * reader sees as one (👋🏽, 👨‍👩‍👧, 🇳🇿, é with its accent apart). The app runs
 * without `Intl.Segmenter`, so this follows the common cases of Unicode's
 * rules: marks and modifiers join the one before, a zero-width joiner joins
 * the next, and flags are pairs. sociald counts exactly before posting.
 */
export function graphemeCount(text: string): number {
  let count = 0;
  let joinNext = false;
  let openFlag = false;
  for (const ch of text) {
    const cp = ch.codePointAt(0)!;
    if (cp === 0x200d) {
      joinNext = true;
      continue;
    }
    if (joinNext || (count > 0 && joins(cp))) {
      joinNext = false;
      continue;
    }
    if (isRegional(cp)) {
      if (openFlag) {
        openFlag = false;
        continue;
      }
      openFlag = true;
    } else {
      openFlag = false;
    }
    count++;
  }
  return count;
}

/** What the counter under the text says, and whether it's over. */
export function countText(text: string): { text: string; over: boolean } {
  const n = graphemeCount(text);
  return { text: `${n} / ${BLUESKY_MAX}`, over: n > BLUESKY_MAX };
}

/** Why `text` can't be posted to the `chosen` accounts, or "" if it can. */
export function postProblem(text: string, chosen: Account[]): string {
  if (chosen.length === 0) return "Choose an account to post to.";
  if (text.trim() === "") return "";
  if (graphemeCount(text) > BLUESKY_MAX) return `Bluesky takes at most ${BLUESKY_MAX} characters.`;
  const out = chosen.find((a) => a.signedOut);
  if (out) return `${out.handle} is signed out: connect it again.`;
  return "";
}

/** Whether Post can be pressed: with words, or with `pictures` of them. */
export function canPost(text: string, chosen: Account[], posting: boolean, pictures = 0): boolean {
  return !posting && (text.trim() !== "" || pictures > 0) && postProblem(text, chosen) === "";
}

/** A SocialPost document: one post to one account, kept so the app can show
 * what was posted where, and what failed. */
export interface Post {
  id: string;
  account: string;
  handle: string;
  text: string;
  pictures: Sent[];
  date: number;
  /** It was being posted when this was written. */
  sending: boolean;
  /** When it's to go out; 0 if it isn't waiting to. */
  scheduled: number;
  /** When it was to have gone out, but the device was off or offline; else 0. */
  missed: number;
  /** Its web page, once posted. */
  url: string;
  /** Why it failed, in words; "" once posted. */
  error: string;
}

export function postOf(d: Doc): Post {
  return {
    id: d.id,
    account: str(d.data.account),
    handle: str(d.data.handle),
    text: str(d.data.text),
    pictures: sentOf(d.data.images),
    date: num(d.data.date),
    sending: d.data.sending === true,
    scheduled: num(d.data.scheduled),
    missed: num(d.data.missed),
    url: str(d.data.url),
    error: str(d.data.error),
  };
}

// --- Scheduled posts --------------------------------------------------------------

/** What the app says of the rule sociald keeps (`SCHEDULED_LATE_MS`, an hour). */
export const SCHEDULE_RULE =
  "It goes out then if this device is on and online. If it isn’t, it goes out when it’s back, up to an hour late. Later than that it isn’t sent: it’s kept under Scheduled for you to decide.";

/** The posts under Scheduled: those missed, then those waiting, soonest first. */
export function scheduledPosts(posts: readonly Post[]): Post[] {
  const by = (key: "scheduled" | "missed") => posts.filter((p) => p[key] > 0).sort((a, b) => a[key] - b[key]);
  return [...by("missed").filter((p) => p.scheduled === 0), ...by("scheduled")];
}

/** The posts under Posted: the rest, as they come. */
export const postedPosts = (posts: readonly Post[]): Post[] => posts.filter((p) => p.scheduled === 0 && p.missed === 0);

/** What to say of a post under Scheduled. */
export function scheduleNote(p: Post, now: number, locale?: string): { text: string; bad: boolean } {
  if (p.scheduled === 0) {
    return { text: `Not posted: this device was off or offline at its time, ${dateTimeText(p.missed, locale)}.`, bad: true };
  }
  // sociald looks within seconds of the time.
  if (now - p.scheduled > 2 * 60_000) return { text: `Was to go out ${dateTimeText(p.scheduled, locale)}. Still trying to reach Bluesky.`, bad: false };
  return { text: `Goes out ${dateTimeText(p.scheduled, locale)}`, bad: false };
}

/** A day (`2027-01-02`) and a time of it (`09:30`), on this device's clock. */
export interface When {
  date: string;
  time: string;
}

/** `ms` as a day and time. */
export function whenOf(ms: number): When {
  const d = new Date(ms);
  const two = (n: number) => String(n).padStart(2, "0");
  return { date: `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`, time: formatIsoTime({ hour: d.getHours(), minute: d.getMinutes() }) };
}

/** What's offered first: the next hour that's at least half an hour away. */
export function firstWhen(now: number): When {
  const soon = whenOf(now + 90 * 60_000);
  return { ...soon, time: formatIsoTime(addMinutes({ ...parseIsoTime(soon.time)!, minute: 0 }, 0)) };
}

/** `w` in ms; NaN if it's no day or time. */
export function msOf(w: When): number {
  const d = parseIsoDate(w.date);
  const t = parseIsoTime(w.time);
  return d?.year && t ? new Date(d.year, d.month - 1, d.day, t.hour, t.minute).getTime() : NaN;
}

/** Why a post can't be scheduled for `w`, or "". */
export function whenProblem(w: When, now: number): string {
  const at = msOf(w);
  if (Number.isNaN(at)) return "Choose a day and a time.";
  return at <= now ? "That time has passed." : "";
}

/** The SocialPost to keep for a post that waits until `at`. */
export function scheduledDoc(a: Account, text: string, at: number, pictures: readonly Sent[]): Record<string, unknown> {
  const { sending: _, ...doc } = postDoc(a, text, at, pictures);
  return { ...doc, scheduled: at };
}

/** The SocialPost to keep for a post to `a` that's about to go. It's kept first,
 * as sociald may read only pictures that a document of this app names. */
export function postDoc(
  a: Account,
  text: string,
  date: number,
  pictures: readonly Sent[] = [],
): Record<string, unknown> {
  return { network: a.network, account: a.id, handle: a.handle, text, date, sending: true, ...(pictures.length > 0 ? { images: keptPictures(pictures) } : {}) };
}

/** What changes in its SocialPost once a post has gone, or hasn't. */
export const outcomeOf = (outcome: { url: string } | { error: string }): Record<string, unknown> => ({ sending: null, ...outcome });

/** What to say of a post that hasn't a page: why it failed, that it's going, or
 * that Social stopped (at least `patience` ms ago) before hearing. */
export function postNote(p: Post, now: number, patience: number): { text: string; bad: boolean } {
  if (p.error) return { text: `Not posted: ${p.error}`, bad: true };
  if (!p.sending) return { text: "", bad: false };
  if (now - p.date < patience) return { text: "Posting…", bad: false };
  return { text: "Social closed before hearing whether this was posted. Check on Bluesky before posting it again.", bad: true };
}

/** The line over a post in the history: who, and when. */
export function postByline(p: Post, now: number): string {
  return `@${p.handle} · ${whenText(p.date, now)}`;
}

/** A bus error in words for the person, by sociald's codes. */
export function errorWords(e: unknown): string {
  const code = (e as { code?: unknown } | null)?.code;
  const message = e instanceof Error ? e.message : String(e);
  switch (code) {
    case "refused":
      return message || "Bluesky said no.";
    case "signed_out":
      return "Bluesky signed this account out: connect it again.";
    case "code_needed":
      return "Bluesky emailed you a sign-in code. Type it below and connect again.";
    case "too_long":
      return `Bluesky takes at most ${BLUESKY_MAX} characters.`;
    case "too_big":
      return message || "A picture is too big for Bluesky.";
    case "too_many":
      return "Too many posts are waiting already.";
    case "unavailable":
      return message || "Couldn’t reach Bluesky. Try again in a while.";
    case "no_such_service":
    case "service_gone":
      return "The social service isn’t running.";
    case "timeout":
      return "Bluesky took too long to answer.";
    default:
      return message;
  }
}

/** Whether the handle and app password typed into the Connect dialog are
 * worth sending: "" if so, else what's missing. */
export function connectProblem(handle: string, password: string): string {
  const h = handle.trim().replace(/^@/, "");
  if (h === "") return "Type your handle, such as alice.bsky.social.";
  if (/\s/.test(h)) return "A handle has no spaces.";
  if (password.trim() === "") return "Type your Bluesky password.";
  return "";
}

// --- The timeline ---------------------------------------------------------------

/** Who wrote or reposted something. */
export interface Author {
  handle: string;
  name: string;
}

/** A picture on a post, or one from its video. */
export interface FeedImage {
  /** What it shows, in words ("" if its poster didn't say). */
  alt: string;
  /** What to ask sociald's `picture` for; "" if it can't be had. */
  thumb: string;
  /** Its shape, width over height; 0 if not known. */
  shape: number;
  video: boolean;
}

/** A post on the timeline, as sociald's `timeline` gives it. */
export interface FeedPost {
  uri: string;
  url: string;
  author: Author;
  text: string;
  date: number;
  replies: number;
  reposts: number;
  likes: number;
  repostedBy: Author | null;
  replyTo: Author | null;
  images: FeedImage[];
  link: { url: string; title: string; description: string } | null;
  quote: { author: Author | null; text: string } | null;
}

const obj = (v: unknown): Record<string, unknown> | null =>
  v !== null && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : null;

function authorOf(v: unknown): Author | null {
  const a = obj(v);
  return a && typeof a.handle === "string" ? { handle: a.handle, name: str(a.name) } : null;
}

function feedImageOf(v: unknown): FeedImage {
  const i = obj(v);
  const [w, h] = [num(i?.width), num(i?.height)];
  return { alt: str(i?.alt), thumb: str(i?.thumb), shape: w > 0 && h > 0 ? w / h : 0, video: i?.video === true };
}

function feedPostOf(v: unknown): FeedPost | null {
  const p = obj(v);
  const author = authorOf(p?.author);
  if (!p || !author || typeof p.uri !== "string") return null;
  const link = obj(p.link);
  const quote = obj(p.quote);
  return {
    uri: p.uri,
    url: str(p.url),
    author,
    text: str(p.text),
    date: num(p.date),
    replies: num(p.replies),
    reposts: num(p.reposts),
    likes: num(p.likes),
    repostedBy: authorOf(p.reposted_by),
    replyTo: authorOf(p.reply_to),
    images: Array.isArray(p.images) ? p.images.map(feedImageOf) : [],
    link: link ? { url: str(link.url), title: str(link.title), description: str(link.description) } : null,
    quote: quote ? { author: authorOf(quote.author), text: str(quote.text) } : null,
  };
}

/** A `timeline` answer: its posts, and where the next page starts ("" at the end). */
export function timelineOf(answer: unknown): { posts: FeedPost[]; cursor: string } {
  const a = obj(answer);
  const posts = Array.isArray(a?.posts) ? a.posts.flatMap((p) => feedPostOf(p) ?? []) : [];
  return { posts, cursor: str(a?.cursor) };
}

/** `older` added after `shown`, leaving out any already shown (a page boundary
 * can repeat a post when new ones arrive between pages). */
export function morePosts(shown: FeedPost[], older: FeedPost[]): FeedPost[] {
  const seen = new Set(shown.map((p) => p.uri));
  return [...shown, ...older.filter((p) => !seen.has(p.uri))];
}

/** A person as a line names them: their name, else their handle. */
export function who(a: Author): string {
  return a.name || `@${a.handle}`;
}

/** The line over a post: who wrote it, their handle, and when. */
export function authorLine(p: FeedPost, now: number): string {
  const name = p.author.name ? `${p.author.name} · ` : "";
  return `${name}@${p.author.handle} · ${p.date ? whenText(p.date, now) : ""}`.replace(/ · $/, "");
}

/** Why it's on the timeline, if not just posted: a repost, or a reply. */
export function contextLine(p: FeedPost): string {
  if (p.repostedBy) return `Reposted by ${who(p.repostedBy)}`;
  if (p.replyTo) return `Replying to ${who(p.replyTo)}`;
  return "";
}

/** The pictures that can't be shown (`missing`), in words, "2 pictures: Snow on…;
 * A gull…", and where to watch a video, which only its picture is shown of. */
export function imagesLine(p: FeedPost, missing: (i: FeedImage) => boolean, locale?: string): string {
  const lines: string[] = [];
  const gone = p.images.filter((i) => !i.video && missing(i));
  if (gone.length > 0) {
    const alts = gone.map((i) => i.alt.trim()).filter((a) => a !== "");
    const head = counted(gone.length, "picture", "pictures", locale);
    lines.push(alts.length > 0 ? `${head}: ${alts.join("; ")}` : head);
  }
  const video = p.images.find((i) => i.video);
  if (video) {
    const alt = missing(video) ? video.alt.trim() : "";
    lines.push(`Video${alt ? `: ${alt}` : ""} · Open the post to watch it`);
  }
  return lines.join("\n");
}

/** How big a picture is shown, one of `of` on its post: its own shape, cropped
 * only if it's very long or very tall. */
export function tileSize(i: FeedImage, of: number): { w: number; h: number } {
  const shape = Math.min(Math.max(i.shape || 4 / 3, 0.6), 2.4);
  const [most_w, most_h] = of === 1 ? [360, 260] : [240, 160];
  const h = Math.min(most_h, most_w / shape);
  return { w: Math.round(h * shape), h: Math.round(h) };
}

/** Replies, reposts and likes, for the line under a post. */
export function countsLine(p: FeedPost, locale?: string): string {
  return [
    counted(p.replies, "reply", "replies", locale),
    counted(p.reposts, "repost", "reposts", locale),
    counted(p.likes, "like", "likes", locale),
  ].join(" · ");
}
