// The Backup section's restore points, in words. The UI is in main.ts
// (restorePointsPart).

import type { WentBack } from "@idealos/sdk";
import { countText } from "../../../sdk/src/count.ts";

/** Points listed before "Show all" is pressed. */
export const FIRST_POINTS = 5;

/** What going back did, `at` being the point's time in words. */
export function wentBackLine(w: WentBack, at: string): string {
  const did = [
    w.changed > 0 ? `${countText(w.changed, "document", "documents")} put back as ${w.changed === 1 ? "it was" : "they were"}` : "",
    w.brought_back > 0 ? `${countText(w.brought_back, "document", "documents")} brought back` : "",
    w.deleted > 0 ? `${countText(w.deleted, "document", "documents")} replaced` : "",
  ].filter((s) => s !== "");
  const p = w.passwords;
  const passwords = p?.problem ? ` ${p.problem}` : p && p.brought_back > 0 ? ` ${countText(p.brought_back, "saved password", "saved passwords")} brought back.` : "";
  return (did.length ? `Went back to ${at}: ${did.join(", ")}.` : `Nothing has changed since ${at}.`) + passwords;
}
