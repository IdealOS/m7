// The Passwords app's logic, apart from its window: what the vault sends, how
// the list is searched, and the edit form's draft. Kept free of the UI so the
// tests can run it in Node.

import type { LoginSummary, PutLoginParams, SavedLogin, VaultStatus } from "@idealos/sdk";

/** The service the vault is (passwordsd). */
export const SERVICE = "passwords";

/** How long a copied password stays on the clipboard. */
export const CLEAR_AFTER_MS = 60_000;

/** What the window shows: the vault's state, as `status` gives it. */
export type Phase = "loading" | "not_set_up" | "locked" | "unlocked";

export function phaseOf(s: VaultStatus | null): Phase {
  if (!s) return "loading";
  if (!s.set_up) return "not_set_up";
  return s.locked ? "locked" : "unlocked";
}

/** Whether an error from the vault means it's locked (or not set up) now. */
export function isLockedError(err: unknown): boolean {
  const code = (err as { code?: unknown } | null)?.code;
  return code === "locked" || code === "not_set_up";
}

/** An origin's host, for showing: `https://www.bsky.app:8443` → `bsky.app:8443`. */
export function hostOf(origin: string): string {
  const rest = origin.replace(/^[a-z][a-z0-9+.-]*:\/\//i, "");
  return rest.replace(/^www\./i, "").replace(/\/.*$/, "");
}

/** The sites a login is for, in a line. */
export function sitesText(origins: readonly string[]): string {
  if (origins.length === 0) return "No website";
  const hosts = [...new Set(origins.map(hostOf))];
  return hosts.length <= 2 ? hosts.join(", ") : `${hosts.slice(0, 2).join(", ")} and ${hosts.length - 2} more`;
}

/** A row's second line: the username, or the site when there's none. */
export function subtitle(s: LoginSummary): string {
  return s.username || sitesText(s.origins);
}

/** The letter in a login's badge: its title's first letter or digit. */
export function badge(s: Pick<LoginSummary, "title">): string {
  const m = /[\p{L}\p{N}]/u.exec(s.title);
  return m ? m[0].toUpperCase() : "?";
}

/** The logins whose title, sites or username hold every word of `query`, in the vault's order (by title). */
export function listed(all: readonly LoginSummary[], query: string): LoginSummary[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return [...all];
  return all.filter((s) => {
    const hay = [s.title, s.username, ...s.origins.map(hostOf)].join(" ").toLowerCase();
    return words.every((w) => hay.includes(w));
  });
}

/** The edit form's fields, as typed. Sites are one per line. */
export interface Draft {
  title: string;
  sites: string;
  username: string;
  password: string;
  notes: string;
}

export function emptyDraft(): Draft {
  return { title: "", sites: "", username: "", password: "", notes: "" };
}

export function draftOf(l: SavedLogin): Draft {
  return {
    title: l.title,
    sites: l.origins.join("\n"),
    username: l.username,
    password: l.password,
    notes: l.notes ?? "",
  };
}

/**
 * A site as typed (`bsky.app`, `https://bsky.app/login`) as an address the vault
 * takes: `https://` in front when there's no scheme. Null if it isn't one.
 */
export function siteOf(typed: string): string | null {
  const t = typed.trim();
  if (t === "") return null;
  const m = /^([a-z][a-z0-9+.-]*):\/\/(.*)$/i.exec(t);
  const scheme = (m ? m[1]! : "https").toLowerCase();
  const rest = m ? m[2]! : t;
  const defaultPort = scheme === "https" ? "443" : scheme === "http" ? "80" : null;
  if (!defaultPort) return null;
  const authority = rest.split(/[/?#]/)[0] ?? "";
  if (authority === "" || authority.includes("@")) return null;
  // An IPv6 literal's colons are inside its brackets.
  const pm = /^(.*?)(?::(\d*))?$/.exec(authority);
  let host = authority;
  let port: string | undefined;
  if (authority.startsWith("[")) {
    const close = authority.indexOf("]");
    if (close < 0) return null;
    host = authority.slice(0, close + 1);
    const after = authority.slice(close + 1);
    if (after !== "" && !/^:\d*$/.test(after)) return null;
    port = after.slice(1) || undefined;
  } else if (pm) {
    host = pm[1]!;
    port = pm[2] || undefined;
  }
  host = host.toLowerCase().replace(/\.$/, "");
  if (!/^(\[[0-9a-f:.]+\]|[a-z0-9._-]+)$/.test(host)) return null;
  if (port === undefined || port === defaultPort) return `${scheme}://${host}`;
  const n = Number(port);
  if (!Number.isInteger(n) || n < 1 || n > 65535) return null;
  return `${scheme}://${host}:${n}`;
}

/** The `put` for a draft (of login `id`, or a new one), or what's wrong with it. */
export function putOf(d: Draft, id: string | null): { params: PutLoginParams } | { problem: string } {
  const lines = d.sites.split(/[\n,]/).map((s) => s.trim()).filter(Boolean);
  const origins: string[] = [];
  for (const line of lines) {
    const o = siteOf(line);
    if (!o) return { problem: `“${line}” isn't a website address.` };
    if (!origins.includes(o)) origins.push(o);
  }
  if (d.password === "") return { problem: "A login needs a password." };
  if (d.title.trim() === "" && origins.length === 0 && d.username.trim() === "") {
    return { problem: "Give it a name, a website or a username." };
  }
  const params: PutLoginParams = {
    title: d.title.trim(),
    origins,
    username: d.username.trim(),
    password: d.password,
    notes: d.notes,
  };
  if (id) params.id = id;
  return { params };
}

/** The `put` that brings back a deleted login (as a new one). */
export function restoreOf(l: SavedLogin): PutLoginParams {
  const p: PutLoginParams = { title: l.title, origins: l.origins, username: l.username, password: l.password, notes: l.notes ?? "" };
  if (l.otp) p.otp = l.otp;
  return p;
}

/** Bullets standing in for a password, one per character up to 16. */
export function hidden(password: string): string {
  return "•".repeat(Math.min(Math.max([...password].length, 8), 16));
}

/** When a login was last changed or used, in words, for the detail view. */
export function whenText(ms: number | null | undefined, now: number): string {
  if (!ms) return "never";
  const d = new Date(ms);
  const days = Math.floor((now - ms) / 86_400_000);
  if (days < 1 && new Date(now).toDateString() === d.toDateString()) return "today";
  if (days < 2) return "yesterday";
  if (days < 30) return `${days} days ago`;
  return d.toLocaleDateString("en-US", { year: "numeric", month: "short", day: "numeric" });
}
