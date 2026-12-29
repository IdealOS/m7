// Database: browse the database. Pick a type or a smart list (a saved query:
// clauses joined by and and or, in one type or every type), make smart lists,
// and inspect a document: its fields (pictures shown as pictures), its links
// (followable both ways) and its version history (any version can be shown as
// it was).
//
// Ask turns a question in plain words into a query with the on-device language
// model, and shows what it finds in Email, Contact and Track documents.
//
// It reads every type and changes nothing but its own smart lists. Open with
// shows a document in an app that opens its type (Mail for an email, Reader
// for a PDF).

import style from "./style.css";
import {
  dateTimeText,
  batch,
  button,
  db,
  each,
  effect,
  hstack,
  icon,
  image,
  label,
  memo,
  menu,
  onCleanup,
  opens,
  openWindow,
  request,
  scroll,
  select,
  setClipboard,
  signal,
  smartLists,
  split,
  stored,
  table,
  textControl,
  textField,
  treeModel,
  treeTable,
  untrack,
  virtualList,
  vstack,
  type Doc,
  type HistoryResult,
  type LinksResult,
  type SchemasResult,
  type TextControl,
  type TypesResult,
  type UiNode,
} from "@idealos/sdk";
import { columnWidths, EXAMPLES, cellText as sqlCell, rowDoc, runFailure, summary, writeFailure, type Asking, type SqlResult } from "./ask.ts";
import { MAX_PICTURES, pictures } from "./pictures.ts";
import { commonFields, commonValues, listFields, matching, schemaFields, type TypeFields } from "./suggest.ts";
import { cellText, documentTree, initiallyOpen, typeText, type Field } from "./tree.ts";

const {
  complete,
  groups,
  hasTag,
  JOINS,
  OPS,
  plan,
  queriesFrom,
  QUERIES_KEY,
  suggestedName,
  tagCounts,
  TAGS,
  toggleTag,
  topField,
  valueCounts,
  where,
  withoutQuery,
  withQuery,
} = smartLists;
type Filter = smartLists.Filter;
type Join = smartLists.Join;
type Op = smartLists.Op;
type SavedQuery = smartLists.SavedQuery;

/** The most tags offered to pick documents by. */
const MAX_TAGS = 30;

/** A row of the fields' tree table, and of the sidebar's lists. */
const ROW = 24;

/** The most documents a query shows. */
const LIMIT = 100;
/** How long after a change to look again, in milliseconds. */
const RUN_DELAY = 250;
/** The most fields or values offered as a clause is typed. */
const MAX_SUGGESTIONS = 12;
/** When looking in every type, how many of the types with a field are sampled
 * for its common values (the biggest), and how many documents of each. */
const MAX_SAMPLED_TYPES = 6;
const VALUE_SAMPLE = 500;
/** The most smart lists shown before their list scrolls. */
const MAX_SAVED_ROWS = 10;
/** The width of a clause's first column: "where", or how it joins. */
const JOIN_W = 52;
/** The "Look in" choice for every type. */
const EVERY_TYPE = "Every type";
/** The fields asked for when looking in every type: enough for a title. */
const TITLE_FIELDS = ["title", "name", "subject", "caption"];
/** A clause not yet filled in. */
const BLANK: Filter = { field: "", op: "=", value: "" };

/** What the middle shows: a type's documents, or a smart list (by its saved
 * name, or null when it's new). */
type View = { kind: "type"; type: string } | { kind: "list"; name: string | null } | { kind: "ask" };

/** The box of a clause being typed in. */
interface Active {
  clause: number;
  box: "field" | "value";
}

/** The colour of a row's value: numbers, true and false, and links stand out;
 * null and the sizes of objects and arrays are muted. */
function valueColor(r: Field): string {
  if (r.kind !== "value") return "$muted";
  const v = r.value;
  if (v === null) return "$muted";
  if (typeof v === "number" || typeof v === "boolean" || (typeof v === "object" && "$link" in v)) return "$accent";
  return "$text";
}

const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));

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

await openWindow({ title: "Database", width: 980, height: 620, style }, () => {
  const [types, setTypes] = signal<[string, number][]>([]);
  // Each type's fields, from its schema: what clauses offer and what a query
  // in every type asks each type.
  const [schemas, setSchemas] = signal<Map<string, TypeFields>>(new Map());
  // What the middle shows: a type's documents, or a smart list (saved, by its
  // name, or new and not yet saved).
  const [view, setView] = signal<View>({ kind: "list", name: null });
  // The query shown: the type it looks in (null: every type), its clauses, and
  // the name to save it under.
  const [lookIn, setLookIn] = signal<string | null>(null);
  const [filters, setFilters] = signal<Filter[]>([]);
  const [name, setName] = signal("");
  // The box of a clause being typed in, which offers what fits.
  const [active, setActive] = signal<Active | null>(null);
  const [results, setResults] = signal<Doc[]>([]);
  const [message, setMessage] = signal("");
  const [doc, setDoc] = signal<Doc | null>(null);
  const [shownData, setShownData] = signal<Record<string, unknown> | null>(null);
  const [version, setVersion] = signal<number | null>(null);
  const [links, setLinks] = signal<LinksResult | null>(null);
  const [history, setHistory] = signal<HistoryResult["versions"]>([]);
  // The installed apps, for Open with: which open each type.
  const [apps, setApps] = signal<{ data: Record<string, unknown> }[]>([]);
  // The smart lists kept in the sidebar.
  const saved = stored<SavedQuery[]>(QUERIES_KEY, queriesFrom);
  // The tags used by the picked type's documents, with how many have each.
  const [tags, setTags] = signal<[string, number][]>([]);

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
  const loadSchemas = async () => {
    try {
      const s = await request<SchemasResult>("db", "schemas", null);
      setSchemas(new Map(Object.entries(s.schemas).map(([t, schema]) => [t, schemaFields(schema)])));
    } catch (e) {
      setMessage(errorText(e));
    }
  };

  // Each run's number: an answer to an older run (the type or the clauses
  // changed meanwhile) is dropped.
  let runs = 0;
  const run = async () => {
    const n = ++runs;
    const t = lookIn();
    const fs = filters();
    try {
      let docs: Doc[];
      if (t) {
        docs = await db.query({ type: t, where: where(fs), fields: listFields(TITLE_FIELDS, schemas().get(t)), orderBy: [["updated", "desc"]], limit: LIMIT });
      } else {
        if (groups(fs).length === 0) {
          setResults([]);
          setMessage("Pick a type to look in, or add a clause.");
          return;
        }
        // Every type: each type that has the fields asked about, newest first.
        const asks = plan(fs, types().filter(([, count]) => count > 0).map(([type]) => type), (type) => schemas().get(type)?.fields);
        const found = await Promise.all(
          asks.map((a) => db.query({ type: a.type, where: a.where, fields: TITLE_FIELDS, orderBy: [["updated", "desc"]], limit: LIMIT })),
        );
        docs = found
          .flat()
          .sort((a, b) => b.updated - a.updated)
          .slice(0, LIMIT);
      }
      if (n !== runs) return;
      setResults(docs);
      setMessage(docs.length === LIMIT ? `Showing the newest ${LIMIT}.` : `${docs.length} found.`);
    } catch (e) {
      if (n === runs) setMessage(errorText(e));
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

  // Look again a moment after the type or a clause changes, so typing a value
  // doesn't ask the database at each key.
  let soon: number | undefined;
  effect(() => {
    lookIn();
    where(filters());
    if (soon !== undefined) clearTimeout(soon);
    soon = setTimeout(() => {
      soon = undefined;
      void run();
    }, RUN_DELAY);
  });
  void loadTypes();
  void loadSchemas();
  db.query({ type: "App", fields: ["id", "name", "opens"], limit: 1000 }).then(setApps, () => {});

  /** The apps that open the shown document's type. */
  const openers = memo((): opens.AppChoice[] => (doc() ? opens.appsOpening(apps(), doc()!.type) : []));
  /** Show document `id` in app `app` (by id), or in the app for its type. */
  const openIn = (id: string, app?: string) =>
    opens.open(id, undefined, app).catch((e: unknown) => setMessage(errorText(e)));

  // The picked type's tags, for picking documents by tag.
  let tagsAsked = 0;
  effect(() => {
    const t = lookIn();
    const n = ++tagsAsked;
    setTags([]);
    if (!t) return;
    db.query({ type: t, where: { [TAGS]: { $exists: true } }, fields: [TAGS], limit: 10000 }).then(
      (docs) => n === tagsAsked && setTags(tagCounts(docs)),
      () => {},
    );
  });

  // What a clause's field box offers: the fields of the type looked in (or of
  // every type, the most common first). A type without a schema offers the
  // fields its documents shown have.
  const fieldOptions = memo(() => {
    const t = lookIn();
    if (t && !schemas().has(t)) return [...new Set(results().flatMap((d) => Object.keys(d.data)))].sort();
    const scope = t ? types().filter(([type]) => type === t) : types();
    return commonFields(scope.length > 0 ? scope : t ? [[t, 1]] : [], (type) => schemas().get(type));
  });

  // What a clause's value box offers: the values its field's schemas list,
  // then those the field most often holds, from a sample of each type that has
  // it (the biggest few, when looking in every type). Kept per type and field.
  const valuesKnown = new Map<string, string[]>();
  const [values, setValues] = signal<{ key: string; options: string[] }>({ key: "", options: [] });
  let valuesAsked = 0;
  effect(() => {
    const a = active();
    const field = a ? topField(filters()[a.clause]?.field ?? "") : "";
    const t = lookIn();
    const key = `${t ?? ""}\u0000${field}`;
    if (!field || !a || a.box !== "value") return;
    const known = valuesKnown.get(key);
    if (known) return setValues({ key, options: known });
    const n = ++valuesAsked;
    const sampled = (t ? [t] : types().filter(([type, count]) => count > 0 && schemas().get(type)?.fields.has(field)).map(([type]) => type))
      .sort((x, y) => (types().find(([z]) => z === y)?.[1] ?? 0) - (types().find(([z]) => z === x)?.[1] ?? 0))
      .slice(0, MAX_SAMPLED_TYPES);
    const enums = [...new Set(sampled.flatMap((type) => schemas().get(type)?.enums.get(field) ?? []))];
    untrack(() =>
      Promise.all(
        sampled.map((type) =>
          db
            .query({ type, where: { [field]: { $exists: true } }, fields: [field], orderBy: [["updated", "desc"]], limit: VALUE_SAMPLE })
            .catch(() => [] as Doc[]),
        ),
      ).then((found) => {
        const options = commonValues(enums, valueCounts(found.flat(), field));
        valuesKnown.set(key, options);
        if (n === valuesAsked) setValues({ key, options });
      }),
    );
  });

  /** The suggestions for the box being typed in. */
  const suggestions = memo(() => {
    const a = active();
    const f = a ? filters()[a.clause] : undefined;
    if (!a || !f) return [];
    if (a.box === "field") return matching(fieldOptions(), f.field, MAX_SUGGESTIONS);
    const key = `${lookIn() ?? ""}\u0000${topField(f.field)}`;
    return values().key === key ? matching(values().options, f.value, MAX_SUGGESTIONS) : [];
  });

  // Each clause's boxes, to put the keyboard in the one to type in next.
  const controls = new Map<number, { field: TextControl; value: TextControl }>();
  /** Type in clause `clause`'s `box` next, once its row is there. */
  const typeIn = (a: Active) => {
    setActive(a);
    setTimeout(() => controls.get(a.clause)?.[a.box].focus(), 0);
  };
  const setClause = (i: number, change: Partial<Filter>) => setFilters(filters().map((f, j) => (j === i ? { ...f, ...change } : f)));
  const addClause = () => {
    const fs = filters();
    setFilters([...fs, fs.length === 0 ? { ...BLANK } : { ...BLANK, join: "and" }]);
    typeIn({ clause: fs.length, box: "field" });
  };
  const removeClause = (i: number) => {
    const out = filters().filter((_, j) => j !== i);
    if (out[0]?.join) out[0] = { field: out[0].field, op: out[0].op, value: out[0].value };
    setFilters(out);
    setActive(null);
  };
  /** A suggestion was picked for the active box: a field moves on to its value. */
  const pick = (text: string) => {
    const a = active();
    if (!a) return;
    if (a.box === "field") {
      const f = filters()[a.clause];
      setClause(a.clause, { field: text, op: text === TAGS ? "has" : f?.op === "has" ? "=" : (f?.op ?? "=") });
      typeIn({ clause: a.clause, box: "value" });
    } else {
      setClause(a.clause, { value: text });
      setActive(null);
    }
  };

  /** Show `q`: a saved smart list, a type's documents, or a new smart list. */
  const show = (v: View, q: SavedQuery) => {
    batch(() => {
      setView(v);
      setLookIn(q.type);
      setFilters(q.filters.map((f) => ({ ...f })));
      setName(v.kind === "list" && v.name ? v.name : "");
      setActive(null);
      setResults([]);
      setMessage("");
    });
    if (v.kind === "list" && v.name === null) typeIn({ clause: 0, box: "field" });
  };
  const newList = () => show({ kind: "list", name: null }, { name: "", type: null, filters: [{ ...BLANK }] });
  const save = () => {
    const n = name().trim();
    if (!n) {
      setName(suggestedName(lookIn(), filters()));
      setMessage("Name the smart list, then save it.");
      return;
    }
    const v = view();
    const old = v.kind === "list" && v.name ? v.name : n;
    saved.save(withQuery(saved.value(), { name: n, type: lookIn(), filters: filters().filter(complete) }, old));
    setView({ kind: "list", name: n });
    setMessage(`Saved as "${n}".`);
  };
  const remove = (n: string) => {
    saved.save(withoutQuery(saved.value(), n));
    const v = view();
    if (v.kind === "list" && v.name === n) setView({ kind: "list", name: null });
  };

  // The sidebar: a section of smart lists and a section of types, each a list.
  const savedRow = (i: number) => saved.value()[i];
  const askButton = hstack(
    { padding: [10, 10, 0, 10] },
    button({
      label: "Ask a question",
      icon: "sparkles",
      w: "fill",
      class: () => (view().kind === "ask" ? "primary" : "flat"),
      onClick: () => setView({ kind: "ask" }),
    }),
  );
  const savedSection = vstack(
    { gap: 4, padding: [10, 10, 0, 10] },
    label({ text: "Saved", weight: "bold", size: 13, color: "$muted" }),
    label({ text: "No smart lists yet.", size: 12, color: "$muted", hidden: () => saved.value().length > 0 }),
    virtualList(
      {
        count: () => saved.value().length,
        rowHeight: ROW,
        h: () => Math.min(saved.value().length, MAX_SAVED_ROWS) * ROW,
        hidden: () => saved.value().length === 0,
        selectable: "single",
        selected: () => {
          const v = view();
          const i = v.kind === "list" ? saved.value().findIndex((q) => q.name === v.name) : -1;
          return i < 0 ? [] : [i];
        },
        onSelectionChange: (picked) => {
          const q = savedRow(picked[0] ?? -1);
          const v = view();
          if (q && !(v.kind === "list" && v.name === q.name)) show({ kind: "list", name: q.name }, q);
        },
        contextMenu: ["Delete"],
        onContextMenu: () => {
          const v = view();
          if (v.kind === "list" && v.name) remove(v.name);
        },
      },
      (i) =>
        hstack(
          { gap: 8, align: "center", padding: [0, 8] },
          icon({ name: "list-filter", size: 14, color: "$muted" }),
          label({ text: () => savedRow(i)?.name ?? "", truncate: true, grow: 1 }),
        ),
    ),
    button({ label: "New smart list", icon: "plus", class: "flat", w: "fill", onClick: newList }),
  );

  const typeRow = (i: number) => types()[i];
  const typeSection = vstack(
    { gap: 6, padding: 10, grow: 1 },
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
          const v = view();
          const i = v.kind === "type" ? types().findIndex(([t]) => t === v.type) : -1;
          return i < 0 ? [] : [i];
        },
        onSelectionChange: (picked) => {
          const t = typeRow(picked[0] ?? -1)?.[0];
          const v = view();
          if (t !== undefined && !(v.kind === "type" && v.type === t)) show({ kind: "type", type: t }, { name: "", type: t, filters: [] });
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

  // A clause: how it joins the one before, its field, how it compares, its
  // value, and under it what fits the box being typed in.
  const clauseRow = (i: number) => {
    const f = () => filters()[i] ?? BLANK;
    const boxes = { field: textControl(), value: textControl() };
    controls.set(i, boxes);
    onCleanup(() => controls.get(i) === boxes && controls.delete(i));
    return vstack(
      { gap: 4 },
      hstack(
        { gap: 6, align: "center" },
        label({ text: "where", color: "$muted", w: JOIN_W, min_w: JOIN_W, hidden: () => i !== 0 }),
        select({ options: JOINS, w: JOIN_W, hidden: () => i === 0, value: () => f().join ?? "and", onChange: (v) => setClause(i, { join: v as Join }) }),
        textField({
          control: boxes.field,
          placeholder: "field",
          w: 100,
          min_w: 70,
          value: () => f().field,
          onChange: (v) => {
            setClause(i, { field: v });
            setActive({ clause: i, box: "field" });
          },
          onSubmit: () => typeIn({ clause: i, box: "value" }),
        }),
        select({ options: OPS, w: 70, min_w: 60, value: () => f().op, onChange: (v) => setClause(i, { op: v as Op }) }),
        textField({
          control: boxes.value,
          placeholder: "value",
          w: 72,
          min_w: 60,
          grow: 1,
          hidden: () => f().op === "exists",
          value: () => f().value,
          onChange: (v) => {
            setClause(i, { value: v });
            setActive({ clause: i, box: "value" });
          },
          onSubmit: () => setActive(null),
        }),
        button({ icon: "x", class: "flat", w: 24, min_w: 24, h: 22, onClick: () => removeClause(i) }),
      ),
      // What fits the box being typed in: a click fills it in.
      hstack(
        { gap: 4, align: "center", wrap: true, padding: [0, 0, 0, JOIN_W + 6], hidden: () => active()?.clause !== i || suggestions().length === 0 },
        label({ text: () => (active()?.box === "field" ? "Fields" : "Values"), size: 12, color: "$muted" }),
        ...Array.from({ length: MAX_SUGGESTIONS }, (_, k) =>
          button({
            label: () => suggestions()[k] ?? "",
            class: "flat",
            hidden: () => suggestions()[k] === undefined,
            onClick: () => {
              const s = suggestions()[k];
              if (s !== undefined) pick(s);
            },
          }),
        ),
      ),
    );
  };

  // The query: its name, the type it looks in, its clauses; then its results.
  const middle = vstack(
    { padding: 10, gap: 8, grow: 1 },
    hstack(
      { gap: 8, align: "center" },
      textField({
        placeholder: () => (view().kind === "type" ? "Name, to keep it as a smart list" : "Smart list name"),
        value: name,
        onChange: setName,
        onSubmit: save,
        grow: 1,
      }),
      button({ label: "Save", icon: "save", class: "primary", onClick: save }),
      button({
        icon: "trash-2",
        class: "flat",
        w: 28,
        hidden: () => {
          const v = view();
          return !(v.kind === "list" && v.name !== null);
        },
        onClick: () => {
          const v = view();
          if (v.kind === "list" && v.name) remove(v.name);
        },
      }),
    ),
    hstack(
      { gap: 6, align: "center" },
      label({ text: "Look in", color: "$muted", w: JOIN_W }),
      select({
        options: () => [EVERY_TYPE, ...types().map(([t]) => t)],
        value: () => lookIn() ?? EVERY_TYPE,
        onChange: (v) => {
          // Looking elsewhere than a type's documents makes a new smart list.
          if (view().kind === "type") setView({ kind: "list", name: null });
          setLookIn(v === EVERY_TYPE ? null : v);
        },
      }),
    ),
    each(() => filters().map((_, i) => i), String, (i) => clauseRow(i()), { gap: 6 }),
    hstack({ gap: 6 }, button({ label: "Add clause", icon: "plus", class: "flat", onClick: addClause })),
    // Tags of the picked type's documents: each adds or takes away a clause.
    hstack(
      { gap: 4, align: "center", wrap: true, hidden: () => tags().length === 0 },
      label({ text: "Tags", size: 12, color: "$muted" }),
      // A button for each of the most used tags, in a row that wraps.
      ...Array.from({ length: MAX_TAGS }, (_, i) => {
        const t = () => tags()[i];
        return button({
          label: () => (t() ? `#${t()![0]}  ${t()![1]}` : ""),
          hidden: () => t() === undefined,
          class: () => (t() && hasTag(filters(), t()![0]) ? "primary" : ""),
          onClick: () => t() && setFilters(toggleTag(filters(), t()![0])),
        });
      }),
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
        // A double-click or Return shows it in the app for its type, if there is one.
        onActivate: (i) => {
          const d = results()[i];
          if (d && opens.appsOpening(apps(), d.type).length > 0) void openIn(d.id);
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

  // Ask: a question in plain words, the query the model wrote for it, and what
  // that found. A row with an id opens its document in the inspector.
  const [question, setQuestion] = signal("");
  const [asking, setAsking] = signal<Asking>({ kind: "idle" });
  // Bumped for each answer, so its table is made anew with its own columns.
  let answers = 0;
  const [answerKey, setAnswerKey] = signal("0");
  const ask = async () => {
    const q = question().trim();
    const k = asking().kind;
    if (!q || k === "writing" || k === "running") return;
    setAsking({ kind: "writing" });
    const start = Date.now();
    let sql = "";
    try {
      // The first question loads the model, which takes a while on a Pi.
      sql = (await request<{ sql: string }>("model", "write_sql", { question: q }, { timeoutMs: 180_000 })).sql;
    } catch (e) {
      const err = e as Error & { code?: string };
      setAsking({ kind: "failed", sql: "", message: writeFailure(err.code, err.message) });
      return;
    }
    setAsking({ kind: "running", sql });
    try {
      const result = await request<SqlResult>("db", "sql", { sql, limit: 500 });
      batch(() => {
        setAnswerKey(String(++answers));
        setAsking({ kind: "done", sql, result, seconds: (Date.now() - start) / 1000 });
      });
    } catch (e) {
      setAsking({ kind: "failed", sql, message: runFailure(errorText(e)) });
    }
  };
  const askedSql = () => {
    const a = asking();
    return a.kind === "running" || a.kind === "done" || a.kind === "failed" ? a.sql : "";
  };
  const answer = () => {
    const a = asking();
    return a.kind === "done" ? a.result : null;
  };
  const answerTable = () => {
    const r = answer();
    if (!r) return vstack({});
    const widths = columnWidths(r);
    return table(
      {
        count: r.rows.length,
        rowHeight: ROW,
        grow: 1,
        columns: r.columns.map((c, i) => ({ key: `c${i}`, title: c, width: widths[i]!, grow: c.toLowerCase() === "id" ? 0 : 1 })),
        selectable: "single",
        onSelectionChange: (picked) => {
          const id = rowDoc(r, picked[0] ?? -1);
          if (id) void open(id);
        },
        onActivate: (i) => {
          const id = rowDoc(r, i);
          if (id) void openIn(id);
        },
      },
      (i) =>
        hstack(
          { align: "center" },
          ...r.columns.map((c, k) =>
            label({ text: sqlCell(r.rows[i]?.[k]), truncate: true, color: c.toLowerCase() === "id" ? "$muted" : "$text" }),
          ),
        ),
    );
  };
  const askPanel = vstack(
    { padding: 10, gap: 8, grow: 1, hidden: () => view().kind !== "ask" },
    label({ text: "Ask the database", weight: "bold" }),
    hstack(
      { gap: 8, align: "center" },
      textField({ placeholder: `Ask in plain words, like "${EXAMPLES[0]}"`, value: question, onChange: setQuestion, onSubmit: () => void ask(), grow: 1 }),
      button({
        label: () => (asking().kind === "writing" || asking().kind === "running" ? "Asking…" : "Ask"),
        icon: "sparkles",
        class: "primary",
        onClick: () => void ask(),
      }),
    ),
    small("A small language model on this computer writes a query over your email, contacts and music. It can be wrong: check the query."),
    label({
      text: () => {
        const a = asking();
        if (a.kind === "writing") return "Writing the query… (the first question loads the model)";
        if (a.kind === "running") return "Running it…";
        if (a.kind === "done") return summary(a.result, a.seconds);
        if (a.kind === "failed") return a.message;
        return `Try: ${EXAMPLES.join(" · ")}`;
      },
      size: 12,
      color: () => (asking().kind === "failed" ? "$danger" : "$muted"),
    }),
    vstack(
      { class: "sql", padding: 8, hidden: () => askedSql() === "" },
      label({ text: askedSql, selectable: true, size: 12, class: "code" }),
    ),
    each(() => [answerKey()], (k) => k, () => answerTable(), { grow: 1 }),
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
    hstack(
      { gap: 8, align: "center" },
      label({ text: () => (doc() ? `${doc()!.type} ${doc()!.id}` : "Pick a document"), weight: "bold", truncate: true, grow: 1 }),
      // The apps that open its type, by name.
      menu({
        label: "Open with",
        icon: "external-link",
        hidden: () => openers().length === 0,
        options: () => openers().map((a) => a.name),
        onChoose: (name) => {
          const d = doc();
          const app = openers().find((a) => a.name === name);
          if (d && app) void openIn(d.id, app.id);
        },
      }),
    ),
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

  return split(
    { ratio: 0.2, grow: 1 },
    vstack({ grow: 1 }, askButton, savedSection, typeSection),
    split({ ratio: 0.5 }, vstack({ grow: 1 }, vstack({ grow: 1, hidden: () => view().kind === "ask" }, middle), askPanel), inspector),
  );
});
