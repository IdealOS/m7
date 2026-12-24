// The Printers section's wording, apart from the widgets so it can be tested.

import type { PrinterDetails, PrinterInfo, PrintersResult, PrintJob } from "@idealos/sdk";
import { countText } from "../../../sdk/src/count.ts";

/** What a printer said when asked about itself, if it answered. */
export type Checked = PrinterDetails | "unreachable";

/** A line about the search. */
export function summary(found: PrintersResult | null, looking: boolean, locale?: string): string {
  if (looking) return "Looking for printers…";
  const n = found?.printers.length ?? 0;
  return n === 0 ? "No printers found on this network." : `${countText(n, "printer", "printers", locale)} found.`;
}

/** The default printer, when it's not on the network. */
export function missingLine(found: PrintersResult | null): string {
  const p = found?.missingDefault;
  return p ? `The default printer, ${p.name}, isn't on this network now, or is switched off.` : "";
}

/** What a printer is: its model, where it stands, and what it can do. */
export function aboutLine(p: PrinterInfo): string {
  const model = p.model && p.model !== p.name ? p.model : "";
  const color = p.color == null ? "" : p.color ? "Colour" : "Black and white";
  return [model, p.place, color, p.duplex ? "Two-sided" : ""].filter(Boolean).join(" · ");
}

/** How a printer is, and whether that's bad news. */
export function stateLine(p: PrinterInfo, checked: Checked | undefined): { text: string; bad: boolean } {
  if (!p.usable) return { text: "This printer can't be used: it doesn't take a format this device can send.", bad: false };
  if (checked === undefined) return { text: "Checking…", bad: false };
  if (checked === "unreachable") return { text: "It isn't answering. Is it switched on?", bad: true };
  const problems = checked.problems.map((s, i) => (i === 0 ? s.charAt(0).toUpperCase() + s.slice(1) : s)).join(", ");
  if (checked.stopped) return { text: problems ? `Stopped: ${checked.problems.join(", ")}` : "Stopped", bad: true };
  return problems ? { text: problems, bad: false } : { text: "Ready", bad: false };
}

/** The jobs to list: those going on, and the last few that failed. */
export function jobsShown(jobs: PrintJob[]): PrintJob[] {
  const failed = jobs.filter((j) => j.state === "failed").slice(-3);
  return jobs.filter((j) => failed.includes(j) || !["done", "cancelled", "failed"].includes(j.state));
}
