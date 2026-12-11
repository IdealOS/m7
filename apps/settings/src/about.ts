// The About section's lines, apart from the widgets so they can be tested: a
// build stamp (the branch and commit a program was built from), and a display.

import type { BinaryInfo, BuildStamp, DisplayInfo, Sort } from "@idealos/sdk";
import { dateTimeText } from "../../../sdk/src/date.ts";

/** `main @ 1063a22ef8`: the branch and commit, or what of them is known. */
export function builtFrom(stamp: BuildStamp | null | undefined): string {
  if (!stamp || (stamp.branch === "" && stamp.commit === "")) return "build not known";
  if (stamp.commit === "") return stamp.branch;
  return stamp.branch === "" ? stamp.commit : `${stamp.branch} @ ${stamp.commit}`;
}

/** The system's own build, in a line: `Built from main @ 1063a22ef8, committed 2026-12-08 20:30`. */
export function stampLine(stamp: BuildStamp): string {
  const from = builtFrom(stamp);
  if (from === "build not known") return "";
  const when = stamp.committed > 0 ? `, committed ${dateTimeText(stamp.committed)}` : "";
  return `Built from ${from}${when}`;
}

/** `HDMI-A-1: DELL U2720Q, 3840x2160`. */
export function displayLine(d: DisplayInfo): string {
  const parts = [d.name, d.mode].filter((p): p is string => typeof p === "string" && p !== "");
  return `${d.connector}: ${parts.length ? parts.join(", ") : "connected"}`;
}

/** The programs sorted as the table is: by name, what they were built from,
 * when, or size; as they come (the system's order) unsorted. */
export function sortPrograms(list: readonly BinaryInfo[], sort: Sort | undefined): BinaryInfo[] {
  const out = list.slice();
  if (!sort) return out;
  const key = (b: BinaryInfo): string | number => {
    switch (sort.key) {
      case "from":
        return builtFrom(b.build);
      case "built":
        return b.modified ?? 0;
      case "size":
        return b.bytes ?? 0;
      default:
        return b.name;
    }
  };
  out.sort((a, b) => {
    const [x, y] = [key(a), key(b)];
    const c = typeof x === "number" && typeof y === "number" ? x - y : String(x).localeCompare(String(y));
    return sort.dir === "asc" ? c : -c;
  });
  return out;
}
