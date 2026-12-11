// Database: browse the database. Pick a type, search, narrow with filters, and
// inspect a document: its fields (pictures shown as pictures), its links
// (followable both ways) and its version history (any version can be shown as
// it was).
//
// It reads every type (its one grant) and changes nothing.

import {
  dateTimeText,
  button,
  db,
  each,
  effect,
  hstack,
  image,
  label,
  openWindow,
  request,
  scroll,
  select,
  setClipboard,
  signal,
  split,
  table,
  textField,
  treeModel,
  treeTable,
  untrack,
  virtualList,
  vstack,
  type Doc,
  type HistoryResult,
  type LinksResult,
  type TypesResult,
  type UiNode,
} from "@idealos/sdk";
import { MAX_PICTURES, pictures } from "./pictures.ts";
import { cellText, documentTree, initiallyOpen, typeText, type Field } from "./tree.ts";

/** A row of the fields' tree table. */
const ROW = 24;

/** The colour of a row's value: numbers, true and false, and links stand out;
 * null and the sizes of objects and arrays are muted. */
function valueColor(r: Field): string {
  if (r.kind !== "value") return "$muted";
  const v = r.value;
  if (v === null) return "$muted";
  if (typeof v === "number" || typeof v === "boolean" || (typeof v === "object" && "$link" in v)) return "$accent";
  return "$text";
}

type Op = "=" | "≠" | ">" | "<" | "contains" | "exists";
const OPS: Op[] = ["=", "≠", ">", "<", "contains", "exists"];
interface Filter {
  field: string;
  op: Op;
  value: string;
}

const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));

/** Typed text as a JSON value: a number, true, false or null if it reads as one. */
function parseValue(text: string): unknown {
  const t = text.trim();
  if (t === "true") return true;
  if (t === "false") return false;
  if (t === "null") return null;
  if (t !== "" && !Number.isNaN(Number(t))) return Number(t);
  return text;
}

/** The query language's form of a filter row. */
function condition(f: Filter): Record<string, unknown> {
  const v = parseValue(f.value);
  switch (f.op) {
    case "=":
      return { [f.field]: v };
    case "≠":
      return { [f.field]: { $ne: v } };
    case ">":
      return { [f.field]: { $gt: v } };
    case "<":
      return { [f.field]: { $lt: v } };
    case "contains":
      return { [f.field]: { $contains: v } };
    case "exists":
      return { [f.field]: { $exists: v !== false } };
  }
}

/** A short title for a document: its first short string field, or its id. */
function title(d: Doc): string {
  for (const key of ["title", "name", "subject", "caption"]) {
    const v = d.data[key];
    if (typeof v === "string" && v) return v;
  }
  const first = Object.values(d.data).find((v) => typeof v === "string" && v.length > 0 && v.length < 80);
  return typeof first === "string" ? first : d.id;
}

/** A change's time, to the second, in the app's language and time zone. */
const when = (ms: number) => dateTimeText(ms, undefined, true);

function small(text: string | (() => string)): UiNode {
  return label({ text, size: 12, color: "$muted" });
}

await openWindow({ title: "Database", width: 980, height: 620 }, () => {
  const [types, setTypes] = signal<[string, number][]>([]);
  const [type, setType] = signal<string | null>(null);
  const [search, setSearch] = signal("");
  const [filters, setFilters] = signal<Filter[]>([]);
  const [draft, setDraft] = signal<Filter>({ field: "", op: "=", value: "" });
  const [results, setResults] = signal<Doc[]>([]);
  const [message, setMessage] = signal("");
  const [doc, setDoc] = signal<Doc | null>(null);
  const [shownData, setShownData] = signal<Record<string, unknown> | null>(null);
  const [version, setVersion] = signal<number | null>(null);
  const [links, setLinks] = signal<LinksResult | null>(null);
  const [history, setHistory] = signal<HistoryResult["versions"]>([]);

  // The shown fields, as a tree table. What's open stays open by path as
  // another version is shown; another document starts with each field's own
  // object or array open.
  const picturesIn = (field: string, v: unknown) => pictures(doc()?.type ?? "", field, v);
  const tree = treeModel<Field>(
    documentTree(
      () => shownData() ?? {},
      (field) => picturesIn(field, (shownData() ?? {})[field]).length > 0,
    ),
  );
  const openFresh = (data: Record<string, unknown>) => {
    tree.collapseAll();
    for (const path of initiallyOpen(data)) tree.setOpen(path, true);
  };

  const loadTypes = async () => {
    try {
      const t = await request<TypesResult>("db", "types", null);
      setTypes(Object.entries(t.types).sort((a, b) => a[0].localeCompare(b[0])));
    } catch (e) {
      setMessage(errorText(e));
    }
  };

  const run = async () => {
    const t = type();
    const words = search().trim();
    try {
      let docs: Doc[];
      if (words) {
        docs = await db.search(words, t ? { type: t, limit: 100 } : { limit: 100 });
        // Filters narrow a search too, by checking each result.
        const fs = filters();
        if (fs.length > 0 && t) {
          const allowed = new Set((await db.query({ type: t, where: { $and: fs.map(condition) }, limit: 10000 })).map((d) => d.id));
          docs = docs.filter((d) => allowed.has(d.id));
        }
      } else if (t) {
        const where = filters().length > 0 ? { $and: filters().map(condition) } : {};
        docs = await db.query({ type: t, where, orderBy: [["updated", "desc"]], limit: 100 });
      } else {
        docs = [];
      }
      setResults(docs);
      setMessage(docs.length === 100 ? "Showing the first 100." : `${docs.length} found.`);
    } catch (e) {
      setMessage(errorText(e));
    }
  };

  const open = async (id: string) => {
    try {
      const d = await db.get(id);
      const fresh = doc()?.id !== d.id;
      setDoc(d);
      setShownData(d.data);
      setVersion(null);
      if (fresh) openFresh(d.data);
      setLinks(await request<LinksResult>("db", "links", { id }));
      setHistory((await request<HistoryResult>("db", "history", { id })).versions);
    } catch (e) {
      setMessage(errorText(e));
    }
  };

  const showVersion = async (changeSet: number) => {
    const d = doc();
    if (!d) return;
    try {
      const at = await request<{ data: Record<string, unknown> }>("db", "at", { id: d.id, change_set: changeSet });
      setShownData(at.data);
      setVersion(changeSet);
    } catch (e) {
      setMessage(errorText(e));
    }
  };

  effect(() => {
    type();
    filters();
    untrack(() => void run());
  });
  void loadTypes();

  // Types, with counts: the sidebar.
  const typeRow = (i: number) => types()[i];
  const typeList = vstack(
    { gap: 6, padding: 10 },
    hstack(
      { gap: 6, align: "center" },
      label({ text: "Types", weight: "bold", size: 13, color: "$muted", grow: 1 }),
      button({ icon: "refresh-cw", class: "flat", w: 24, h: 22, onClick: () => void loadTypes() }),
    ),
    virtualList(
      {
        count: () => types().length,
        rowHeight: ROW,
        grow: 1,
        selectable: "single",
        selected: () => {
          const i = types().findIndex(([t]) => t === type());
          return i < 0 ? [] : [i];
        },
        onSelectionChange: (picked) => {
          const t = typeRow(picked[0] ?? -1)?.[0];
          if (t !== undefined && t !== type()) {
            setType(t);
            setFilters([]);
          }
        },
      },
      (i) =>
        hstack(
          { gap: 8, align: "center", padding: [0, 8] },
          label({ text: () => typeRow(i)?.[0] ?? "", truncate: true, grow: 1 }),
          label({ text: () => String(typeRow(i)?.[1] ?? ""), size: 12, color: "$muted" }),
        ),
    ),
  );

  // Search, filters, results.
  const middle = vstack(
    { padding: 10, gap: 8, grow: 1 },
    hstack(
      { gap: 8 },
      textField({ placeholder: "Search every document", value: search, onChange: setSearch, onSubmit: () => void run(), grow: 1 }),
      button({ label: "Search", onClick: () => void run() }),
    ),
    hstack(
      { gap: 6, align: "center", hidden: () => type() === null },
      textField({ placeholder: "field", w: 110, value: () => draft().field, onChange: (v) => setDraft({ ...draft(), field: v }) }),
      select({ options: OPS, value: () => draft().op, onChange: (v) => setDraft({ ...draft(), op: v as Op }) }),
      textField({ placeholder: "value", w: 110, value: () => draft().value, onChange: (v) => setDraft({ ...draft(), value: v }) }),
      button({
        label: "Add filter",
        onClick: () => {
          if (draft().field.trim()) {
            setFilters([...filters(), { ...draft(), field: draft().field.trim() }]);
            setDraft({ field: "", op: "=", value: "" });
          }
        },
      }),
    ),
    each(
      () => filters().map((f, i) => ({ f, i })),
      ({ f, i }) => `${i}:${f.field}${f.op}${f.value}`,
      (item) =>
        hstack(
          { gap: 6, align: "center" },
          small(() => `${item().f.field} ${item().f.op} ${item().f.op === "exists" ? "" : item().f.value}`),
          button({ label: "Remove", onClick: () => setFilters(filters().filter((_, j) => j !== item().i)) }),
        ),
      { gap: 4 },
    ),
    small(message),
    table(
      {
        count: () => results().length,
        rowHeight: ROW,
        grow: 1,
        columns: [
          { key: "title", title: "Title", width: 100, grow: 1 },
          { key: "type", title: "Type", width: 80 },
          { key: "changed", title: "Changed", width: 140 },
        ],
        selectable: "single",
        selected: () => {
          const i = results().findIndex((d) => d.id === doc()?.id);
          return i < 0 ? [] : [i];
        },
        onSelectionChange: (picked) => {
          const d = results()[picked[0] ?? -1];
          if (d && d.id !== doc()?.id) void open(d.id);
        },
      },
      (i) => {
        const d = () => results()[i];
        return hstack(
          { align: "center" },
          label({ text: () => (d() ? title(d()!) : ""), truncate: true }),
          label({ text: () => d()?.type ?? "", color: "$muted", truncate: true }),
          label({ text: () => (d() ? when(d()!.updated).slice(0, 16) : ""), color: "$muted", truncate: true }),
        );
      },
    ),
  );

  // The inspector: the document's header, its fields as a tree table, and
  // under them its pictures, links and history.
  // The row right-clicked (a right-click selects it first): what's copied.
  const [chosen, setChosen] = signal<Field | undefined>(undefined);
  const pictureFields = () => {
    const data = shownData() ?? {};
    return Object.entries(data)
      .map(([field, v]) => ({ field, hashes: picturesIn(field, v) }))
      .filter((p) => p.hashes.length > 0);
  };
  const cell = (text: () => string, color: string | (() => string) = "$text") => label({ text, color, truncate: true });
  const fields = treeTable(
    {
      tree,
      rowHeight: ROW,
      grow: 1,
      hidden: () => doc() === null,
      columns: [
        { key: "field", title: "Field", width: 100, grow: 1 },
        { key: "value", title: "Value", width: 132, grow: 2 },
        { key: "type", title: "Type", width: 64 },
      ],
      onSelect: (_, f) => setChosen(f),
      onActivate: (f) => {
        const link = (f.value as { $link?: unknown } | null)?.$link;
        if (f.kind === "value" && typeof link === "string") void open(link);
      },
      contextMenu: ["Copy value"],
      onContextMenu: () => {
        const f = chosen();
        if (f && f.kind !== "more") void setClipboard(typeof f.value === "string" ? f.value : String(JSON.stringify(f.value, null, 2)));
      },
    },
    (f) => [
      label({
        text: () => (f() ? (f()!.kind === "more" ? `… ${f()!.size} more` : f()!.key) : ""),
        weight: () => (f()?.kind === "more" ? "normal" : "bold"),
        color: () => (f()?.kind === "more" ? "$muted" : "$text"),
        truncate: true,
      }),
      cell(
        () => (f() ? cellText(f()!, f()!.kind === "pictures" ? picturesIn(f()!.key, f()!.value).length : 0) : ""),
        () => (f() ? valueColor(f()!) : "$text"),
      ),
      cell(() => (f() ? typeText(f()!) : ""), "$muted"),
    ],
  );
  const header = vstack(
    { padding: 10, gap: 6 },
    label({ text: () => (doc() ? `${doc()!.type} ${doc()!.id}` : "Pick a document"), weight: "bold" }),
    small(() => (doc() ? `Created ${when(doc()!.created)}, changed ${when(doc()!.updated)}` : "")),
    label({ text: () => `As it was after change ${version()}`, size: 12, color: "$muted", hidden: () => version() === null }),
    button({
      label: "Back to now",
      hidden: () => version() === null,
      onClick: () => {
        const d = doc();
        if (d) {
          setShownData(d.data);
          setVersion(null);
        }
      },
    }),
  );
  const below = scroll(
    { padding: 10, gap: 8 },
    // A picture field shows its pictures (up to MAX_PICTURES), not their hashes.
    each(
      pictureFields,
      (p) => p.field,
      (p) => {
        const shown = () => p().hashes.slice(0, MAX_PICTURES).map((hash, i) => ({ hash, key: `${i}:${hash}` }));
        return vstack(
          { gap: 6, align: "start" },
          label({ text: () => p().field, weight: "bold", size: 13, color: "$muted" }),
          each(shown, (s) => s.key, (s) => image({ blob: () => s().hash, max_w: 360, max_h: 360, radius: 6 }), { gap: 6, align: "start" }),
          label({
            text: () => `and ${p().hashes.length - MAX_PICTURES} more`,
            size: 12,
            color: "$muted",
            hidden: () => p().hashes.length <= MAX_PICTURES,
          }),
        );
      },
      { gap: 8 },
    ),
    label({ text: "Links", weight: "bold", size: 13, color: "$muted", hidden: () => !links() }),
    each(
      () => links()?.outgoing ?? [],
      (l) => `out:${l.path}`,
      (l) => button({ label: () => `${l().path} → ${l().id}${l().exists ? "" : " (gone)"}`, onClick: () => l().exists && void open(l().id) }),
      { gap: 4 },
    ),
    each(
      () => links()?.incoming ?? [],
      (b) => `in:${b.id}:${b.path}`,
      (b) => button({ label: () => `${b().type} ${b().id} (${b().path}) → here`, onClick: () => void open(b().id) }),
      { gap: 4 },
    ),
    label({ text: "History", weight: "bold", size: 13, color: "$muted", hidden: () => history().length === 0 }),
    each(
      history,
      (v) => String(v.change_set),
      (v) =>
        button({
          label: () => `${when(v().at)}  ${v().kind} by ${v().origin}`,
          onClick: () => void showVersion(v().change_set),
        }),
      { gap: 4 },
    ),
  );

  const inspector = vstack({ grow: 1 }, header, split({ vertical: true, ratio: 0.6, grow: 1 }, fields, below));

  return split({ ratio: 0.2, grow: 1 }, typeList, split({ ratio: 0.5 }, middle, inspector));
});
