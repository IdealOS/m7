// What's in a drive or share: a tree table (Name, Type, Size, Modified) whose
// folders open in place, each fetched from importd when it's first opened.
// Tick files or folders to import them, or import the row chosen, or the whole
// thing. Progress shows as it goes, and a finished import can be taken back in
// one step: it's one change set.

import {
  button,
  checkbox,
  effect,
  hstack,
  icon,
  label,
  loadChildren,
  onCleanup,
  progressBar,
  request,
  signal,
  stream,
  treeModel,
  treeTable,
  untrack,
  vstack,
  type BrowseResult,
  type Entry,
  type ImportStatus,
  type Source,
  type UiNode,
} from "@idealos/sdk";
import { fileType, iconOf, importable, inside, modifiedText, progress, sizeText } from "./places.ts";
import { countText } from "../../../sdk/src/count.ts";

const IMPORT = "import";
/** Opening a big folder or starting a big import can take a while over the network. */
const SLOW = { timeoutMs: 120_000 };
const ROW = 26;

/** A row: an entry and where it is in the source. */
interface Item {
  path: string;
  entry: Entry;
}

export interface ListingProps {
  /** What to list: null shows nothing. */
  source: () => Source | null;
  /** What the source is called, above the table: "Music on Joshua's MacBook Air". */
  title: () => string;
  hidden: () => boolean;
}

export function listing(props: ListingProps): UiNode {
  const [top, setTop] = signal<Item[]>([]);
  const [message, setMessage] = signal("");
  const [ticked, setTicked] = signal<ReadonlySet<string>>(new Set());
  const [selected, setSelected] = signal<Item | undefined>(undefined);
  const [status, setStatus] = signal<ImportStatus | null>(null);
  const [undone, setUndone] = signal(false);

  const browse = async (src: Source, path: string): Promise<Item[]> => {
    const r = await request<BrowseResult>(IMPORT, "browse", { source: src, path }, SLOW);
    return r.entries.map((entry) => ({ path: inside(path, entry.name), entry }));
  };
  const children = loadChildren<Item>(
    (i) => i.path,
    (i) => {
      const src = untrack(props.source);
      return src ? browse(src, i.path) : Promise.resolve([]);
    },
  );
  const tree = treeModel<Item>({
    roots: top,
    key: (i) => i.path,
    hasChildren: (i) => i.entry.kind === "folder",
    children,
  });

  // A new source starts closed, with nothing ticked.
  let asked = 0;
  effect(() => {
    const src = props.source();
    untrack(() => {
      const n = ++asked;
      tree.collapseAll();
      children.forget();
      setTop([]);
      setTicked(new Set<string>());
      setSelected(undefined);
      if (!src) return setMessage("");
      setMessage("Opening…");
      browse(src, "").then(
        (items) => {
          if (n !== asked) return;
          setTop(items);
          setMessage(items.length === 0 ? "This is empty." : "");
        },
        (e: Error) => n === asked && setMessage(e.message),
      );
    });
  });

  const tick = (path: string, on: boolean) =>
    setTicked((t) => {
      const next = new Set(t);
      if (on) next.add(path);
      else next.delete(path);
      return next;
    });

  // Follow the import (one may be running already: started earlier, or from
  // osctl): importd tells each change as it happens.
  const stopWatching = stream<ImportStatus>(
    IMPORT,
    "watch",
    null,
    (s) => setStatus(s),
    (e) => e && setMessage(e.message),
  );
  onCleanup(stopWatching);

  /** What Import takes: the ticked rows, else the chosen one, else everything. */
  const what = (): string[] => {
    if (ticked().size > 0) return [...ticked()];
    const s = selected();
    return s ? [s.path] : [""];
  };
  const importLabel = () => {
    if (status()?.running) return "Importing…";
    if (ticked().size > 0) return `Import ${ticked().size} ticked`;
    const s = selected();
    return s ? `Import “${s.entry.name}”` : "Import everything";
  };
  const start = async () => {
    const src = props.source();
    if (!src || status()?.running) return;
    try {
      setUndone(false);
      setStatus(await request<ImportStatus>(IMPORT, "import", { source: src, paths: what() }, SLOW));
    } catch (e) {
      setMessage((e as Error).message);
    }
  };
  const undo = async () => {
    const set = status()?.change_set;
    if (set === undefined) return;
    try {
      await request(IMPORT, "undo", { change_set: set });
      setUndone(true);
    } catch (e) {
      setMessage((e as Error).message);
    }
  };

  const now = Date.now();
  const muted = (i: () => Item | undefined) => (i() && !importable(i()!.entry) ? "$muted" : "$text");
  return vstack(
    { grow: 1, hidden: props.hidden },
    hstack(
      { gap: 8, align: "center", padding: [10, 12] },
      label({ text: props.title, weight: "bold", size: 16, grow: 1, truncate: true }),
      label({ text: () => countText(top().length, "item", "items"), color: "$muted", size: 12 }),
    ),
    hstack({ padding: [0, 12, 8, 12], hidden: () => !message() }, label({ text: message, color: "$muted", grow: 1 })),
    treeTable(
      {
        tree,
        rowHeight: ROW,
        grow: 1,
        columns: [
          { key: "name", title: "Name", width: 220, grow: 1 },
          { key: "type", title: "Type", width: 130 },
          { key: "size", title: "Size", width: 80, align: "right" },
          { key: "modified", title: "Modified", width: 120 },
        ],
        onSelect: (_, item) => setSelected(item),
      },
      (i) => [
        hstack(
          { gap: 6, align: "center", grow: 1 },
          checkbox({ checked: () => (i() ? ticked().has(i()!.path) : false), onChange: (on) => i() && tick(i()!.path, on) }),
          icon({ name: () => (i() ? iconOf(i()!.entry) : ""), color: () => (i()?.entry.kind === "folder" ? "$accent" : "$muted") }),
          label({ text: () => i()?.entry.name ?? "", color: () => muted(i), truncate: true, grow: 1 }),
        ),
        label({ text: () => (i() ? fileType(i()!.entry) : ""), color: "$muted", size: 13, truncate: true }),
        label({ text: () => (i() ? sizeText(i()!.entry) : ""), color: "$muted", size: 13, align: "right" }),
        label({ text: () => (i() ? modifiedText(i()!.entry.modified, now) : ""), color: "$muted", size: 13 }),
      ],
    ),
    // While it runs: how many files, and how much of the one under way has
    // been read (a big video over the network takes a while).
    progressBar({
      value: () => (status()?.running ? (status()!.progress ?? null) : null),
      noun: "files",
      padding: [8, 12, 0, 12],
      hidden: () => status()?.running !== true,
    }),
    hstack(
      { gap: 8, align: "center", padding: [8, 12] },
      button({ label: importLabel, class: "primary", onClick: () => void start() }),
      label({
        text: () => (undone() ? "Import undone." : status() ? progress(status()!) : ""),
        grow: 1,
        size: 13,
        truncate: true,
      }),
      button({
        label: "Undo import",
        hidden: () => status()?.running === true || undone() || status()?.change_set === undefined,
        onClick: () => void undo(),
      }),
    ),
  );
}
