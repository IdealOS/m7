// A tree table: a `table` whose rows open and close to show their children,
// indented under them. Only the rows on screen get nodes (it's a virtual list),
// and a row's children are asked for only when it's opened, so a tree of any
// size costs what's open of it, and what's closed is never read or fetched.
//
//   const tree = treeModel({
//     roots: () => folders(),
//     key: (f) => f.path,
//     hasChildren: (f) => f.isFolder,
//     children: (f) => f.entries,          // or loadChildren(...) to fetch them
//   });
//   treeTable({ tree, columns, rowHeight: 24 }, (f) => [label({ text: () => f()?.name ?? "" }), ...]);
//
// The keyboard works as in other trees: Up and Down move, Right opens a row (or
// goes to its first child), Left closes it (or goes to its parent), Enter and
// a double-click open and close it.

import { effect, memo, signal, untrack } from "./signals.ts";
import { DISCLOSURE, disclosure, hstack, label, listControl, table, type Column, type Prop, type TableProps, type UiNode } from "./ui.ts";

/** A row's children: the items, or why there aren't any yet. */
export type Children<T> = readonly T[] | { state: "loading" } | { state: "failed"; message: string };

/** Where a tree's rows come from. Its functions may read signals: the rows follow them. */
export interface TreeSource<T> {
  /** The top-level rows. */
  roots: () => readonly T[];
  /** Names the row, uniquely in the whole tree (a path, say): what stays open, and what stays selected. */
  key: (item: T) => string;
  /** Whether the row can open, without reading its children. */
  hasChildren: (item: T) => boolean;
  /** Its children, asked for only while the row is open (`loadChildren` fetches them). */
  children: (item: T) => Children<T>;
}

/** A line of the tree as shown: a row, or the note in place of children not here yet. */
export type TreeRow<T> =
  | { kind: "item"; key: string; item: T; depth: number; parent: number; expandable: boolean; open: boolean }
  | { kind: "loading"; key: string; depth: number; parent: number }
  | { kind: "failed"; key: string; depth: number; parent: number; message: string };

/** The open rows' descendants, flattened in order: what a tree table shows. */
export function flattenTree<T>(source: TreeSource<T>, isOpen: (key: string) => boolean): TreeRow<T>[] {
  const rows: TreeRow<T>[] = [];
  const add = (items: readonly T[], depth: number, parent: number) => {
    for (const item of items) {
      const key = source.key(item);
      const expandable = source.hasChildren(item);
      const open = expandable && isOpen(key);
      const at = rows.length;
      rows.push({ kind: "item", key, item, depth, parent, expandable, open });
      if (!open) continue;
      const children = source.children(item);
      if (isList(children)) add(children, depth + 1, at);
      else if (children.state === "loading") rows.push({ kind: "loading", key: `${key}\0loading`, depth: depth + 1, parent: at });
      else rows.push({ kind: "failed", key: `${key}\0failed`, depth: depth + 1, parent: at, message: children.message });
    }
  };
  add(source.roots(), 0, -1);
  return rows;
}

function isList<T>(c: Children<T>): c is readonly T[] {
  return Array.isArray(c);
}

/** A tree's rows and which of them are open. */
export interface TreeModel<T> {
  /** The rows shown, in order. */
  rows: () => TreeRow<T>[];
  isOpen: (key: string) => boolean;
  setOpen: (key: string, open: boolean) => void;
  toggle: (key: string) => void;
  /** Close every row. */
  collapseAll: () => void;
}

/**
 * The state of a tree table: which rows are open, and the rows that shows. A
 * row stays open by its key while it comes and goes (a document changing
 * under it), so the tree doesn't fold up as the data changes.
 */
export function treeModel<T>(source: TreeSource<T>, options: { open?: readonly string[] } = {}): TreeModel<T> {
  const [open, setOpenKeys] = signal<ReadonlySet<string>>(new Set(options.open ?? []));
  const rows = memo(() => {
    const keys = open();
    return flattenTree(source, (k) => keys.has(k));
  });
  const setOpen = (key: string, on: boolean) =>
    setOpenKeys((keys) => {
      if (keys.has(key) === on) return keys;
      const next = new Set(keys);
      if (on) next.add(key);
      else next.delete(key);
      return next;
    });
  return {
    rows,
    isOpen: (key) => open().has(key),
    setOpen,
    toggle: (key) => setOpen(key, !untrack(open).has(key)),
    collapseAll: () => setOpenKeys(new Set()),
  };
}

/**
 * Children fetched from elsewhere, for `TreeSource.children`: `load` is called
 * the first time a row opens, the row shows "Loading…" until it answers, and
 * its answer is kept. `forget` drops it (one row's by
 * key, those a function picks, or all), to fetch again next time; `refresh`
 * fetches it again now, with the old children shown until the new ones come.
 */
export function loadChildren<T>(
  key: (item: T) => string,
  load: (item: T) => Promise<readonly T[]>,
): ((item: T) => Children<T>) & { forget: (which?: string | ((key: string) => boolean)) => void; refresh: (item: T) => Promise<void> } {
  const known = new Map<string, Children<T>>();
  // The latest refresh of each row: an earlier one's answer is dropped.
  const refreshing = new Map<string, object>();
  // Bumped as answers come in, so the rows that asked are made again.
  const [version, setVersion] = signal(0);
  const children = (item: T): Children<T> => {
    version();
    const k = key(item);
    const had = known.get(k);
    if (had) return had;
    const loading: Children<T> = { state: "loading" };
    known.set(k, loading);
    const settle = (c: Children<T>) => {
      if (known.get(k) !== loading) return; // forgotten meanwhile
      known.set(k, c);
      setVersion((v) => v + 1);
    };
    load(item).then(
      (items) => settle(items),
      (e: unknown) => settle({ state: "failed", message: e instanceof Error ? e.message : String(e) }),
    );
    return loading;
  };
  return Object.assign(children, {
    forget: (which?: string | ((key: string) => boolean)) => {
      const gone = typeof which === "function" ? which : (k: string) => which === undefined || k === which;
      for (const map of [known, refreshing]) {
        for (const k of [...map.keys()]) if (gone(k)) map.delete(k);
      }
      setVersion((v) => v + 1);
    },
    refresh: async (item: T) => {
      const k = key(item);
      const mine = {};
      refreshing.set(k, mine);
      let answer: Children<T>;
      try {
        answer = await load(item);
      } catch (e) {
        answer = { state: "failed", message: e instanceof Error ? e.message : String(e) };
      }
      if (refreshing.get(k) !== mine) return; // forgotten or asked again meanwhile
      refreshing.delete(k);
      known.set(k, answer);
      setVersion((v) => v + 1);
    },
  });
}

/** Pixels each level is indented by. */
const INDENT = 16;

export interface TreeTableProps<T>
  extends Omit<
    TableProps,
    "count" | "selectable" | "selected" | "onSelectionChange" | "onActivate" | "columns" | "tree" | "onExpand"
  > {
  /** The rows: a model from `treeModel`, which opens and closes them and loads their children. */
  tree: TreeModel<T>;
  /** The first column holds the tree: its rows are indented, with their open-and-close button. */
  columns: Prop<readonly Column[]>;
  /** The selected row's key, if the app chooses it (the user's choice otherwise). */
  selected?: Prop<string | undefined>;
  /** The user chose a row (or the tree closed over it, choosing its parent). */
  onSelect?: (key: string | undefined, item: T | undefined) => void;
  /** Enter or a double-click on a row that can't open (one that can opens or closes). */
  onActivate?: (item: T) => void;
}

/**
 * A table whose rows open and close. `cells(item)` makes a row's cells, one a
 * column, as a `table` row's; `item()` is undefined while the row shows a note
 * ("Loading…") instead, so give it "" then. The first cell goes in the tree
 * column after the row's indent and button.
 */
export function treeTable<T>(props: TreeTableProps<T>, cells: (item: () => T | undefined) => UiNode[]): UiNode {
  const { tree, selected: chosen, onSelect, onActivate, control: given, ...rest } = props;
  const control = given ?? listControl();
  const [own, setOwn] = signal<string | undefined>(undefined);
  const selectedKey = () => (chosen === undefined ? own() : typeof chosen === "function" ? chosen() : chosen);
  const index = memo(() => new Map(tree.rows().map((r, i) => [r.key, i])));
  // The selected row's index. A note ("Loading…") the selection was on is
  // replaced by the children it stood for: the selection stays where it was,
  // on the first of them, or on their row if it closed.
  const at = memo((): number | undefined => {
    const key = selectedKey();
    if (key === undefined) return undefined;
    const found = index().get(key);
    if (found !== undefined) return found;
    const [parent, note] = key.split("\0");
    const p = note === undefined ? undefined : index().get(parent!);
    if (p === undefined) return undefined;
    const rows = tree.rows();
    return (rows[p + 1]?.depth ?? -1) > rows[p]!.depth ? p + 1 : p;
  });

  const select = (i: number) => {
    const r = untrack(tree.rows)[i];
    setOwn(r?.key);
    onSelect?.(r?.key, r?.kind === "item" ? r.item : undefined);
  };
  // Children came in for the note the selection was on (fetched, so it happens
  // outside any handler): the row that took its place is the one selected now,
  // and the app hears of it.
  effect(() => {
    const key = selectedKey();
    const i = at();
    if (key === undefined || i === undefined || !key.includes("\0") || index().has(key)) return;
    untrack(() => select(i));
  });
  // Closing a row the selection is inside of moves the selection up to it.
  const close = (i: number) => {
    const rows = untrack(tree.rows);
    const r = rows[i];
    if (r?.kind !== "item") return;
    const sel = untrack(at);
    let end = i + 1;
    while (end < rows.length && rows[end]!.depth > r.depth) end++;
    tree.setOpen(r.key, false);
    if (sel !== undefined && sel > i && sel < end) select(i);
  };
  const toggle = (i: number) => {
    const r = untrack(tree.rows)[i];
    if (r?.kind !== "item" || !r.expandable) return;
    if (r.open) close(i);
    else tree.setOpen(r.key, true);
  };
  // Right: open, or step into an open row. Left: close, or step out to the parent.
  const expand = (i: number, open: boolean) => {
    const r = untrack(tree.rows)[i];
    if (!r) return;
    if (r.kind === "item" && r.expandable && r.open !== open) return open ? tree.setOpen(r.key, true) : close(i);
    if (open && r.kind === "item" && r.open) select(i + 1);
    else if (!open && r.parent >= 0) select(r.parent);
  };

  const row = (i: number) => tree.rows()[i];
  const item = (i: number) => {
    const r = row(i);
    return r?.kind === "item" ? r.item : undefined;
  };
  const opens = (i: number) => {
    const r = row(i);
    return r?.kind === "item" && r.expandable;
  };
  const isOpen = (i: number) => {
    const r = row(i);
    return r?.kind === "item" && r.open;
  };
  return table(
    {
      ...rest,
      control,
      tree: true,
      count: () => tree.rows().length,
      selectable: "single",
      selected: () => {
        const i = at();
        return i === undefined ? [] : [i];
      },
      onSelectionChange: (picked) => select(picked[0] ?? -1),
      onActivate: (i) => {
        const r = untrack(tree.rows)[i];
        if (r?.kind !== "item") return;
        if (r.expandable) toggle(i);
        else onActivate?.(r.item);
      },
      onExpand: expand,
    },
    (i) => {
      const [first, ...others] = cells(() => item(i));
      const note = () => {
        const r = row(i);
        return r?.kind === "loading" ? "Loading…" : r?.kind === "failed" ? `Couldn't load it: ${r.message}` : "";
      };
      return hstack(
        { align: "center" },
        hstack(
          { align: "center", gap: 2, padding: () => [0, 0, 0, 4 + (row(i)?.depth ?? 0) * INDENT] },
          disclosure({
            open: () => isOpen(i),
            hidden: () => !opens(i),
            onClick: () => {
              toggle(i);
              select(i);
              control.focus();
            },
          }),
          // Holds the button's place on rows that can't open, so names line up.
          // (`min_w` too, or a name too long for the column squeezes it.)
          hstack({ w: DISCLOSURE, min_w: DISCLOSURE, hidden: () => opens(i) }),
          label({ text: note, color: "$muted", truncate: true, grow: 1, hidden: () => row(i)?.kind === "item" }),
          hstack({ grow: 1, align: "center", hidden: () => row(i)?.kind !== "item" }, ...(first ? [first] : [])),
        ),
        ...others,
      );
    },
  );
}
