// Editor: a place to write. Documents are TextDocument records, so there are no
// files and no Save button: the title and body are bound to the document, so each
// keystroke goes straight to the database (as collaborative text), its history
// keeps every version, and another window on the same document follows along.
//
// On the left, the documents, most recently changed first, with a search (every
// word must match, anywhere in the title or body) and filters by format and tag.
// On the right, the one chosen (pane.ts): find and replace, counts, version
// history, a Markdown preview, writing modes and a focus mode. Deleting can be
// undone: db keeps the document's history, and undoing the delete's change set
// brings it back.
//
// It opens TextDocuments: one opened from Files, search or `osctl app open`
// (a Markdown note from the demo library, say) comes up in a window of its own,
// or the window already showing it comes to the front.
//
// Windows: as many as you like, each with its own document, writing mode, panel
// and focus mode, from this one process. New makes a document in a new window,
// New Window an empty one, and Mod-click in the list opens a document in
// another. The open windows and their documents are kept (windows.ts), so they
// come back after a restart.
//
// Files on other machines: Open from Server takes a file from a server added in
// Settings > Servers (remote.ts). remoted keeps it as a TextDocument like any
// other and writes it back as it changes; the pane says where it is and how the
// writing stands.

import style from "./style.css";
import { button, db, each, effect, findAction, hstack, label, memo, onCleanup, openWindow, opens, printing, remote, scroll, select, signal, split, textControl, textField, untrack, vstack, type AppAction, type AppWindow, type RemoteServer } from "moxonkit";
import { convertNotes } from "./convert.ts";
import { formatName, formatNamed, FORMATS, isArchived, nextAfter, shown, titleOf, TYPE, type Format } from "./library.ts";
import { documentPane, type Mode, type Panel } from "./pane.ts";
import { remoteOpener } from "./remote.ts";
import { SERVERS_SETTINGS } from "./remote-text.ts";
import { allTags, tagsOf } from "./tags.ts";
import { parseSaved, routeOpen, SAVED_WINDOWS, type SavedWindow } from "./windows.ts";
import { countText } from "../../../sdk/src/count.ts";

const ANY_FORMAT = "Any format";
const ANY_TAG = "Any tag";

// Code's editing actions are the text area's own: dimmed where the body isn't code.
const MENU = [
  "new-document",
  "new-window",
  "editor.open-remote",
  "editor.manage-servers",
  "find",
  "editor.find-document",
  "editor.go-to-line",
  "editor.symbols",
  "toggle-comment",
  "move-line-up",
  "move-line-down",
  "duplicate-line",
  "go-to-bracket",
  "print",
].map((action) => ({ action }));

/** How long a window that chose its own document on opening may still take
 * one opened in the app instead (the one the app was started for). */
const SETTLING_MS = 3000;

/** An open window: what it shows, and how to show another document there. */
interface EditorWindow {
  win: AppWindow;
  doc: () => string | null;
  show: (id: string) => void;
  /** Whether a document opened in the app may go here (see `routeOpen`). */
  claimable: () => boolean;
}

/** The open windows, in the order they opened. */
const windows: EditorWindow[] = [];

// The open windows are kept a moment after they change. A window closing waits
// longer, and if none is left by then the app is quitting: the windows kept
// stay as they were, to come back next time.
let saveTimer = -1;
let settingId: string | undefined;
let writing: Promise<unknown> = Promise.resolve();
function saveSoon(ms = 500) {
  clearTimeout(saveTimer);
  saveTimer = setTimeout(() => {
    if (windows.length === 0) return;
    const value: SavedWindow[] = windows.map((w) => ({ doc: untrack(w.doc) }));
    writing = writing.then(async () => {
      try {
        settingId ??= (await db.query({ type: "Setting", where: { key: SAVED_WINDOWS }, limit: 1 }))[0]?.id;
        if (settingId) await db.update(settingId, { value });
        else settingId = (await db.put("Setting", { key: SAVED_WINDOWS, value })).id;
      } catch (e) {
        console.error("Editor couldn't keep its windows:", e instanceof Error ? e.message : e);
      }
    });
  }, ms);
}

/** The windows kept from the last run. */
async function savedWindows(): Promise<SavedWindow[]> {
  try {
    const found = await db.query({ type: "Setting", where: { key: SAVED_WINDOWS }, limit: 1 });
    settingId = found[0]?.id;
    return parseSaved(found[0]?.data.value);
  } catch (e) {
    console.error("Editor couldn't read its windows:", e instanceof Error ? e.message : e);
    return [];
  }
}

/** Show document `id` in a window: the one showing it already, brought to the
 * front; or a new one. */
async function openDocument(id: string): Promise<void> {
  const route = routeOpen(
    windows.map((w) => ({ key: w, doc: untrack(w.doc), claimable: w.claimable() })),
    id,
  );
  if (route.to === "raise") await route.key.win.raise();
  else if (route.to === "show") {
    route.key.show(id);
    await route.key.win.raise();
  } else await openEditorWindow(id);
}

/**
 * Open an Editor window showing document `doc`; with none, an empty window;
 * left out, the most recently changed document once the list arrives.
 */
function openEditorWindow(doc?: string | null): Promise<AppWindow> {
  /** What the window does, by name: set once it's built. */
  let actions: () => AppAction[] = () => [];
  let parts: Omit<EditorWindow, "win"> | undefined;
  const opened = openWindow({ title: "Editor", width: 1100, height: 700, style, menu: MENU, actions: () => actions() }, () => {
    const docs = db.live({ type: TYPE, orderBy: [["$updated", "desc"]], limit: 1000 });
    const [selected, setSelected] = signal<string | null>(doc ?? null);
    // Until the user chooses, a window that chose its own document on opening
    // may take one opened in the app instead.
    const since = Date.now();
    let chosen = doc !== undefined;
    const choose = (id: string | null) => {
      chosen = true;
      setSelected(id);
      saveSoon();
    };
    const [listShown, setListShown] = signal(true);
    const [words, setWords] = signal("");
    const [found, setFound] = signal<ReadonlySet<string> | null>(null);
    const [format, setFormat] = signal<Format | null>(null);
    const [tag, setTag] = signal<string | null>(null);
    const [deleted, setDeleted] = signal<{ title: string; id: string; changeSet: number } | null>(null);
    const [problem, setProblem] = signal("");
    // The servers files can be opened from (none where remoted isn't running).
    const [servers, setServers] = signal<RemoteServer[]>([]);
    const [openingRemote, setOpeningRemote] = signal(false);
    const loadServers = () =>
      remote.servers().then(setServers, () => setServers([]));
    void loadServers();
    const openRemote = () => {
      void loadServers();
      setOpeningRemote(true);
    };
    // How the editor looks, kept as documents change.
    const [mode, setMode] = signal<Mode>("sans");
    const [panel, setPanel] = signal<Panel>("none");
    const [focusMode, setFocusMode] = signal(false);

    const visible = memo(() => shown(docs(), { found: found(), format: format(), tag: tag() }));
    const someTagged = memo(() => visible().some((d) => tagsOf(d).length > 0));
    const current = () => docs().find((d) => d.id === selected());
    const fail = (e: Error) => setProblem(e.message);
    // Settings, open at its Servers section, where servers are added and
    // signed in to.
    const manageServers = () => void opens.openUrl(SERVERS_SETTINGS).catch(fail);

    // Left to choose for itself, open the most recent document once the list
    // first arrives, unless one was shown here before then.
    effect(() => {
      if (chosen || !docs.ready()) return;
      choose(docs()[0]?.id ?? null);
  });

  // Show a document here: clear the search and filters, so the list shows it,
  // and choose it.
  const show = (id: string) => {
    setWords("");
    setFormat(null);
    setTag(null);
    choose(id);
  };
  // Whether the user has chosen anything here.
  let touched = doc !== undefined;
  parts = {
    doc: selected,
    show,
    claimable: () => untrack(selected) === null || (!touched && Date.now() - since < SETTLING_MS),
  };
  const pick = (id: string | null) => {
    touched = true;
    choose(id);
  };

  // Search again when the words or the documents change; only the newest answer counts.
  let asked = 0;
  effect(() => {
    const text = words().trim();
    docs();
    const mine = ++asked;
    if (!text) {
      setFound(null);
      return;
    }
    db.search(text, { type: TYPE, limit: 1000 }).then(
      (r) => mine === asked && setFound(new Set(r.map((d) => d.id))),
      (e: Error) => mine === asked && fail(e),
    );
  });

  // A new document, in the format being shown if one is, else Markdown: in this
  // window if it shows none, else in a new one.
  const create = async () => {
    const d = await db.put(TYPE, { title: "", body: "", format: format() ?? "markdown", tags: [] });
    if (selected() === null) {
      touched = true;
      show(d.id);
    } else await openEditorWindow(d.id);
  };

  const remove = async (id: string) => {
    const d = docs().find((x) => x.id === id);
    const next = nextAfter(visible(), id);
    const changeSet = await db.remove(id);
    setDeleted({ title: d ? titleOf(d) : "Untitled", id, changeSet });
    choose(next);
  };

  const restore = async () => {
    const d = deleted();
    if (!d) return;
    await db.undo(d.changeSet);
    setDeleted(null);
    choose(d.id);
  };

  const listSearch = textControl();
  const [paneActions, setPaneActions] = signal<{ get: () => AppAction[] }>({ get: () => [] });
  /** Search the document list, shown if it isn't. */
  const findDocument = findAction(listSearch, "Find Document", {
    show: () => {
      setFocusMode(false);
      setListShown(true);
    },
  });
  actions = () => {
    const inPane = paneActions().get();
    return [
      { id: "new-document", label: "New Document", run: () => void create().catch(fail) },
      { id: "new-window", label: "New Window", run: () => void openEditorWindow(null).catch(fail) },
      { id: "editor.open-remote", label: "Open from Server…", run: openRemote },
      { id: "editor.manage-servers", label: "Manage Servers…", run: manageServers },
      { id: "editor.toggle-list", label: listShown() ? "Hide Document List" : "Show Document List", run: () => setListShown(!listShown()) },
      { id: "editor.find-document", label: "Find Document", run: findDocument.run },
      ...inPane,
      // With no document to find words in, Find looks for one.
      ...(inPane.some((a) => a.id === "find") ? [] : [findDocument]),
    ];
  };

  const sidebar = vstack(
    { gap: 8, padding: 10, hidden: () => focusMode() || !listShown() },
    hstack(
      { gap: 8 },
      button({ label: "New", class: "primary", onClick: () => void create().catch(fail) }),
      textField({ search: true, placeholder: "Search", control: listSearch, value: words, onChange: setWords, grow: 1 }),
    ),
    hstack(
      { gap: 8 },
      select({
        options: [ANY_FORMAT, ...FORMATS.map(([, name]) => name)],
        value: () => {
          const f = format();
          return f ? formatName(f) : ANY_FORMAT;
        },
        onChange: (v) => setFormat(formatNamed(v) ?? null),
      }),
      select({
        options: () => [ANY_TAG, ...allTags(docs())],
        value: () => tag() ?? ANY_TAG,
        onChange: (v) => setTag(v === ANY_TAG ? null : v),
      }),
      button({ icon: "server", label: "Server…", hidden: () => servers().length === 0, onClick: openRemote }),
    ),
    scroll(
      { grow: 1 },
      each(
        visible,
        (d) => d.id,
        (d) =>
          hstack(
            { gap: 8, align: "center" },
            button({
              label: () => titleOf(d()),
              grow: 1,
              class: () => (selected() === d().id ? "primary" : ""),
              // Mod-click: in a window of its own.
              onClick: (e) => (e.mod ? void openDocument(d().id).catch(fail) : pick(d().id)),
            }),
            label({
              text: () => tagsOf(d()).map((t) => `#${t}`).join(" "),
              size: 12,
              color: "$muted",
              truncate: true,
              // A column of its own, there while any document shown has tags.
              w: 100,
              hidden: () => !someTagged(),
            }),
          ),
        { gap: 2 },
      ),
      label({
        text: () => (!docs.ready() ? "Loading…" : docs().length === 0 ? "No documents yet. New makes one." : "Nothing matches."),
        color: "$muted",
        hidden: () => docs.ready() && visible().length > 0,
      }),
    ),
    label({
      text: () => {
        const n = docs().filter((d) => !isArchived(d)).length;
        const v = visible().length;
        return v === n ? countText(n, "document", "documents") : `${v} of ${n} shown`;
      },
      size: 12,
      color: "$muted",
    }),
  );

  const main = vstack(
    { grow: 1 },
    hstack(
      { gap: 8, align: "center", padding: [6, 12], hidden: () => !deleted() || focusMode() },
      label({ text: () => `Deleted “${deleted()?.title ?? ""}”`, grow: 1 }),
      button({ label: "Undo", onClick: () => void restore().catch(fail) }),
      button({ label: "Dismiss", onClick: () => setDeleted(null) }),
    ),
    label({ text: problem, class: "err", hidden: () => !problem() }),
    each(
      () => {
        const d = current();
        return d ? [d.id] : [];
      },
      (id) => id,
      (id) =>
        documentPane({
          id: id(),
          doc: current,
          docs,
          mode,
          setMode,
          panel,
          setPanel,
          focusMode,
          setFocusMode,
          remove: (doc) => void remove(doc).catch(fail),
          open: pick,
          servers,
          listShown,
          toggleList: () => setListShown(!listShown()),
          fail,
          onActions: (get) => setPaneActions({ get }),
        }),
      { grow: 1 },
    ),
    label({
      text: () => (docs().length === 0 ? "New makes a document." : "Choose a document on the left."),
      color: "$muted",
      hidden: () => !docs.ready() || current() !== undefined,
    }),
  );

  const opener = remoteOpener({
    shown: openingRemote,
    servers,
    onClose: () => setOpeningRemote(false),
    onManage: () => {
      setOpeningRemote(false);
      manageServers();
    },
    onOpened: (doc) => {
      setOpeningRemote(false);
      pick(doc);
    },
  });

  // Print jobs are here, so one still shows when another document is chosen.
  return vstack({ grow: 1 }, printing.status(), split({ ratio: 0.3, grow: 1 }, sidebar, main), opener);
  });
  return opened.then((win) => {
    if (parts) {
      const me = { win, ...parts };
      windows.push(me);
      saveSoon();
      void win.closed.then(() => {
        windows.splice(windows.indexOf(me), 1);
        saveSoon(1500);
      });
    }
    return win;
  });
}

// The windows open last time come back; with none, one window with the most
// recent document.
const saved = await savedWindows();
if (saved.length === 0) await openEditorWindow();
for (const w of saved) await openEditorWindow(w.doc);

// A document opened in the app (the one it was started for first).
opens.onOpen(
  (doc, type) => {
    if (type === TYPE) void openDocument(doc).catch((e: Error) => console.error("Editor couldn't open a document:", e.message));
  },
  (error) => {
    if (error) console.error("Editor stopped hearing of documents:", error.message);
  },
);

// Once the windows have settled: the notes there were before notes were Markdown.
setTimeout(() => {
  convertNotes(db).then(
    (n) => n > 0 && console.log(`Editor made ${n} plain-text notes Markdown.`),
    (e: Error) => console.error("Editor couldn't make every plain-text note Markdown; it goes on next time:", e.message),
  );
}, SETTLING_MS);
