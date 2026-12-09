// The Inspector's state and its requests to the compositor: which window and
// node are chosen, that window's tree (fetched again every second, so it follows
// the app), and the edits, resets and picks made on it, and saving those edits
// to the app's source through devd, when it's there (on a Mac's desktop).

import {
  BROKER,
  DEV_SERVICE,
  memo,
  request,
  signal,
  stream,
  type InspectBackgroundResult,
  type InspectNode,
  type InspectPicked,
  type InspectTreeResult,
  type InspectWindow,
  type InspectWindowsResult,
  type ListResult,
  type RequestError,
  type UiSaveParams,
  type UiSaveResult,
} from "@idealos/sdk";
import { ancestors, find, items, others, parseValue, pickWindow, type Item } from "./model.ts";

/** Equal when they'd look the same: answers fetched again often are, and change nothing. */
const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

export interface Store {
  /** The windows to inspect, frontmost first (not the Inspector's own). */
  windows: () => InspectWindow[];
  /** The desktop background and what animating it costs, fetched with the windows. */
  background: () => InspectBackgroundResult | null;
  window: () => number | undefined;
  /** The chosen window's tree, or null before it's fetched (or with no window). */
  root: () => Item | null;
  /** The nodes the chosen one is inside of, outermost first: opened to show it. */
  ancestors: () => number[];
  /** The chosen node, as the compositor last described it. */
  node: () => InspectNode | undefined;
  selected: () => number | undefined;
  /** What went wrong last, until the next edit works. */
  error: () => string;
  picking: () => boolean;
  /** The Inspector's own window, once it's open, to leave out. */
  setOwn: (window: number) => void;
  chooseWindow: (window: number | undefined) => void;
  select: (node: number) => void;
  refresh: () => Promise<void>;
  /** Set prop `key` of the chosen node from what was typed in its field. */
  setProp: (key: string, text: string) => Promise<void>;
  /** Put back the app's own value of `key` on the chosen node. */
  reset: (key: string) => Promise<void>;
  /** Put back everything changed in the window. */
  resetAll: () => Promise<void>;
  /** Start picking a node on screen, or stop. */
  togglePick: () => void;
  /**
   * Box node `node` of window `window` on screen, so it can be found in the
   * app; undefined for either takes the box off.
   */
  highlight: (window: number | undefined, node: number | undefined) => void;
  /** devd is on the bus, so the window's edits can be saved to its app's source. */
  canSave: () => boolean;
  /** A save or preview is under way. */
  saving: () => boolean;
  /** What the last save or preview did, until it's dismissed or the window changes. */
  saved: () => UiSaveResult | null;
  /** Write the chosen window's edits into its app's source; with `dryRun`, only say what would be. */
  save: (dryRun: boolean) => Promise<void>;
  dismissSaved: () => void;
}

export function createStore(): Store {
  const [all, setAll] = signal<InspectWindow[]>([], same);
  const [own, setOwn] = signal<number | undefined>(undefined);
  const [window, setWindow] = signal<number | undefined>(undefined);
  const [tree, setTree] = signal<InspectTreeResult | null>(null, same);
  const [background, setBackground] = signal<InspectBackgroundResult | null>(null, same);
  const [selected, setSelected] = signal<number | undefined>(undefined);
  const [error, setError] = signal("");
  const [picking, setPicking] = signal(false);
  const [canSave, setCanSave] = signal(false);
  const [saving, setSaving] = signal(false);
  const [saved, setSaved] = signal<UiSaveResult | null>(null);
  const windows = memo(() => others(all(), own()), same);
  const root = memo(() => {
    const t = tree();
    return t ? items(t.root) : null;
  }, same);
  const above = memo(() => {
    const t = tree();
    const id = selected();
    return (t && id !== undefined && ancestors(t.root, id)) || [];
  }, same);
  const node = memo(() => {
    const t = tree();
    const id = selected();
    return t && id !== undefined ? find(t.root, id) : undefined;
  }, same);
  let stopPick: (() => void) | null = null;
  let stopHighlight: (() => void) | null = null;
  let fetching = false;

  const message = (e: unknown) => (e as RequestError).message ?? String(e);

  /** Whether devd is there: asked of the broker, which answers any app. */
  async function lookForDev() {
    try {
      const r = await request<ListResult>(BROKER, "list");
      setCanSave(DEV_SERVICE in r.services);
    } catch {
      setCanSave(false);
    }
  }

  async function save(dryRun: boolean) {
    const w = window();
    if (w === undefined || saving()) return;
    setSaving(true);
    setSaved(null);
    try {
      const params: UiSaveParams = { window: w, dry_run: dryRun };
      setSaved(await request<UiSaveResult>(DEV_SERVICE, "ui_save", params));
      setError("");
    } catch (e) {
      setError(`Couldn't save: ${message(e)}`);
      // devd went away (the desktop it ran in is gone): stop offering to save.
      if ((e as RequestError).code === "no_such_service") setCanSave(false);
    } finally {
      setSaving(false);
    }
  }

  async function refresh() {
    if (fetching) return;
    fetching = true;
    try {
      const r = await request<InspectWindowsResult>("compositor", "inspect_windows");
      // Not the chosen window's, so it's fetched whichever window that is. An
      // older compositor has no such method: the line just stays hidden.
      setBackground(await request<InspectBackgroundResult>("compositor", "inspect_background").catch(() => null));
      setAll(r.windows);
      const w = pickWindow(windows(), window());
      if (w !== window()) {
        setWindow(w);
        setSelected(undefined);
        setSaved(null);
      }
      setTree(w === undefined ? null : await request<InspectTreeResult>("compositor", "inspect_tree", { window: w }));
    } catch (e) {
      setError(message(e));
    } finally {
      fetching = false;
    }
  }

  /** Send `method` with `params` for the chosen window, then show what it did. */
  async function edit(method: string, params: Record<string, unknown>) {
    const w = window();
    if (w === undefined) return;
    try {
      await request("compositor", method, { window: w, ...params });
      setError("");
    } catch (e) {
      setError(message(e));
    }
    await refresh();
  }

  return {
    windows,
    background,
    window,
    root,
    ancestors: above,
    node,
    selected,
    error,
    picking,
    setOwn: (w) => {
      setOwn(w);
      void lookForDev();
      void refresh();
    },
    chooseWindow: (w) => {
      setWindow(w);
      setSelected(undefined);
      setSaved(null);
      void refresh();
    },
    select: (id) => setSelected(id),
    refresh,
    setProp: async (key, text) => {
      const id = selected();
      if (id !== undefined) await edit("inspect_set", { node: id, props: { [key]: parseValue(key, text) } });
    },
    reset: async (key) => {
      const id = selected();
      if (id !== undefined) await edit("inspect_reset", { node: id, props: [key] });
    },
    resetAll: () => edit("inspect_reset", {}),
    canSave,
    saving,
    saved,
    save,
    dismissSaved: () => setSaved(null),
    highlight: (w, n) => {
      stopHighlight?.();
      stopHighlight = null;
      if (w === undefined || n === undefined) return;
      // Open while the node is chosen; the compositor ends it if the window
      // closes. An older compositor has no such method, and a node gone since
      // the tree was fetched can't be boxed: neither is worth an error line.
      const stop = stream<null>("compositor", "inspect_highlight", { window: w, node: n }, () => {}, () => {
        if (stopHighlight === stop) stopHighlight = null;
      });
      stopHighlight = stop;
    },
    togglePick: () => {
      if (stopPick) {
        stopPick();
        stopPick = null;
        setPicking(false);
        return;
      }
      setPicking(true);
      stopPick = stream<InspectPicked>(
        "compositor",
        "inspect_pick",
        null,
        (p) => {
          setWindow(p.window);
          setSelected(p.node);
          void refresh();
        },
        (e) => {
          stopPick = null;
          setPicking(false);
          if (e) setError(e.message);
        },
      );
    },
  };
}
