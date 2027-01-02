// Notes: the notes that the Mac's Companion app has too, laid out as they are there.
//
// On the left the notes, most recently changed first, with a search (every word
// must match, in the title, text or tags) and a filter by tag. On the right the
// one chosen: its title, tags and text. The title and text are bound to the
// document, so there's no Save, and what's typed on two devices is merged. A Markdown
// note can be shown as it reads instead (the Editor's preview), and the list can be
// collapsed to a strip.
//
// An archived note leaves the list, its search and the system's; the archive has a
// list and a search of its own. A deleted one is gone but for the database's history:
// Undo brings it back at once, and the Deleted list later.
//
// They're the documents that the Editor writes (notes.ts says which), so one can
// be open in both. The Editor has more for writing: history, find and
// replace. Vault sync takes notes to other devices; the app does nothing for it.

import style from "./style.css";
import {
  agoText,
  button,
  buttonGroup,
  db,
  dialog,
  each,
  eachInRow,
  effect,
  findAction,
  hstack,
  icon,
  label,
  listStatus,
  memo,
  onCleanup,
  openWindow,
  opens,
  scroll,
  select,
  signal,
  split,
  stored,
  textArea,
  textControl,
  textField,
  untrack,
  virtualList,
  vstack,
  type AppAction,
  type DeletedDoc,
  type Doc,
  type UiNode,
} from "moxonkit";
import { formatNamed, formatName, formatOf, isCode, nextAfter, syntaxOf } from "../../editor/src/library.ts";
import { preview } from "../../editor/src/preview.ts";
import { allTags, parseTags, tagsOf } from "../../editor/src/tags.ts";
import { byOrder, projectOf } from "../../todo/src/todo.ts";
import { archiving, changedTags, deletedTitle, filing, findNotes, isArchived, isServerFile, newNote, NOTE, noteAboutLine, noteField, noteFormats, noteProject, noteSnippet, noteTitle, suggestedTags, typedTags } from "./notes.ts";

const ANY_TAG = "Any tag";
const NO_PROJECT = "No project";
/** The lists of notes there are, as in the Companion. */
const PLACES = [
  ["notes", "Notes"],
  ["archive", "Archived"],
  ["deleted", "Deleted"],
] as const;
type Place = (typeof PLACES)[number][0];
/** The most deleted notes to list, as in the Companion. */
const MOST_DELETED = 200;
/** A row's height: its title and the start of its text, and its project and tags when any note shown has some. */
const ROW = 48;
const ROW_WITH_MORE = 66;

/** What the window does by name, set once it's built. */
let actions = (): AppAction[] => [];

/** A note opened from another app (a project's, in Tasks), until it's shown: once the notes are here. */
const [asked, setAsked] = signal<string | null>(null);

const main = await openWindow({
  title: "Notes",
  width: 980,
  height: 680,
  style,
  menu: [{ action: "new-document" }, { action: "find" }, { action: "toggle-checkbox" }, { action: "notes.preview" }, { action: "notes.toggle-list" }, { action: "notes.archive" }, { action: "delete" }],
  actions: () => actions(),
}, () => {
  const notes = db.live({ type: NOTE, where: { remote: { $exists: false } }, orderBy: [["$updated", "desc"]], limit: 10_000 });
  const projectDocs = db.live({ type: "Project", limit: 1_000 });
  onCleanup(() => {
    notes.close();
    projectDocs.close();
  });
  const projects = memo(() => byOrder(projectDocs().map(projectOf)));

  const [search, setSearch] = signal("");
  const [picked, setPicked] = signal<string | null>(null);
  const [openId, setOpenId] = signal<string | null>(null);
  const [problem, setProblem] = signal("");
  const [confirming, setConfirming] = signal(false);
  const [place, setPlace] = signal<Place>("notes");
  const inArchive = () => place() === "archive";
  /** Markdown notes are shown as they read, one after another, until the user wants to write. */
  const [previewing, setPreviewing] = signal(false);
  // Whether the list is there, kept between runs.
  const listStore = stored("notes.list", (v) => v !== false);
  const [listNow, setListNow] = signal<boolean | null>(null);
  const listShown = () => listNow() ?? listStore.value();
  const showList = (on: boolean) => {
    if (on === untrack(listShown)) return;
    setListNow(on);
    listStore.save(on);
  };
  /** What was just done, and what takes it back. */
  const [done, setDone] = signal<{ text: string; undo: () => Promise<unknown> } | null>(null);
  const [now, setNow] = signal(Date.now());
  const clock = setInterval(() => setNow(Date.now()), 60_000);
  onCleanup(() => clearInterval(clock));
  const fail = (e: Error) => setProblem(e.message);

  /** The notes in the list there is now, before a search or a tag narrows it. */
  const listed = memo(() => (place() === "deleted" ? [] : notes().filter((d) => isArchived(d) === inArchive())));
  const tags = memo(() => allTags(listed()));
  // Every note, once none has the tag any more.
  const tag = () => {
    const t = picked();
    return t !== null && tags().includes(t) ? t : null;
  };
  const shown = memo(() => {
    const t = tag();
    return findNotes(t === null ? listed() : listed().filter((d) => tagsOf(d).includes(t)), search());
  });
  const note = memo(() => notes().find((d) => d.id === openId()));

  // The note changed last, once the list is first here.
  let chosen = false;
  const open = (id: string | null) => {
    chosen = true;
    setOpenId(id);
  };
  effect(() => {
    if (!chosen && notes.ready()) open(listed()[0]?.id ?? null);
  });
  /** Show another list, and the first note in it. */
  const go = (to: Place) => {
    if (to === untrack(place)) return;
    setPlace(to);
    setSearch("");
    setPicked(null);
    open(untrack(listed)[0]?.id ?? null);
  };
  /** Show note `id`, which another links to, and the list it's in. */
  const follow = (id: string) => {
    const d = untrack(notes).find((n) => n.id === id);
    if (d) go(isArchived(d) ? "archive" : "notes");
    open(id);
  };

  effect(() => {
    const id = asked();
    if (id === null || !notes.ready()) return;
    // One made just now may not be in the list yet.
    if (!notes().some((d) => d.id === id)) return;
    setAsked(null);
    setSearch("");
    setPicked(null);
    follow(id);
  });

  /** The note just made, whose title is ready to type. */
  let made: string | null = null;
  const create = async () => {
    const d = await db.put(NOTE, newNote());
    setPlace("notes");
    setPreviewing(false);
    setSearch("");
    setPicked(null);
    made = d.id;
    open(d.id);
  };
  // One change to tags at a time, each worked out from the tags there are by then.
  let tagging: Promise<unknown> = Promise.resolve();
  const changeTags = (id: string, change: { add?: readonly string[]; remove?: readonly string[] }): Promise<void> => {
    const mine = tagging.then(async () => {
      await db.update(id, { tags: changedTags(await db.get(id), change) });
    });
    tagging = mine.catch(() => {});
    return mine;
  };
  /** Close note `id`, for the one after it in the list. */
  const leave = (id: string) => open(nextAfter(untrack(shown), id));
  const archive = async () => {
    const d = untrack(note);
    if (!d) return;
    const on = !isArchived(d);
    leave(d.id);
    await tagging;
    await db.update(d.id, archiving(on));
    setDone({
      text: on ? `Archived “${noteTitle(d)}”.` : `“${noteTitle(d)}” is out of the archive.`,
      undo: () => db.update(d.id, archiving(!on)),
    });
  };
  const remove = async () => {
    setConfirming(false);
    const d = untrack(note);
    if (!d) return;
    leave(d.id);
    // A tag that was still being typed is saved as the note closes.
    await tagging;
    const set = await db.remove(d.id);
    setDone({ text: `Deleted “${noteTitle(d)}”.`, undo: () => db.undo(set) });
  };
  const undo = async () => {
    const d = untrack(done);
    setDone(null);
    await d?.undo();
  };

  // The deleted notes, asked for again when the notes there are change: a delete, here or
  // on another device, takes one away, and bringing one back adds it.
  const [deleted, setDeleted] = signal<DeletedDoc[] | null>(null);
  /** Whether each one looked at was a file on a server, by its id and when it was deleted. */
  const serverFiles = new Map<string, boolean>();
  const isNote = async (d: DeletedDoc) => {
    const key = `${d.id} ${d.change_set}`;
    if (!serverFiles.has(key)) {
      // One that can't be read can't be brought back either.
      serverFiles.set(key, await db.at(d.id, d.change_set).then((data) => isServerFile({ data }), () => true));
    }
    return !serverFiles.get(key);
  };
  let request = 0;
  const loadDeleted = async () => {
    const mine = ++request;
    const { docs } = await db.deleted({ type: NOTE, system: true, limit: MOST_DELETED });
    const keep: DeletedDoc[] = [];
    for (const d of docs) if (await isNote(d)) keep.push(d);
    if (mine === request) setDeleted(keep);
  };
  effect(() => {
    notes();
    if (place() === "deleted") loadDeleted().catch(fail);
  });
  const putBack = async (d: DeletedDoc) => {
    // Undoing the delete would be putting it back again.
    setDone(null);
    try {
      await db.putBack(d.id, d.change_set);
    } finally {
      await loadDeleted();
    }
  };

  const archived = () => note() !== undefined && isArchived(note()!);

  /** Whether the note open can be shown as it reads, and whether it is. */
  const canPreview = () => note() !== undefined && formatOf(note()!) === "markdown";
  const reading = () => canPreview() && previewing();

  const searchField = textControl();
  actions = (): AppAction[] => [
    { id: "new-document", label: "New Note", run: () => void create().catch(fail) },
    findAction(searchField, "Find Note", {
      show: () => {
        showList(true);
        if (untrack(place) === "deleted") go("notes");
      },
    }),
    { id: "notes.preview", label: reading() ? "Edit Note" : "Preview Note", enabled: canPreview(), run: () => setPreviewing(!previewing()) },
    { id: "notes.toggle-list", label: listShown() ? "Hide List of Notes" : "Show List of Notes", run: () => showList(!listShown()) },
    { id: "notes.archive", label: archived() ? "Take Out of Archive" : "Archive Note", enabled: note() !== undefined, run: () => void archive().catch(fail) },
    { id: "delete", label: "Delete Note…", enabled: note() !== undefined, run: () => setConfirming(true) },
  ];

  // --- The list ------------------------------------------------------------------

  const about = (d: Doc) => noteAboutLine(d, projects());
  const tall = memo(() => shown().some((d) => about(d) !== ""));
  const row = (i: number) => {
    const d = () => shown()[i];
    const text = (of: (d: Doc) => string) => () => (d() ? of(d()!) : "");
    return vstack(
      { gap: 2, padding: [6, 12], hidden: () => d() === undefined },
      label({ text: text(noteTitle), weight: "bold", truncate: true }),
      label({ text: text((d) => `${agoText(d.updated, now())}  ${noteSnippet(d) || "No text"}`), size: 12, color: "$muted", truncate: true }),
      label({ text: text(about), size: 12, color: "$muted", truncate: true, hidden: () => !d() || about(d()!) === "" }),
    );
  };
  const emptiness = () => {
    if (place() === "deleted") return deleted()?.length === 0 ? "Nothing has been deleted." : "";
    if (!notes.ready() || shown().length > 0) return "";
    if (search().trim() !== "" || tag() !== null) return "No notes found.";
    return inArchive() ? "Nothing is archived." : "No notes yet.";
  };
  const deletedRow = (d: () => DeletedDoc): UiNode =>
    hstack(
      { gap: 8, padding: [6, 12], align: "center" },
      vstack(
        { gap: 2, grow: 1 },
        label({ text: () => deletedTitle(d()), weight: "bold", truncate: true }),
        label({ text: () => `Deleted ${agoText(d().at, now())}`, size: 12, color: "$muted", truncate: true }),
      ),
      button({ label: "Put Back", onClick: () => void putBack(d()).catch(fail) }),
    );
  const inDeleted = () => place() === "deleted";
  const list = vstack(
    { grow: 1, hidden: () => !listShown() },
    hstack(
      { gap: 8, padding: 10, align: "center" },
      label({ text: "Notes", size: 20, weight: "bold", grow: 1 }),
      button({ icon: "panel-left-close", label: "", class: "flat-icon", onClick: () => showList(false) }),
      button({ icon: "square-pen", label: "New", class: "primary", onClick: () => void create().catch(fail) }),
    ),
    hstack(
      { padding: [0, 10, 6, 10] },
      buttonGroup(
        {},
        ...PLACES.map(([id, name]) => ({ label: name, class: () => (place() === id ? "primary" : ""), onClick: () => go(id) })),
      ),
    ),
    hstack({ padding: [0, 10, 6, 10], hidden: inDeleted }, textField({ search: true, placeholder: () => (inArchive() ? "Search the archive" : "Search"), control: searchField, value: search, onChange: setSearch, grow: 1 })),
    hstack(
      { padding: [0, 10, 6, 10], hidden: () => tags().length === 0 },
      select({ options: () => [ANY_TAG, ...tags()], value: () => tag() ?? ANY_TAG, onChange: (t) => setPicked(t === ANY_TAG ? null : t), grow: 1 }),
    ),
    listStatus({ loading: () => (inDeleted() ? deleted() === null : notes.loading()), empty: emptiness, padding: [4, 12] }),
    virtualList(
      {
        count: () => shown().length,
        rowHeight: () => (tall() ? ROW_WITH_MORE : ROW),
        grow: 1,
        hidden: inDeleted,
        selectable: "single",
        selected: () => {
          const i = shown().findIndex((d) => d.id === openId());
          return i >= 0 ? [i] : [];
        },
        onSelectionChange: (rows) => {
          const d = shown()[rows[0] ?? -1];
          if (d && d.id !== openId()) open(d.id);
        },
      },
      row,
    ),
    scroll({ grow: 1, hidden: () => !inDeleted() }, each(() => deleted() ?? [], (d) => d.id, deletedRow)),
  );
  /** What's left of the list when it's hidden. */
  const strip = vstack(
    { gap: 6, padding: [10, 6], align: "center", hidden: listShown },
    button({ icon: "panel-left-open", label: "", class: "flat-icon", onClick: () => showList(true) }),
    button({ icon: "square-pen", label: "", class: "flat-icon", onClick: () => void create().catch(fail) }),
  );

  // --- The note ------------------------------------------------------------------

  const tagRow = (id: string): UiNode => {
    const mine = memo(() => (note() ? tagsOf(note()!) : []));
    const [typed, setTyped] = signal("");
    const add = (more: string[]) => {
      if (more.length === 0) return;
      changeTags(id, { add: more }).catch((e: Error) => {
        // Back in the field, unless something else is there by now.
        if (untrack(typed) === "") setTyped(more.join(", "));
        fail(e);
      });
    };
    /** Add what's typed: on Return, or when another note is shown (a field
     * can't tell that it's been left). */
    const finish = () => {
      const more = parseTags(untrack(typed));
      setTyped("");
      add(more);
    };
    onCleanup(finish);
    return hstack(
      { gap: 6, align: "center", wrap: true },
      eachInRow(
        mine,
        (t) => t,
        (t) =>
          hstack(
            { gap: 2, align: "center", padding: [0, 2, 0, 10], class: "tag" },
            label({ text: t, size: 12, class: "tag-text" }),
            button({ icon: "x", label: "", class: "flat", onClick: () => void changeTags(id, { remove: [t()] }).catch(fail) }),
          ),
        { gap: 6, wrap: true, hidden: () => mine().length === 0 },
      ),
      textField({
        placeholder: () => (mine().length > 0 ? "Add tag" : "Add tags"),
        class: "tag-entry",
        size: 12,
        w: 120,
        value: typed,
        onChange: (text) => {
          const { add: more, left } = typedTags(text);
          setTyped(left);
          add(more);
        },
        onSubmit: finish,
      }),
      eachInRow(
        () => suggestedTags(tags(), mine(), typed()),
        (t) => t,
        (t) =>
          button({
            label: () => `#${t()}`,
            class: "flat",
            onClick: () => {
              setTyped("");
              add([t()]);
            },
          }),
        { gap: 2 },
      ),
    );
  };

  /** The project the note is in, if the window has any to choose from. */
  const projectRow = (id: string): UiNode => {
    const current = () => projects().find((p) => note() !== undefined && p.id === noteProject(note()!));
    const choices = memo(() => projects().filter((p) => p.completed === null || p.id === current()?.id));
    const name = (p: { title: string }) => p.title || "New project";
    return hstack(
      { gap: 6, align: "center", hidden: () => choices().length === 0 },
      icon({ name: "folder", size: 14, color: "$muted" }),
      select({
        options: () => [NO_PROJECT, ...choices().map(name)],
        value: () => (current() ? name(current()!) : NO_PROJECT),
        onChange: (chosen) => {
          const to = untrack(choices).find((p) => name(p) === chosen)?.id ?? null;
          if (to !== (untrack(current)?.id ?? null)) void db.update(id, filing(to)).catch(fail);
        },
      }),
    );
  };

  const editor = (id: string): UiNode => {
    const format = () => (note() ? formatOf(note()!) : "plain");
    const title = textControl();
    if (id === made) {
      made = null;
      setTimeout(() => title.focus());
    }
    return vstack(
      { gap: 6, padding: [12, 16], grow: 1 },
      hstack(
        { gap: 8, align: "center" },
        textField({ bind: { doc: id, path: "title" }, placeholder: "Title", class: "title", size: 20, control: title, grow: 1 }),
        select({
          options: () => noteFormats(format()).map(([, name]) => name),
          value: () => formatName(format()),
          onChange: (name) => {
            const f = formatNamed(name);
            if (f && f !== untrack(format)) void db.update(id, { format: f }).catch(fail);
          },
        }),
        button({ icon: "eye", label: "Preview", class: () => (reading() ? "primary" : ""), hidden: () => !canPreview(), onClick: () => setPreviewing(!previewing()) }),
        button({ icon: () => (archived() ? "archive-restore" : "archive"), label: () => (archived() ? "Unarchive" : "Archive"), onClick: () => void archive().catch(fail) }),
        button({ icon: "trash-2", label: "Delete", onClick: () => setConfirming(true) }),
      ),
      projectRow(id),
      tagRow(id),
      textArea({
        bind: { doc: id, path: "body" },
        placeholder: "Write something",
        // As in the Companion, only plain text isn't monospaced.
        class: () => (format() === "markdown" || isCode(format()) ? "note-mono" : "note-plain"),
        syntax: () => syntaxOf(format()),
        emoji: () => !isCode(format()),
        h: "fill",
        grow: 1,
        // It stays, with its undo history and its place.
        hidden: reading,
      }),
      preview({ id, hidden: () => !reading(), text: () => (note() ? noteField(note()!, "body") : ""), doc: note, docs: notes, open: follow, fail, fill: true }),
    );
  };

  const right = vstack(
    { grow: 1 },
    hstack(
      { gap: 8, padding: [8, 16], align: "center", hidden: () => problem() === "" },
      label({ text: problem, class: "err", grow: 1 }),
      button({ label: "Dismiss", onClick: () => setProblem("") }),
    ),
    hstack(
      { gap: 8, padding: [8, 16], align: "center", class: "done", hidden: () => done() === null },
      label({ text: () => done()?.text ?? "", grow: 1, truncate: true }),
      button({ label: "Undo", onClick: () => void undo().catch(fail) }),
      button({ icon: "x", label: "", onClick: () => setDone(null) }),
    ),
    each(
      () => (note() ? [note()!.id] : []),
      (id) => id,
      (id) => editor(id()),
      { grow: 1, hidden: () => note() === undefined },
    ),
    vstack(
      { grow: 1, align: "center", justify: "center", hidden: () => note() !== undefined },
      label({ text: () => (notes.ready() ? "No note selected" : ""), color: "$muted" }),
    ),
  );

  const confirm = dialog(
    { hidden: () => !confirming(), onCancel: () => setConfirming(false), gap: 14, padding: 20, w: 400 },
    label({ text: () => `Delete “${note() ? noteTitle(note()!) : "this note"}”?`, size: 18, weight: "bold" }),
    label({ text: "It's deleted from your other devices too. You can put it back from Deleted." }),
    hstack(
      { gap: 8, justify: "end" },
      button({ label: "Cancel", onClick: () => setConfirming(false) }),
      button({ label: "Delete", class: "danger", onClick: () => void remove().catch(fail) }),
    ),
  );

  return vstack({ grow: 1 }, hstack({ grow: 1, align: "stretch" }, strip, split({ ratio: 0.32, grow: 1 }, list, right)), confirm);
});

const stop = opens.onOpen(
  (id, type) => {
    if (type !== NOTE) return;
    setAsked(id);
    void main.raise();
  },
  (error) => {
    if (error) console.error("Notes stopped hearing of documents:", error.message);
  },
);
// Still listening, it would go on with no window, and show what it was sent nowhere.
void main.closed.then(stop);
