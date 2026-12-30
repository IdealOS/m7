// Notes: the notes that the Mac's Companion app has too, laid out as they are there.
//
// On the left the notes, most recently changed first, with a search (every word
// must match, in the title, text or tags) and a filter by tag. On the right the
// one chosen: its title, tags and text. The title and text are bound to the
// document, so there's no Save, and what's typed on two devices is merged.
//
// An archived note leaves the list, its search and the system's; the archive has a
// list and a search of its own. A deleted one is gone but for the database's history:
// Undo brings it back at once, and the History app later.
//
// They're the documents that the Editor writes (notes.ts says which), so one can
// be open in both. The Editor has more for writing: a preview, history, find and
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
  label,
  listStatus,
  memo,
  onCleanup,
  openWindow,
  select,
  signal,
  split,
  textArea,
  textControl,
  textField,
  untrack,
  virtualList,
  vstack,
  type AppAction,
  type Doc,
  type UiNode,
} from "moxonkit";
import { formatNamed, formatName, formatOf, isCode, nextAfter, syntaxOf } from "../../editor/src/library.ts";
import { allTags, parseTags, tagsOf } from "../../editor/src/tags.ts";
import { archiving, changedTags, findNotes, isArchived, newNote, NOTE, noteFormats, noteSnippet, noteTagLine, noteTitle, suggestedTags, typedTags } from "./notes.ts";

const ANY_TAG = "Any tag";
/** A row's height: its title and the start of its text, and its tags when any note shown has some. */
const ROW = 48;
const ROW_WITH_TAGS = 66;

/** What the window does by name, set once it's built. */
let actions = (): AppAction[] => [];

await openWindow({
  title: "Notes",
  width: 980,
  height: 680,
  style,
  menu: [{ action: "new-document" }, { action: "find" }, { action: "toggle-checkbox" }, { action: "notes.archive" }, { action: "delete" }],
  actions: () => actions(),
}, () => {
  const notes = db.live({ type: NOTE, where: { remote: { $exists: false } }, orderBy: [["$updated", "desc"]], limit: 10_000 });
  onCleanup(() => notes.close());

  const [search, setSearch] = signal("");
  const [picked, setPicked] = signal<string | null>(null);
  const [openId, setOpenId] = signal<string | null>(null);
  const [problem, setProblem] = signal("");
  const [confirming, setConfirming] = signal(false);
  const [inArchive, setInArchive] = signal(false);
  /** What was just done, and what takes it back. */
  const [done, setDone] = signal<{ text: string; undo: () => Promise<unknown> } | null>(null);
  const [now, setNow] = signal(Date.now());
  const clock = setInterval(() => setNow(Date.now()), 60_000);
  onCleanup(() => clearInterval(clock));
  const fail = (e: Error) => setProblem(e.message);

  /** The notes in the list there is now, before a search or a tag narrows it. */
  const listed = memo(() => notes().filter((d) => isArchived(d) === inArchive()));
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
  /** Show the archive, or the other notes, and one of them. */
  const showArchive = (on: boolean) => {
    if (on === untrack(inArchive)) return;
    setInArchive(on);
    setSearch("");
    setPicked(null);
    open(untrack(listed)[0]?.id ?? null);
  };

  /** The note just made, whose title is ready to type. */
  let made: string | null = null;
  const create = async () => {
    const d = await db.put(NOTE, newNote());
    setInArchive(false);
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
  const archived = () => note() !== undefined && isArchived(note()!);

  const searchField = textControl();
  actions = (): AppAction[] => [
    { id: "new-document", label: "New Note", run: () => void create().catch(fail) },
    findAction(searchField, "Find Note"),
    { id: "notes.archive", label: archived() ? "Take Out of Archive" : "Archive Note", enabled: note() !== undefined, run: () => void archive().catch(fail) },
    { id: "delete", label: "Delete Note…", enabled: note() !== undefined, run: () => setConfirming(true) },
  ];

  // --- The list ------------------------------------------------------------------

  const tagged = memo(() => shown().some((d) => tagsOf(d).length > 0));
  const row = (i: number) => {
    const d = () => shown()[i];
    const text = (of: (d: Doc) => string) => () => (d() ? of(d()!) : "");
    return vstack(
      { gap: 2, padding: [6, 12], hidden: () => d() === undefined },
      label({ text: text(noteTitle), weight: "bold", truncate: true }),
      label({ text: text((d) => `${agoText(d.updated, now())}  ${noteSnippet(d) || "No text"}`), size: 12, color: "$muted", truncate: true }),
      label({ text: text(noteTagLine), size: 12, color: "$muted", truncate: true, hidden: () => !d() || tagsOf(d()!).length === 0 }),
    );
  };
  const emptiness = () => {
    if (!notes.ready() || shown().length > 0) return "";
    if (search().trim() !== "" || tag() !== null) return "No notes found.";
    return inArchive() ? "Nothing is archived." : "No notes yet.";
  };
  const list = vstack(
    { grow: 1 },
    hstack(
      { gap: 8, padding: 10, align: "center" },
      label({ text: "Notes", size: 20, weight: "bold", grow: 1 }),
      button({ icon: "square-pen", label: "New", class: "primary", onClick: () => void create().catch(fail) }),
    ),
    hstack(
      { padding: [0, 10, 6, 10] },
      buttonGroup(
        {},
        { label: "Notes", class: () => (inArchive() ? "" : "primary"), onClick: () => showArchive(false) },
        { label: "Archived", class: () => (inArchive() ? "primary" : ""), onClick: () => showArchive(true) },
      ),
    ),
    hstack({ padding: [0, 10, 6, 10] }, textField({ search: true, placeholder: () => (inArchive() ? "Search the archive" : "Search"), control: searchField, value: search, onChange: setSearch, grow: 1 })),
    hstack(
      { padding: [0, 10, 6, 10], hidden: () => tags().length === 0 },
      select({ options: () => [ANY_TAG, ...tags()], value: () => tag() ?? ANY_TAG, onChange: (t) => setPicked(t === ANY_TAG ? null : t), grow: 1 }),
    ),
    listStatus({ loading: notes.loading, empty: emptiness, padding: [4, 12] }),
    virtualList(
      {
        count: () => shown().length,
        rowHeight: () => (tagged() ? ROW_WITH_TAGS : ROW),
        grow: 1,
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
        button({ icon: () => (archived() ? "archive-restore" : "archive"), label: () => (archived() ? "Unarchive" : "Archive"), onClick: () => void archive().catch(fail) }),
        button({ icon: "trash-2", label: "Delete", onClick: () => setConfirming(true) }),
      ),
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
      }),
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
    label({ text: "It's deleted from your other devices too. You can bring it back from History." }),
    hstack(
      { gap: 8, justify: "end" },
      button({ label: "Cancel", onClick: () => setConfirming(false) }),
      button({ label: "Delete", class: "danger", onClick: () => void remove().catch(fail) }),
    ),
  );

  return vstack({ grow: 1 }, split({ ratio: 0.32, grow: 1 }, list, right), confirm);
});
