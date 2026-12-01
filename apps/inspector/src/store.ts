// The Inspector's state and its requests to the compositor: which window and
// node are chosen, that window's tree (fetched again every second, so it follows
// the app), and the edits, resets and picks made on it.

import {
  memo,
  request,
  signal,
  stream,
  type InspectNode,
  type InspectPicked,
  type InspectTreeResult,
  type InspectWindow,
  type InspectWindowsResult,
  type RequestError,
} from "@idealos/sdk";
import { find, others, parseValue, pickWindow, rows, type Row } from "./model.ts";

/** Equal when they'd look the same: answers fetched again often are, and change nothing. */
const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

export interface Store {
  /** The windows to inspect, frontmost first (not the Inspector's own). */
  windows: () => InspectWindow[];
  window: () => number | undefined;
  rows: () => Row[];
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
}

export function createStore(): Store {
  const [all, setAll] = signal<InspectWindow[]>([], same);
  const [own, setOwn] = signal<number | undefined>(undefined);
  const [window, setWindow] = signal<number | undefined>(undefined);
  const [tree, setTree] = signal<InspectTreeResult | null>(null, same);
  const [selected, setSelected] = signal<number | undefined>(undefined);
  const [error, setError] = signal("");
  const [picking, setPicking] = signal(false);
  const windows = memo(() => others(all(), own()), same);
  const treeRows = memo(() => {
    const t = tree();
    return t ? rows(t.root) : [];
  }, same);
  const node = memo(() => {
    const t = tree();
    const id = selected();
    return t && id !== undefined ? find(t.root, id) : undefined;
  }, same);
  let stopPick: (() => void) | null = null;
  let fetching = false;

  const message = (e: unknown) => (e as RequestError).message ?? String(e);

  async function refresh() {
    if (fetching) return;
    fetching = true;
    try {
      const r = await request<InspectWindowsResult>("compositor", "inspect_windows");
      setAll(r.windows);
      const w = pickWindow(windows(), window());
      if (w !== window()) {
        setWindow(w);
        setSelected(undefined);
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
    window,
    rows: treeRows,
    node,
    selected,
    error,
    picking,
    setOwn: (w) => {
      setOwn(w);
      void refresh();
    },
    chooseWindow: (w) => {
      setWindow(w);
      setSelected(undefined);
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
