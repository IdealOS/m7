// Saved passwords for the page shown: what the key button in the toolbar offers.
// browser-host asks the vault (`page.logins`) and fills the form (`page.fill`),
// so Web sees titles and usernames, never a password. Kept apart from the window
// so it can be tested on its own.

import type { LoginChoice, PageLogins } from "@idealos/sdk";

/** The key menu's item that asks for the vault's passphrase. */
export const UNLOCK = "Unlock Passwords…";

/** What the key button offers for a page, or null to hide it. */
export interface KeyMenu {
  /** The menu's items, in order. */
  options: string[];
  /** The login each item fills, by item; the unlock item has none. */
  logins: Map<string, LoginChoice>;
}

/** A saved login picked for a page at another address of its site, to agree to. */
export interface Asked {
  login: LoginChoice;
  /** The page's origin. */
  origin: string;
}

/**
 * The key button's menu: the saved logins for the page's site, each as its
 * username and title (and where it was saved, if at another address of the
 * site), or an unlock item when the vault is locked and the page has a form to
 * fill. Null when there's nothing to offer.
 */
export function keyMenu(found: PageLogins | null): KeyMenu | null {
  if (!found || !found.origin) return null;
  if (found.locked) return found.form ? { options: [UNLOCK], logins: new Map() } : null;
  if (found.logins.length === 0) return null;
  const logins = new Map<string, LoginChoice>();
  for (const l of found.logins) {
    const name = l.username ? `${l.username} (${l.title})` : l.title;
    const base = l.site ? `${name}, saved for ${placeText(l.site)}` : name;
    let label = base;
    for (let n = 2; logins.has(label); n++) label = `${base} ${n}`;
    logins.set(label, l);
  }
  return { options: [...logins.keys()], logins };
}

/** An origin as people know it: its host, with `http://` kept, as that matters. */
export function placeText(origin: string): string {
  return origin.replace(/^https:\/\//, "");
}

/** What agreeing to `asked` means. */
export function askText(asked: Asked): string {
  const who = asked.login.username ? `The password for ${asked.login.username}` : `“${asked.login.title}”`;
  return `${who} was saved for ${placeText(asked.login.site ?? "")}. This page is ${placeText(asked.origin)}, another address of the same site.`;
}

/** What to say after a fill put `fields` fields in. Empty when it went well. */
export function filledText(fields: number): string {
  return fields > 0 ? "" : "This page has no sign-in form to fill.";
}

/** Whether a page's address is plain http, where a password can be read on the way. */
export function insecure(found: PageLogins | null): boolean {
  return !!found?.origin?.startsWith("http://");
}
