// Saved passwords for the page shown: what the key button in the toolbar offers.
// browser-host asks the vault (`page.logins`) and fills the form (`page.fill`),
// so Web sees titles and usernames, never a password. Kept apart from the window
// so it can be tested on its own.

import type { PageLogins } from "@idealos/sdk";

/** The key menu's item that asks for the vault's passphrase. */
export const UNLOCK = "Unlock Passwords…";

/** What the key button offers for a page, or null to hide it. */
export interface KeyMenu {
  /** The menu's items, in order. */
  options: string[];
  /** The login each item fills, by item; the unlock item has none. */
  logins: Map<string, string>;
}

/**
 * The key button's menu: the saved logins for the page's site, each as its
 * username (and title, where two share one), or an unlock item when the vault
 * is locked and the page has a form to fill. Null when there's nothing to offer.
 */
export function keyMenu(found: PageLogins | null): KeyMenu | null {
  if (!found || !found.origin) return null;
  if (found.locked) return found.form ? { options: [UNLOCK], logins: new Map() } : null;
  if (found.logins.length === 0) return null;
  const logins = new Map<string, string>();
  for (const l of found.logins) {
    const base = l.username ? `${l.username} (${l.title})` : l.title;
    let label = base;
    for (let n = 2; logins.has(label); n++) label = `${base} ${n}`;
    logins.set(label, l.id);
  }
  return { options: [...logins.keys()], logins };
}

/** What to say after a fill put `fields` fields in. Empty when it went well. */
export function filledText(fields: number): string {
  return fields > 0 ? "" : "This page has no sign-in form to fill.";
}

/** Whether a page's address is plain http, where a password can be read on the way. */
export function insecure(found: PageLogins | null): boolean {
  return !!found?.origin?.startsWith("http://");
}
