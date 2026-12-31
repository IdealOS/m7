// History: every change made to the documents, in any app, and the way back.
//
// The list down the left is what was changed, newest first, a run of edits to one
// document as one row; or, for one document, its versions; or what's been deleted.
// The chosen row's change shows on the right, field by field. Undo takes back just
// that change and keeps later ones; Put Back makes the document what it was then.
// Both are changes themselves, so they show here and can be undone.
//
// The database keeps it all already (see docs/api.md, "History"); the `history`
// capability lets this app see and undo what other apps did.

import style from "./style.css";
import {
  agoText,
  button,
  buttonGroup,
  dateTimeText,
  db,
  each,
  effect,
  findAction,
  hstack,
  icon,
  label,
  listStatus,
  memo,
  onCleanup,
  openWindow,
  scroll,
  select,
  signal,
  split,
  textControl,
  textField,
  toggle,
  untrack,
  virtualList,
  vstack,
  type Hit,
  type IconName,
  type TimelineEntry,
} from "moxonkit";
import { appNames, changesOf, deletionOf, detail, fieldRows, headline, merged, typeName, versionBefore, versionsOf, type Change, type FieldRow, type Touched } from "./changes.ts";

const ROW = 52;
/** How often it asks whether anything has changed. */
const CHECK_MS = 5000;
/** The most entries one request gives. */
const MOST = 200;
const PAGE = 60;
const EVERY_APP = "All apps";

/** What the list shows: every change, what's deleted, or one document's versions. */
type View = { kind: "changes" } | { kind: "deleted" } | { kind: "document"; doc: Omit<Touched, "kind"> };

/** The chosen change's fields, or why there are none to show. */
interface Shown {
  rows: FieldRow[];
  note: string;
  /** Whether it's the document's latest version, which it is already. */
  latest: boolean;
}

const ICONS: Record<Touched["kind"], IconName> = { create: "plus", update: "pencil", delete: "trash-2", restore: "rotate-ccw" };

const searchField = textControl();

await openWindow({ title: "History", width: 940, height: 620, style, menu: [{ action: "find" }], actions: () => [findAction(searchField, "Find in History")] }, () => {
  const apps = db.live({ type: "App", limit: 200, fields: ["id", "name"] });
  onCleanup(() => apps.close());
  const names = memo(() => appNames(apps()));

  const [view, setView] = signal<View>({ kind: "changes" });
  const [entries, setEntries] = signal<TimelineEntry[]>([]);
  const [next, setNext] = signal<number | null>(null);
  /** The rows of a view that isn't every change. */
  const [others, setOthers] = signal<Change[]>([]);
  const [moreDeleted, setMoreDeleted] = signal(false);
  const [loading, setLoading] = signal(true);
  const [search, setSearch] = signal("");
  const [hits, setHits] = signal<Hit[]>([]);
  const [app, setApp] = signal(EVERY_APP);
  const [system, setSystem] = signal(false);
  const [chosenKey, setChosenKey] = signal<string | null>(null);
  /** Which of a change's documents is shown. */
  const [docId, setDocId] = signal<string | null>(null);
  const [shown, setShown] = signal<Shown>({ rows: [], note: "", latest: false });
  const [problem, setProblem] = signal("");
  /** What was just done, with the change set that takes it back. */
  const [done, setDone] = signal<{ text: string; set: number } | null>(null);
  const [busy, setBusy] = signal(false);
  const [now, setNow] = signal(Date.now());

  // --- Loading ---------------------------------------------------------------------

  /** Goes up when what's asked for changes, so answers to what isn't are dropped. */
  let asked = 0;
  let newest = 0;
  const failed = (what: string, err: unknown) => setProblem(`${what}: ${(err as Error).message}`);
  const filter = () => {
    const origin = [...names()].find(([, name]) => name === app())?.[0];
    return { ...(origin ? { origin } : {}), ...(system() ? { system: true } : {}) };
  };

  /** Load the view, or load it again: `keep` what's been scrolled to. */
  const load = async (keep: boolean) => {
    const mine = ++asked;
    const v = view();
    if (!keep) {
      setLoading(true);
      setEntries([]);
      setOthers([]);
      setNext(null);
    }
    try {
      if (v.kind === "changes") {
        const known = keep ? entries() : [];
        const r = await db.timeline({ ...filter(), limit: Math.min(MOST, Math.max(PAGE, known.length)) });
        if (mine !== asked) return;
        const older = known.length > r.entries.length;
        setEntries(merged(r.entries, known));
        if (!older) setNext(r.next ?? null);
        if (r.entries.length === 0) await loadMore();
      } else if (v.kind === "deleted") {
        const limit = Math.min(MOST, Math.max(PAGE, keep ? others().length : 0));
        const r = await db.deleted({ limit, ...(system() ? { system: true } : {}) });
        if (mine !== asked) return;
        setOthers(r.docs.map(deletionOf));
        setMoreDeleted(r.more ?? false);
      } else {
        const versions = await db.history(v.doc.id);
        if (mine !== asked) return;
        const last = versions.at(-1);
        setOthers(versionsOf({ ...v.doc, deleted: last?.kind === "delete" }, versions));
      }
    } catch (err) {
      if (mine === asked) failed("Couldn't read the history", err);
    } finally {
      if (mine === asked) setLoading(false);
    }
  };

  let fetching = false;
  /** The next page of the list, when it's scrolled to its end. */
  const loadMore = async () => {
    if (fetching) return;
    const mine = asked;
    fetching = true;
    try {
      if (view().kind === "deleted" && moreDeleted()) {
        const r = await db.deleted({ skip: others().length, limit: PAGE, ...(system() ? { system: true } : {}) });
        if (mine !== asked) return;
        setOthers([...others(), ...r.docs.map(deletionOf)]);
        setMoreDeleted(r.more ?? false);
      }
      // A page of a busy mailbox's changes can have none to show: go on to one that has.
      while (view().kind === "changes" && next() !== null) {
        const r = await db.timeline({ ...filter(), before: next()!, limit: PAGE });
        if (mine !== asked) return;
        setEntries([...entries(), ...r.entries]);
        setNext(r.next ?? null);
        if (r.entries.length > 0) break;
      }
    } catch (err) {
      if (mine === asked) failed("Couldn't read more", err);
    } finally {
      fetching = false;
    }
  };

  effect(() => {
    view();
    app();
    system();
    untrack(() => void load(false));
  });

  const check = async () => {
    setNow(Date.now());
    try {
      const top = (await db.timeline({ limit: 1, system: true })).entries[0]?.id ?? 0;
      if (top !== newest && newest !== 0) await load(true);
      newest = top;
    } catch {
      // The next one may do better; what's wrong shows when something is asked for.
    }
  };
  void check();
  const timer = setInterval(() => void check(), CHECK_MS);
  onCleanup(() => clearInterval(timer));

  // Search finds documents, to see one's versions; among the deleted, it narrows the list.
  let finding = 0;
  effect(() => {
    const text = search().trim();
    const mine = ++finding;
    if (text === "" || view().kind === "deleted") return setHits([]);
    db.find(text, { limit: 40, archived: true }).then(
      (found) => mine === finding && setHits(found),
      (err) => mine === finding && failed("Couldn't search", err),
    );
  });
  const searching = () => search().trim() !== "" && view().kind !== "deleted";

  const rows = memo((): Change[] => {
    if (view().kind === "changes") return changesOf(entries());
    const words = view().kind === "deleted" ? search().toLowerCase().split(/\s+/).filter(Boolean) : [];
    return others().filter((c) => words.every((w) => headline(c).toLowerCase().includes(w)));
  });
  const chosen = memo((): Change | null => (searching() ? null : (rows().find((c) => c.key === chosenKey()) ?? rows()[0] ?? null)));
  const doc = (): Touched | null => {
    const docs = chosen()?.docs ?? [];
    return docs.find((d) => d.id === docId()) ?? docs[0] ?? null;
  };

  const show = (v: View) => {
    setSearch("");
    setChosenKey(null);
    setProblem("");
    setDone(null);
    setView(v);
  };

  // --- What the chosen change did ----------------------------------------------------

  const target = memo(() => {
    const c = chosen();
    const d = doc();
    // The newest change too: this may not be the document's latest version any more.
    return c && d ? `${d.id} ${c.first} ${c.last} ${entries()[0]?.id ?? others()[0]?.last}` : "";
  });
  let reading = 0;
  effect(() => {
    const mine = ++reading;
    if (target() === "") return setShown({ rows: [], note: "", latest: false });
    const [c, d] = untrack(() => [chosen()!, doc()!]);
    void (async () => {
      const answer: Shown = { rows: [], note: "", latest: false };
      try {
        const versions = await db.history(d.id);
        answer.latest = versions.at(-1)?.change_set === c.last;
        if (d.kind === "delete" || d.kind === "restore") {
          answer.rows = fieldRows(await db.diff(d.id, 0, c.last));
          answer.note = d.kind === "delete" ? "What it held when it was deleted:" : "What it held when it came back:";
        } else {
          const { from, lost } = versionBefore(versions, c);
          answer.rows = fieldRows(await db.diff(d.id, from, c.last));
          if (lost) answer.note = "The version before this isn't kept any more. What it held then:";
          else if (answer.rows.length === 0) answer.note = "Nothing you'd see changed.";
        }
      } catch (err) {
        answer.note = `Couldn't read it: ${(err as Error).message}`;
      }
      if (mine === reading) setShown(answer);
    })();
  });

  // --- Going back --------------------------------------------------------------------

  const act = async (text: string, run: () => Promise<number>) => {
    if (busy()) return;
    setBusy(true);
    setProblem("");
    setDone(null);
    try {
      const set = await run();
      setDone({ text, set });
      await load(true);
    } catch (err) {
      failed("Couldn't do it", err);
    } finally {
      setBusy(false);
    }
  };
  const undo = () => {
    const c = chosen();
    if (!c) return;
    void act("Undone.", () => (c.edits > 1 ? db.undoEdits(c.docs[0]!.id, c.first, c.last) : db.undo(c.last)));
  };
  const putBack = () => {
    const [c, d] = [chosen(), doc()];
    if (c && d) void act(d.deleted ? `${d.title} is back.` : `${d.title} is as it was then.`, () => db.putBack(d.id, c.last));
  };
  /** Undoing a delete is the same as putting it back, which the other button does. */
  const canUndo = () => {
    const c = chosen();
    return c !== null && !c.undone && !(c.count === 1 && c.docs[0]?.kind === "delete");
  };
  const canPutBack = () => {
    const [c, d] = [chosen(), doc()];
    if (!c || !d) return false;
    return d.deleted || (d.kind !== "delete" && !shown().latest);
  };

  // --- The list ----------------------------------------------------------------------

  const tab = (text: string, kind: "changes" | "deleted") => ({
    label: text,
    onClick: () => show({ kind }),
    class: () => (view().kind === kind ? "primary" : ""),
  });
  const viewed = () => {
    const v = view();
    return v.kind === "document" ? v.doc : null;
  };

  const changeRow = (i: number) => {
    const c = () => rows()[i];
    return hstack(
      { gap: 10, align: "center", padding: [0, 12], hidden: () => c() === undefined },
      icon({ name: () => (c()?.undoes ? "undo-2" : ICONS[c()?.docs[0]?.kind ?? "update"]), size: 16, color: "$muted" }),
      vstack(
        { gap: 2, grow: 1 },
        label({ text: () => (c() ? headline(c()!) : ""), truncate: true }),
        label({ text: () => (c() ? `${detail(c()!, names())} · ${agoText(c()!.at, now())}` : ""), size: 12, color: "$muted", truncate: true }),
      ),
      hstack({ class: "chip", padding: [2, 8], hidden: () => !c()?.undone }, label({ text: "Undone", size: 11 })),
    );
  };
  const hitRow = (i: number) => {
    const h = () => hits()[i];
    return vstack(
      { gap: 2, justify: "center", padding: [0, 12], hidden: () => h() === undefined },
      label({ text: () => h()?.title || "Untitled", truncate: true }),
      label({ text: () => (h() ? typeName(h()!.type) : ""), size: 12, color: "$muted", truncate: true }),
    );
  };
  const openHit = (i: number) => {
    const h = hits()[i];
    if (h) show({ kind: "document", doc: { id: h.id, type: h.type, title: h.title || "Untitled", deleted: false } });
  };
  const emptiness = () => {
    if (searching()) return hits().length === 0 ? "No document matches." : "";
    if (rows().length > 0 || problem() !== "") return "";
    if (view().kind === "deleted") return search().trim() === "" ? "Nothing has been deleted." : "Nothing deleted matches.";
    return "No changes yet. What you add, edit and delete in any app shows here.";
  };

  const left = vstack(
    { grow: 1 },
    hstack(
      { gap: 8, padding: 10, align: "center", hidden: () => viewed() !== null },
      buttonGroup({}, tab("Changes", "changes"), tab("Recently Deleted", "deleted")),
    ),
    hstack(
      { gap: 8, padding: 10, align: "center", hidden: () => viewed() === null },
      button({ icon: "arrow-left", label: "All Changes", onClick: () => show({ kind: "changes" }) }),
      label({ text: () => viewed()?.title ?? "", weight: "bold", truncate: true, grow: 1 }),
    ),
    hstack(
      { padding: [0, 10, 8, 10] },
      textField({ search: true, placeholder: () => (view().kind === "deleted" ? "Search deleted" : "Find a document's history"), control: searchField, value: search, onChange: setSearch, grow: 1 }),
    ),
    listStatus({ loading: () => loading() && !searching(), empty: emptiness, padding: [8, 12] }),
    virtualList(
      { count: () => hits().length, rowHeight: ROW, grow: 1, hidden: () => !searching(), selectable: "single", selected: [], onSelectionChange: (r) => r[0] !== undefined && openHit(r[0]) },
      hitRow,
    ),
    virtualList(
      {
        count: () => rows().length,
        rowHeight: ROW,
        grow: 1,
        hidden: searching,
        selectable: "single",
        selected: () => {
          const c = chosen();
          const i = c ? rows().indexOf(c) : -1;
          return i >= 0 ? [i] : [];
        },
        onSelectionChange: (r) => {
          const c = rows()[r[0] ?? -1];
          if (!c || c.key === chosen()?.key) return;
          setChosenKey(c.key);
          setDocId(null);
          setProblem("");
          setDone(null);
        },
        onVisibleRows: (_first, last) => {
          if (last >= rows().length - 5) void loadMore();
        },
      },
      changeRow,
    ),
    hstack(
      { gap: 10, padding: 10, align: "center", hidden: () => viewed() !== null },
      select({ options: () => [EVERY_APP, ...[...new Set(names().values())].sort()], value: app, onChange: setApp, hidden: () => view().kind !== "changes" }),
      toggle({ label: "System changes", checked: system, onChange: setSystem }),
    ),
  );

  // --- The chosen change -------------------------------------------------------------

  const it = () => chosen();
  const several = () => (it() && it()!.docs.length > 1 ? it()!.docs : []);
  const side = (kind: () => string, text: () => string | null) =>
    vstack({ class: kind, padding: [6, 10], hidden: () => text() === null }, label({ text: () => text() ?? "", selectable: true }));
  const right = vstack(
    { grow: 1, hidden: () => it() === null },
    vstack(
      { gap: 4, padding: [14, 16, 8, 16] },
      label({ text: () => (it() ? headline(it()!) : ""), size: 18, weight: "bold" }),
      label({ text: () => (it() ? `${detail(it()!, names())} · ${dateTimeText(it()!.at)}` : ""), size: 12, color: "$muted" }),
    ),
    hstack(
      { gap: 8, padding: [4, 16], align: "center", wrap: true },
      button({ icon: "undo-2", label: () => ((it()?.edits ?? 1) > 1 ? "Undo These Edits" : "Undo This Change"), onClick: undo, hidden: () => !canUndo() }),
      button({ icon: "rotate-ccw", label: () => (doc()?.deleted ? "Bring Back" : "Put Back This Version"), class: () => (doc()?.deleted ? "primary" : ""), onClick: putBack, hidden: () => !canPutBack() }),
      button({ icon: "history", label: "All Versions", onClick: () => doc() && show({ kind: "document", doc: doc()! }), hidden: () => viewed() !== null }),
    ),
    hstack({ padding: [6, 16], hidden: () => problem() === "" }, label({ text: problem, class: "err", grow: 1 })),
    hstack(
      { gap: 8, padding: [6, 16], align: "center", hidden: () => done() === null },
      label({ text: () => done()?.text ?? "", color: "$muted" }),
      button({ label: "Take That Back", onClick: () => done() && void act("Taken back.", ((set) => () => db.undo(set))(done()!.set)) }),
    ),
    hstack(
      { gap: 6, padding: [6, 16], wrap: true, hidden: () => several().length === 0 },
      each(several, (d) => d.id, (d) => button({ label: () => d().title, onClick: () => setDocId(d().id), class: () => (doc()?.id === d().id ? "primary" : "") })),
      label({ text: () => `and ${(it()?.count ?? 0) - several().length} more`, color: "$muted", hidden: () => (it()?.count ?? 0) <= several().length }),
    ),
    scroll(
      { grow: 1 },
      vstack(
        { gap: 14, padding: [8, 16, 16, 16] },
        label({ text: () => shown().note, color: "$muted", hidden: () => shown().note === "" }),
        each(
          () => shown().rows,
          (r) => r.field,
          (r) => {
            const plain = () => doc()?.kind !== "update";
            return vstack(
              { gap: 4, padding: [0, 0, 14, 0] },
              label({ text: () => r().field, size: 12, weight: "bold", color: "$muted" }),
              side(() => "was", () => r().before),
              side(() => (plain() ? "plain" : "now"), () => r().after ?? (r().before === null ? "Empty" : null)),
            );
          },
        ),
      ),
    ),
  );
  const nothing = vstack(
    { grow: 1, align: "center", justify: "center", hidden: () => it() !== null },
    label({ text: () => (searching() ? "Choose a document to see its versions." : ""), color: "$muted" }),
  );

  return split({ ratio: 0.42, grow: 1 }, left, vstack({ grow: 1 }, right, nothing));
});
