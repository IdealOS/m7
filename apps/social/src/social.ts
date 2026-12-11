// What the Social app works out apart from the UI, so it can be tested: the
// accounts sociald answers with, how long a post is as Bluesky counts it, what
// may be posted where, the history kept as SocialPost documents, and errors in
// words. The service is sociald (see crates/protocol/src/social.rs); the app
// never sees a token or a password beyond passing one to `connect_bluesky`.

import type { Doc } from "@idealos/sdk";
import { whenText } from "../../../sdk/src/date.ts";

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

/** Whether Post can be pressed. */
export function canPost(text: string, chosen: Account[], posting: boolean): boolean {
  return !posting && text.trim() !== "" && postProblem(text, chosen) === "";
}

/** A SocialPost document: one post to one account, kept so the app can show
 * what was posted where, and what failed. */
export interface Post {
  id: string;
  account: string;
  handle: string;
  text: string;
  date: number;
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
    date: num(d.data.date),
    url: str(d.data.url),
    error: str(d.data.error),
  };
}

/** The SocialPost to keep for a post to `a`, and how it went. */
export function postDoc(
  a: Account,
  text: string,
  date: number,
  outcome: { url: string } | { error: string },
): Record<string, unknown> {
  const base = { network: a.network, account: a.id, handle: a.handle, text, date };
  return "url" in outcome ? { ...base, url: outcome.url } : { ...base, error: outcome.error };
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
