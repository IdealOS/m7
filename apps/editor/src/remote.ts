// Files on other machines (#959): a dialog to open one from a server added in
// Settings > Servers, its folders a tree table that lists each as it's opened;
// and, over a document that holds one, where it is, how its writing back
// stands, and a bar to settle a conflict. remoted does the work: it opens a file
// as a TextDocument and writes the body back as it changes.

import { button, dialog, effect, hstack, icon, label, loadChildren, onCleanup, remote, select, signal, textArea, treeModel, treeTable, untrack, vstack, type Doc, type RemoteServer, type RemoteStatus, type Syntax, type UiNode } from "@idealos/sdk";
import { codeOf, itemsIn, modifiedText, openProblem, parentOf, placeOf, sizeText, sourceOf, stateText, type RemoteItem } from "./remote-text.ts";

export interface OpenerProps {
  shown: () => boolean;
  servers: () => RemoteServer[];
  onClose: () => void;
  /** Open Settings at its Servers section. */
  onManage: () => void;
  /** A file was opened: its document's id. */
  onOpened: (doc: string) => void;
}

/** Open a file from a server: choose the server, open its folders in a tree
 * (from the user's home), and double-click a file. */
export function remoteOpener(p: OpenerProps): UiNode {
  const [server, setServer] = signal<string | null>(null);
  const [folder, setFolder] = signal<string | null>(null);
  const [top, setTop] = signal<RemoteItem[]>([]);
  const [busy, setBusy] = signal(false);
  const [problem, setProblem] = signal("");
  // The row chosen: its key, and its item unless it's a note ("Loading…").
  const [chosen, setChosen] = signal<{ key?: string; item?: RemoteItem }>({});
  const current = () => p.servers().find((s) => s.id === server()) ?? p.servers()[0];

  // A folder's rows, from remoted, with its errors said as they are elsewhere.
  const list = async (path?: string) => {
    const s = untrack(current);
    if (!s) return { path: path ?? "", items: [] };
    try {
      const r = await remote.list(s.id, path);
      return { path: r.path, items: itemsIn(r.path, r.entries) };
    } catch (e) {
      const { code, message } = codeOf(e);
      throw new Error(openProblem(code, message));
    }
  };
  // A folder's rows are fetched the first time it opens, and kept.
  const children = loadChildren<RemoteItem>(
    (i) => i.path,
    async (i) => (await list(i.path)).items,
  );
  const tree = treeModel<RemoteItem>({
    roots: top,
    key: (i) => i.path,
    hasChildren: (i) => i.entry.dir === true,
    children,
  });

  let asked = 0;
  const show = (path?: string) => {
    const mine = ++asked;
    tree.collapseAll();
    children.forget();
    setChosen({});
    setBusy(true);
    setProblem("");
    list(path).then(
      (r) => {
        if (mine !== asked) return;
        setFolder(r.path);
        setTop(r.items);
        setBusy(false);
      },
      (e: Error) => {
        if (mine !== asked) return;
        setProblem(e.message);
        setTop([]);
        setBusy(false);
      },
    );
  };
  // Each time it opens, or the server changes, start at the home folder.
  effect(() => {
    if (!p.shown()) return;
    current();
    untrack(() => show());
  });

  const openFile = (path: string) => {
    const s = untrack(current);
    if (!s) return;
    setBusy(true);
    setProblem("");
    remote.open(s.id, path).then(
      (doc) => {
        setBusy(false);
        p.onOpened(doc);
      },
      (e: unknown) => {
        const { code, message } = codeOf(e);
        setProblem(openProblem(code, message));
        setBusy(false);
      },
    );
  };
  // The Open button: a file opens, a folder opens or closes in the tree.
  const openChosen = () => {
    const i = untrack(chosen).item;
    if (!i) return;
    if (i.entry.dir) tree.toggle(i.path);
    else openFile(i.path);
  };

  const now = Date.now();
  const noServers = () => p.servers().length === 0;
  return dialog(
    { hidden: () => !p.shown(), onCancel: p.onClose, gap: 10, padding: 16, w: 600 },
    label({ text: "Open a file from a server", size: 16, weight: "bold" }),
    label({ text: "No servers yet. Add one in Manage Servers….", color: "$muted", hidden: () => !noServers() }),
    hstack(
      { gap: 8, align: "center", hidden: noServers },
      select({
        options: () => p.servers().map((s) => s.name),
        value: () => current()?.name ?? "",
        onChange: (name) => setServer(p.servers().find((s) => s.name === name)?.id ?? null),
      }),
      label({ text: () => folder() ?? "", color: "$muted", grow: 1, truncate: true }),
      button({ label: "Up", hidden: () => !folder() || folder() === "/", onClick: () => show(parentOf(folder() ?? "/")) }),
    ),
    vstack(
      { h: 320, hidden: noServers },
      treeTable(
        {
          tree,
          rowHeight: 26,
          grow: 1,
          columns: [
            { key: "name", title: "Name", width: 260, grow: 1 },
            { key: "size", title: "Size", width: 80, align: "right" },
            { key: "modified", title: "Modified", width: 140 },
          ],
          selected: () => chosen().key,
          onSelect: (key, item) => setChosen({ key, item }),
          onActivate: (i) => openFile(i.path),
          hidden: () => top().length === 0,
        },
        (i) => [
          hstack(
            { gap: 6, align: "center", grow: 1 },
            icon({ name: () => (i()?.entry.dir ? "folder" : "file-text"), color: () => (i()?.entry.dir ? "$accent" : "$muted") }),
            label({ text: () => i()?.entry.name ?? "", color: "$text", truncate: true, grow: 1 }),
          ),
          label({ text: () => (i() && !i()!.entry.dir ? sizeText(i()!.entry.size) : ""), color: "$muted", size: 13, align: "right" }),
          label({ text: () => modifiedText(i()?.entry.mtime, now), color: "$muted", size: 13, truncate: true }),
        ],
      ),
      label({
        text: () => (busy() ? "Loading…" : "This folder is empty."),
        color: "$muted",
        hidden: () => top().length > 0 || problem() !== "",
      }),
    ),
    label({ text: problem, class: "err", hidden: () => problem() === "" }),
    hstack(
      { gap: 8, align: "center" },
      button({ icon: "settings", label: "Manage Servers…", onClick: p.onManage }),
      label({ text: () => (busy() && top().length > 0 ? "Loading…" : ""), color: "$muted", grow: 1 }),
      button({ label: "Cancel", onClick: p.onClose }),
      button({
        label: () => (chosen().item?.entry.dir ? (tree.isOpen(chosen().item!.path) ? "Close Folder" : "Open Folder") : "Open"),
        class: "primary",
        hidden: () => chosen().item === undefined,
        onClick: openChosen,
      }),
    ),
  );
}

export interface StatusProps {
  doc: () => Doc | undefined;
  servers: () => RemoteServer[];
  /** The document's syntax, to show the server's text in. */
  syntax: () => Syntax | null;
  fail: (e: Error) => void;
}

/** Over a document that holds a file from a server: where it is and how its
 * writing back stands, and when it changed on the server too, a bar to keep
 * this version or the server's, or to look at the server's first. */
export function remoteStatus(p: StatusProps): UiNode {
  const source = () => sourceOf(p.doc()?.data);
  const [status, setStatus] = signal<RemoteStatus | null>(null);
  const [theirs, setTheirs] = signal<string | null>(null);

  // Follow the writing state of the document shown, while it's a remote one.
  effect(() => {
    const id = p.doc()?.id;
    const remoteDoc = source() !== undefined;
    setStatus(null);
    if (!id || !remoteDoc) return;
    const stop = remote.onStatus(id, setStatus, (e) => e && setStatus({ state: "offline", error: e.message }));
    onCleanup(stop);
  });

  const conflict = () => status()?.state === "conflict";
  const keep = (side: "mine" | "theirs") => {
    const id = untrack(p.doc)?.id;
    if (!id) return;
    setTheirs(null);
    remote.resolve(id, side).catch((e: unknown) => p.fail(new Error(openProblem(codeOf(e).code, codeOf(e).message))));
  };
  const compare = () => {
    const id = untrack(p.doc)?.id;
    if (!id) return;
    remote.theirs(id).then(setTheirs, (e: unknown) => p.fail(new Error(openProblem(codeOf(e).code, codeOf(e).message))));
  };

  return vstack(
    { gap: 6, hidden: () => source() === undefined },
    hstack(
      { gap: 8, align: "center" },
      hstack({ class: "remote-badge", padding: [2, 8] }, label({ text: "Remote", class: "remote-badge-text", size: 12 })),
      label({ text: () => (source() ? placeOf(source()!, p.servers()) : ""), grow: 1, truncate: true }),
      label({ text: () => stateText(status()), color: () => (conflict() || status()?.state === "offline" ? "$danger" : "$muted") }),
    ),
    hstack(
      { gap: 8, align: "center", padding: 8, class: "conflict", hidden: () => !conflict() },
      label({ text: "The file changed on the server while you were editing it here. Nothing is written until you choose.", grow: 1 }),
      button({ label: "Compare", onClick: compare }),
      button({ label: "Keep the server's", onClick: () => keep("theirs") }),
      button({ label: "Keep mine", class: "primary", onClick: () => keep("mine") }),
    ),
    dialog(
      { hidden: () => theirs() === null, onCancel: () => setTheirs(null), gap: 10, padding: 16, w: 760 },
      label({ text: "On the server now", size: 16, weight: "bold" }),
      label({ text: "Changes made here aren't kept: this is to look at.", color: "$muted" }),
      textArea({ value: () => theirs() ?? "", syntax: p.syntax, lineNumbers: true, h: 420, class: "write-mono" }),
      hstack(
        { gap: 8, justify: "end" },
        button({ label: "Close", onClick: () => setTheirs(null) }),
        button({ label: "Keep the server's", onClick: () => keep("theirs") }),
        button({ label: "Keep mine", class: "primary", onClick: () => keep("mine") }),
      ),
    ),
  );
}
