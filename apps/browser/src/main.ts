// Documents: browse the database. Pick a type, search, narrow with filters, and
// inspect a document: its fields (pictures shown as pictures), its links
// (followable both ways) and its version history (any version can be shown as
// it was).
//
// It reads every type (its one grant) and changes nothing.

import {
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
  signal,
  split,
  textField,
  untrack,
  vstack,
  type Doc,
  type HistoryResult,
  type LinksResult,
  type TypesResult,
  type UiNode,
} from "@idealos/sdk";
import { MAX_PICTURES, pictures } from "./pictures.ts";
import { initiallyOpen, summary, toggled, treeRows, valueText, type TreeRow } from "./tree.ts";

/** How far each level of the tree is indented. */
const INDENT = 18;

/** The colour of a row's value: numbers, true and false, and links stand out;
 * null and the sizes of objects and arrays are muted. */
function valueColor(r: TreeRow): string {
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

function when(ms: number): string {
  return new Date(ms).toISOString().replace("T", " ").slice(0, 19);
}

function small(text: string | (() => string)): UiNode {
  return label({ text, size: 12, color: "$muted" });
}

await openWindow({ title: "Documents", width: 980, height: 620 }, () => {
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
      setDoc(d);
      setShownData(d.data);
      setVersion(null);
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

  // Types, with counts.
  const typeList = scroll(
    { padding: 10, gap: 4 },
    label({ text: "Types", weight: "bold", size: 13, color: "$muted" }),
    each(
      types,
      ([t]) => t,
      (entry) =>
        button({
          label: () => `${entry()[0]}  ${entry()[1]}`,
          w: "fill",
          class: () => (type() === entry()[0] ? "primary" : ""),
          onClick: () => {
            setType(entry()[0]);
            setFilters([]);
          },
        }),
      { gap: 4 },
    ),
    button({ label: "Refresh", onClick: () => void loadTypes() }),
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
    scroll(
      { grow: 1, gap: 4 },
      each(
        results,
        (d) => d.id,
        (d) =>
          button({
            label: () => `${d().type}: ${title(d())}`,
            w: "fill",
            color: () => (doc()?.id === d().id ? "$selection" : "$control"),
            onClick: () => void open(d().id),
          }),
        { gap: 4 },
      ),
    ),
  );

  // The inspector. Its fields are a tree; what's open belongs to the document
  // it was opened in, and another starts with each field's own object or array open.
  const [opened, setOpened] = signal<{ id: string; paths: Set<string> } | null>(null);
  const openPaths = () => {
    const o = opened();
    return o && o.id === doc()?.id ? o.paths : initiallyOpen(shownData() ?? {});
  };
  const toggle = (path: string) => {
    const d = doc();
    if (d) setOpened({ id: d.id, paths: toggled(openPaths(), path) });
  };
  const picturesIn = (field: string, v: unknown) => pictures(doc()?.type ?? "", field, v);
  const rows = () => {
    const data = shownData() ?? {};
    return treeRows(data, openPaths(), (field) => picturesIn(field, data[field]).length > 0);
  };
  const inspector = scroll(
    { padding: 10, gap: 8 },
    label({ text: () => (doc() ? `${doc()!.type} ${doc()!.id}` : "Pick a document"), weight: "bold" }),
    small(() => (doc() ? `Created ${when(doc()!.created)}, changed ${when(doc()!.updated)}` : "")),
    small(() => (version() !== null ? `As it was after change ${version()}` : "")),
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
    each(
      rows,
      (r) => r.path,
      (r) => {
        const container = () => r().kind === "object" || r().kind === "array";
        // A picture field shows its pictures (up to MAX_PICTURES), not their hashes.
        const pics = () => (r().kind === "pictures" ? picturesIn(r().key, r().value) : []);
        const shown = () => pics().slice(0, MAX_PICTURES).map((hash, i) => ({ hash, key: `${i}:${hash}` }));
        const more = () => r().kind === "more";
        return vstack(
          { gap: 4, padding: () => [0, 0, 0, r().depth * INDENT] },
          hstack(
            { gap: 4, align: "center" },
            button({
              icon: () => (r().open ? "chevron-down" : "chevron-right"),
              class: "flat",
              w: 24,
              h: 22,
              hidden: () => !container(),
              onClick: () => toggle(r().path),
            }),
            // Where a value's chevron would be, so keys line up.
            vstack({ w: 24, hidden: container }),
            label({
              text: () => (more() ? `… ${r().size} more` : r().key),
              size: 13,
              weight: () => (more() ? "normal" : "bold"),
              color: () => (more() ? "$muted" : "$text"),
            }),
            label({
              text: () => (container() ? summary(r()) : r().kind === "value" ? valueText(r().value) : ""),
              color: () => valueColor(r()),
              grow: 1,
            }),
          ),
          vstack(
            { gap: 6, align: "start", padding: [0, 0, 0, 28], hidden: () => pics().length === 0 },
            each(shown, (p) => p.key, (p) => image({ blob: () => p().hash, max_w: 360, max_h: 360, radius: 6 }), { gap: 6, align: "start" }),
          ),
          label({
            text: () => `and ${pics().length - MAX_PICTURES} more`,
            size: 12,
            color: "$muted",
            hidden: () => pics().length <= MAX_PICTURES,
          }),
        );
      },
      { gap: 2 },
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

  return split({ ratio: 0.2, grow: 1 }, typeList, split({ ratio: 0.5 }, middle, inspector));
});
