// What an import would do, or did, in words. Apart from the window so the tests
// can run it in Node.

import type { ImportedLogins } from "@idealos/sdk";
import { countText } from "../../../sdk/src/count.ts";
import type { Export } from "./exports.ts";

const passwords = (n: number) => countText(n, "password", "passwords");

/** The first few of `titles`, and how many more. */
function named(titles: readonly string[]): string {
  const shown = titles.slice(0, 3).join(", ");
  return titles.length > 3 ? `${shown} and ${titles.length - 3} more` : shown;
}

/** What importing would do, a line for each kind there is (five at most). */
export function planLines(would: ImportedLogins, replace: boolean): string[] {
  const out = [];
  if (would.added > 0) out.push(`${passwords(would.added)} to add.`);
  if (would.updated > 0) out.push(`${passwords(would.updated)} to update: newer in the file, or with details missing here.`);
  const stay = would.same + would.older.length;
  if (stay > 0) out.push(`${passwords(stay)} here already${would.older.length > 0 ? `, ${would.older.length} of them changed here since` : ""}.`);
  if (would.unsure.length > 0) {
    const what = replace ? "The file's will replace yours" : "Yours will stay";
    out.push(`${passwords(would.unsure.length)} different here, and the file doesn't say which is newer: ${named(would.unsure)}. ${what}.`);
  }
  if (would.refused.length > 0) out.push(`${passwords(would.refused.length)} can't be imported: ${named(would.refused.map((r) => `${r.title} (${r.why})`))}.`);
  return out.length > 0 ? out : ["There are no passwords in this file."];
}

/** What in the file isn't a password and is passed over; "" if nothing. */
export function leftOutText(e: Export): string {
  const parts = [];
  if (e.noPassword > 0) parts.push(`${countText(e.noPassword, "login", "logins")} with no password (a passkey, perhaps)`);
  if (e.notLogins > 0) parts.push(`${countText(e.notLogins, "item", "items")} that ${e.notLogins === 1 ? "isn't a login" : "aren't logins"}`);
  return parts.length > 0 ? `Left out: ${parts.join(", and ")}.` : "";
}

/** What an import did. */
export function resultText(did: ImportedLogins): string {
  const parts = [`${passwords(did.added)} added`];
  if (did.updated > 0) parts.push(`${did.updated} updated`);
  if (did.refused.length > 0) parts.push(`${did.refused.length} couldn't be imported`);
  return `${parts.join(", ")}.`;
}

/** What an export made at `at` is called. The time keeps two of a day apart. */
export function exportName(at: Date): string {
  const two = (n: number) => String(n).padStart(2, "0");
  const day = `${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())}`;
  return `IdealOS Passwords ${day} ${two(at.getHours())}${two(at.getMinutes())}${two(at.getSeconds())}.csv`;
}
