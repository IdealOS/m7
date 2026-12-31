// The Editor's windows, apart from the widgets so it can be tested: where a
// document opened in the app goes, and the open windows as they're kept between
// runs (a Setting), so they come back after a restart.

/** The Setting that keeps the open windows. */
export const SAVED_WINDOWS = "org.moxon-os.editor.windows";

/** No more windows than this come back. */
const MOST_SAVED = 20;

/** A window as it's kept: the document it shows, if any. */
export interface SavedWindow {
  doc: string | null;
}

/** The windows kept in the Setting's `value`, checked: anything that isn't
 * one is left out, as are repeats of a document. */
export function parseSaved(value: unknown): SavedWindow[] {
  if (!Array.isArray(value)) return [];
  const seen = new Set<string>();
  const out: SavedWindow[] = [];
  for (const v of value) {
    const doc = (v as { doc?: unknown } | null)?.doc;
    if (typeof doc === "string" && doc !== "") {
      if (seen.has(doc)) continue;
      seen.add(doc);
      out.push({ doc });
    } else if (doc === null) out.push({ doc: null });
    if (out.length === MOST_SAVED) break;
  }
  return out;
}

/** An open window, as routing sees it. */
export interface OpenWindow<K> {
  key: K;
  /** The document it shows. */
  doc: string | null;
  /** Whether it may take a document opened in the app instead of a new window
   * opening: it shows none, or only the one it chose for itself on opening. */
  claimable: boolean;
}

/** Where document `doc`, opened in the app, goes: to the front if a window
 * shows it already, into a window that can take it, or a new window. */
export type Route<K> = { to: "raise"; key: K } | { to: "show"; key: K } | { to: "new" };

export function routeOpen<K>(windows: readonly OpenWindow<K>[], doc: string): Route<K> {
  const showing = windows.find((w) => w.doc === doc);
  if (showing) return { to: "raise", key: showing.key };
  const free = windows.find((w) => w.claimable);
  return free ? { to: "show", key: free.key } : { to: "new" };
}
