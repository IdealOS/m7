// Matching what's typed against app names, in memory, so each keystroke is
// answered without asking anything else.
//
// A match is scored by how it matches, best first: the whole name, the name's
// start, a word's start, the words' initials ("sl" for Synth Lab), then the
// letters in order from a word's start ("tdo" for Todo), fewer gaps first. Ties go to the
// shorter name, then by name.

export interface AppEntry {
  /** The app's id, such as org.moxon-os.mail. */
  id: string;
  /** Its name, as the Apps menu shows it. */
  name: string;
}

export interface Match {
  app: AppEntry;
  score: number;
}

/** The most results shown. */
export const MAX_RESULTS = 8;

/** How well `typed` matches `name`, or null if it doesn't. Case is ignored. */
export function score(name: string, typed: string): number | null {
  const n = name.toLowerCase();
  const t = typed.trim().toLowerCase().replace(/\s+/g, " ");
  if (!t) return null;
  if (n === t) return 1000;
  if (n.startsWith(t)) return 900 - n.length;
  const words = n.split(/[\s\-_.]+/).filter(Boolean);
  if (words.some((w) => w.startsWith(t))) return 800 - n.length;
  if (t.length >= 2 && words.map((w) => w[0]).join("").startsWith(t)) return 700 - n.length;
  // Letters in order, starting at a word's start: "tdo" finds Todo, but "m"
  // doesn't find Terminal.
  const letters = t.replace(/ /g, "");
  let best: number | null = null;
  let from = 0;
  for (const w of words) {
    const start = n.indexOf(w, from);
    from = start + w.length;
    if (w[0] !== letters[0]) continue;
    const gaps = subsequenceGaps(n.slice(start), letters);
    if (gaps !== null && (best === null || gaps < best)) best = gaps;
  }
  return best === null ? null : 500 - best * 10 - n.length;
}

/** How many letters of `name` lie between `typed`'s letters, found in order
 * (the first as early as possible), or null if they aren't all there. */
function subsequenceGaps(name: string, typed: string): number | null {
  let at = name.indexOf(typed[0] ?? "");
  if (at < 0) return null;
  let gaps = 0;
  for (const c of typed.slice(1)) {
    const next = name.indexOf(c, at + 1);
    if (next < 0) return null;
    gaps += next - at - 1;
    at = next;
  }
  return gaps;
}

/** The apps matching `typed`, best first, at most `max`. */
export function matchApps(apps: readonly AppEntry[], typed: string, max = MAX_RESULTS): Match[] {
  const found: Match[] = [];
  for (const app of apps) {
    const s = score(app.name, typed);
    if (s !== null) found.push({ app, score: s });
  }
  found.sort((a, b) => b.score - a.score || a.app.name.localeCompare(b.app.name));
  return found.slice(0, max);
}

/** The most of a window's actions shown. */
export const MAX_ACTIONS = 5;

/** The actions that can be done now whose labels match `typed`, best first. */
export function matchActions<A extends { label: string; enabled: boolean }>(actions: readonly A[], typed: string, max = MAX_ACTIONS): A[] {
  return actions
    .flatMap((action) => {
      const s = action.enabled ? score(action.label, typed) : null;
      return s === null ? [] : [{ action, s }];
    })
    .sort((a, b) => b.s - a.s || a.action.label.localeCompare(b.action.label))
    .slice(0, max)
    .map((m) => m.action);
}

/** The selection after a move of `by` rows through `count` results, wrapping
 * around; 0 with none. */
export function moved(selected: number, by: number, count: number): number {
  if (count === 0) return 0;
  return (((selected + by) % count) + count) % count;
}

/** App documents' data as entries: those with an id and name, but not the
 * assistant itself. */
export function appEntries(docs: readonly { data: Record<string, unknown> }[], self: string): AppEntry[] {
  const out: AppEntry[] = [];
  for (const d of docs) {
    const { id, name } = d.data;
    if (typeof id === "string" && typeof name === "string" && name && id !== self) out.push({ id, name });
  }
  return out;
}
