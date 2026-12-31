// What's in a drive or share: a tree table (Name, Type, Size, Modified) whose
// folders open in place, each fetched from importd when it's first opened.
// Tick files or folders to import them, or import the row chosen, or the whole
// thing. Progress shows as it goes, and a finished import can be taken back in
// one step: it's one change set. A PDF opens in the Reader (Open, or a
// double-click): importd imports it first, unless it's in already. Copy
// (Command-C, Edit ▸ Copy) puts the ticked files, or the chosen one, on the
// clipboard, each read in by importd, to paste into Mail; sources stay
// read-only, so there's no Cut or Paste here.

import {
  button,
  checkbox,
  effect,
  hstack,
  icon,
  label,
  loadChildren,
  nextSort,
  onCleanup,
  progressBar,
  request,
  setClipboard,
  signal,
  stream,
  treeModel,
  treeTable,
  untrack,
  vstack,
  type AppAction,
  type BrowseResult,
  type ClipFile,
  type CopiedFile,
  type Entry,
  type ImportStatus,
  type Sort,
  type Source,
  type UiNode,
} from "moxonkit";
import { copiedText, copyPaths, failedText, fileType, iconOf, importable, inside, modifiedText, openable, openFailed, progress, sizeText, sortEntries, up } from "./places.ts";
import { countText } from "../../../sdk/src/count.ts";

const IMPORT = "import";
/** Opening a big folder or starting a big import can take a while over the network. */
const SLOW = { timeoutMs: 120_000 };
const ROW = 26;

// The table's context menu. Its items are read before the click chooses a row,
// so they can't name the row.
const RESCAN_FOLDER = "Rescan folder";
const RESCAN_ALL = "Rescan everything";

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

/** The table, what can be asked of it by name, and reading it all again. */
export interface Listing {
  node: UiNode;
  actions: () => AppAction[];
  rescan: () => void;
}

export function listing(props: ListingProps): Listing {
  const [top, setTop] = signal<Item[]>([]);
  // What the listing says for itself ("Opening…", "This is empty.", why it
  // can't be read), and what came of the last thing done. They're apart because
  // an import's end reads the listing again, which mustn't wipe out why it failed.
  const [listed, setListed] = signal("");
  const [message, setMessage] = signal("");
  const [ticked, setTicked] = signal<ReadonlySet<string>>(new Set());
  // The row chosen: its key, and its item unless it's a note ("Loading…").
  const [chosen, setChosen] = signal<{ key?: string; item?: Item }>({});
  const selected = () => chosen().item;
  const [status, setStatus] = signal<ImportStatus | null>(null);
  const [undone, setUndone] = signal(false);
  const [sort, setSort] = signal<Sort>({ key: "name", dir: "asc" });
  const [rescans, setRescans] = signal(0);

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
  // Each folder's items sorted once for each order, not each time a row opens.
  const sorts = new WeakMap<readonly Item[], { by: Sort; items: Item[] }>();
  const sorted = (items: readonly Item[]): Item[] => {
    const by = sort();
    const had = sorts.get(items);
    if (had?.by === by) return had.items;
    const now = { by, items: sortEntries(items, (i) => i.entry, by) };
    sorts.set(items, now);
    return now.items;
  };
  const tree = treeModel<Item>({
    roots: () => sorted(top()),
    key: (i) => i.path,
    hasChildren: (i) => i.entry.kind === "folder",
    children: (i) => {
      const c = children(i);
      return "state" in c ? c : sorted(c);
    },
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
      setChosen({});
      setMessage("");
      if (!src) return setListed("");
      setListed("Opening…");
      browse(src, "").then(
        (items) => {
          if (n !== asked) return;
          setTop(items);
          setListed(items.length === 0 ? "This is empty." : "");
        },
        (e: Error) => n === asked && setListed(e.message),
      );
    });
  });

  /** Read `folders` again ("" is the top), what they held shown until then. */
  const rescan = async (folders: readonly string[]) => {
    const src = props.source();
    if (!src) return;
    const n = asked;
    setRescans((r) => r + 1);
    const readTop = async () => {
      try {
        const items = await browse(src, "");
        if (n !== asked) return;
        setTop(items);
        setListed(items.length === 0 ? "This is empty." : "");
      } catch (e) {
        if (n === asked) setListed((e as Error).message);
      }
    };
    // A closed folder is read again when it's opened.
    const shown = new Map(tree.rows().flatMap((r) => (r.kind === "item" && r.open ? [[r.key, r.item] as const] : [])));
    await Promise.all(
      folders.map((path) => {
        if (path === "") return readTop();
        const item = shown.get(path);
        return item ? children.refresh(item) : children.forget(path);
      }),
    );
    setRescans((r) => r - 1);
  };
  /** Everything listed: the top and every open folder, and the rest once opened. */
  const rescanAll = () => {
    const open = tree.rows().flatMap((r) => (r.kind === "item" && r.open ? [r.key] : []));
    children.forget((key) => !open.includes(key));
    return rescan(["", ...open]);
  };
  const menu = (item: string) => {
    if (item === RESCAN_ALL) return void rescanAll();
    const s = selected();
    void rescan([!s ? "" : s.entry.kind === "folder" ? s.path : up(s.path)]);
  };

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
    (s) => {
      const finished = status()?.running === true && !s.running;
      setStatus(s);
      if (finished) void rescanAll(); // marks what came in
    },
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
    setMessage("");
    try {
      setUndone(false);
      const paths = what();
      setStatus(await request<ImportStatus>(IMPORT, "import", { source: src, paths }, SLOW));
      // It has them now: nothing stays chosen, to be imported again with the next.
      // (What was ticked meanwhile does.)
      setTicked((t) => new Set([...t].filter((path) => !paths.includes(path))));
      if (paths.includes(selected()?.path ?? "")) setChosen({});
    } catch (e) {
      setMessage((e as Error).message);
    }
  };
  // Open a PDF, Word, Excel or CSV file: importd imports it (unless it's in already) and has
  // session open it in its app, which may read only that document.
  const [opening, setOpening] = signal(false);
  const open = async (item: Item) => {
    const src = props.source();
    if (!src || !openable(item.entry) || opening() || status()?.running) return;
    setOpening(true);
    setMessage("");
    setUndone(false);
    try {
      await request(IMPORT, "open", { source: src, path: item.path }, SLOW);
    } catch (e) {
      setMessage(openFailed(item, (e as Error).message));
    } finally {
      setOpening(false);
    }
  };
  // Copy: importd reads each file in as a blob (it imports nothing), and the
  // clipboard holds them, with their names as its text.
  const [copying, setCopying] = signal(false);
  const toCopy = () => {
    const listed = new Map(tree.rows().flatMap((r) => (r.kind === "item" ? [[r.key, r.item.entry] as const] : [])));
    return copyPaths(ticked(), selected(), (path) => listed.get(path));
  };
  const copy = async () => {
    const src = props.source();
    const paths = toCopy();
    if (!src || paths.length === 0 || copying()) return;
    setCopying(true);
    const files: ClipFile[] = [];
    const failed: string[] = [];
    for (const path of paths) {
      try {
        const f = await request<CopiedFile>(IMPORT, "copy_file", { source: src, path }, SLOW);
        files.push({ name: f.name, mime: f.mime, size: f.size, blob: f.blob });
      } catch (e) {
        failed.push(`${path.split("/").pop()}: ${(e as Error).message}`);
      }
    }
    try {
      if (files.length > 0) await setClipboard({ text: files.map((f) => f.name).join("\n"), files });
      setMessage(copiedText(files.length, failed));
    } catch (e) {
      setMessage(`Couldn't copy: ${(e as Error).message}`);
    } finally {
      setCopying(false);
    }
  };
  const undo = async () => {
    const set = status()?.change_set;
    if (set === undefined) return;
    setMessage("");
    try {
      await request(IMPORT, "undo", { change_set: set });
      setUndone(true);
      void rescanAll();
    } catch (e) {
      setMessage((e as Error).message);
    }
  };

  // What came of the last thing done, else why the last import's files failed.
  const said = () => message() || (undone() || !status() ? "" : failedText(status()!));

  const now = Date.now();
  const muted = (i: () => Item | undefined) => (i() && !importable(i()!.entry) && !openable(i()!.entry) ? "$muted" : "$text");
  const canOpen = () => {
    const s = selected();
    return s !== undefined && openable(s.entry) && !opening() && status()?.running !== true;
  };
  const actions = (): AppAction[] => [
    { id: "open", label: "Open", enabled: canOpen(), run: () => selected() && void open(selected()!) },
    { id: "files.import", label: importLabel(), enabled: props.source() !== null && status()?.running !== true, run: () => void start() },
  ];
  const node = vstack(
    { grow: 1, hidden: props.hidden, onCopy: () => void copy() },
    hstack(
      { gap: 8, align: "center", padding: [10, 12] },
      label({ text: props.title, weight: "bold", size: 16, grow: 1, truncate: true }),
      label({ text: () => (rescans() > 0 ? "Rescanning…" : countText(top().length, "item", "items")), color: "$muted", size: 12 }),
    ),
    hstack({ padding: [0, 12, 8, 12], hidden: () => !listed() }, label({ text: listed, color: "$muted", grow: 1 })),
    hstack({ padding: [0, 12, 8, 12], hidden: () => !said() }, label({ text: said, color: "$muted", grow: 1 })),
    treeTable(
      {
        tree,
        rowHeight: ROW,
        grow: 1,
        columns: [
          { key: "name", title: "Name", width: 220, grow: 1, sortable: true },
          { key: "type", title: "Type", width: 130, sortable: true },
          { key: "size", title: "Size", width: 80, align: "right", sortable: true },
          { key: "modified", title: "Modified", width: 120, sortable: true },
        ],
        sort,
        onSort: (key) => setSort((s) => nextSort(s, key)),
        contextMenu: [RESCAN_FOLDER, RESCAN_ALL],
        onContextMenu: menu,
        selected: () => chosen().key,
        onSelect: (key, item) => setChosen({ key, item }),
        onActivate: (item) => void open(item),
      },
      (i) => [
        hstack(
          { gap: 6, align: "center", grow: 1 },
          checkbox({ checked: () => (i() ? ticked().has(i()!.path) : false), onChange: (on) => i() && tick(i()!.path, on) }),
          icon({ name: () => (i() ? iconOf(i()!.entry) : ""), color: () => (i()?.entry.kind === "folder" ? "$accent" : "$muted") }),
          label({ text: () => i()?.entry.name ?? "", color: () => muted(i), truncate: true, grow: 1 }),
          // Imported already, by its name and size.
          icon({ name: "circle-check", size: 14, color: "$accent", hidden: () => !i()?.entry.imported }),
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
      button({
        icon: "book-open",
        label: () => (opening() ? "Opening…" : "Open"),
        hidden: () => !selected() || !openable(selected()!.entry),
        onClick: () => selected() && void open(selected()!),
      }),
      button({
        icon: "copy",
        label: () => (copying() ? "Copying…" : "Copy"),
        hidden: () => toCopy().length === 0,
        onClick: () => void copy(),
      }),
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
  return { node, actions, rescan: () => void rescanAll() };
}
