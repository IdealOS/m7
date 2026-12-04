// The Data tab's state: the database as the inspected app sees it, read with
// db's `view_as` (which needs `inspect_data`): its types and counts, the chosen
// type's documents followed live, newest change first, and the app's grants.

import {
  db,
  memo,
  request,
  signal,
  stream,
  type Doc,
  type GrantsResult,
  type RequestError,
  type TypesResult,
  type WatchEvent,
} from "@idealos/sdk";
import { grantsLine, MAX_DOCS, typeRows } from "./data.ts";

export interface DataStore {
  /** The app looked at, if any. */
  app: () => string | undefined;
  types: () => { type: string; count: number }[];
  type: () => string | undefined;
  chooseType: (type: string | undefined) => void;
  /** The chosen type's documents the app sees, newest change first. */
  docs: () => Doc[];
  selected: () => Doc | undefined;
  select: (id: string | undefined) => void;
  /** Only the documents the app created, not those its grants let it see. */
  createdOnly: () => boolean;
  setCreatedOnly: (on: boolean) => void;
  grants: () => string;
  /** Why the data can't be read (no `inspect_data`, say), until it can. */
  error: () => string;
  /** Look at `app`'s data, or with undefined, stop. */
  watch: (app: string | undefined) => void;
  /** Fetch the types and grants again, and follow the documents again if that had stopped. */
  refresh: () => void;
  /** Fetch the types' counts and the grants again (every second, while the tab shows). */
  reload: () => void;
}

export function createDataStore(): DataStore {
  const [app, setApp] = signal<string | undefined>(undefined);
  const [types, setTypes] = signal<{ type: string; count: number }[]>([], (a, b) => JSON.stringify(a) === JSON.stringify(b));
  const [type, setType] = signal<string | undefined>(undefined);
  const [docs, setDocs] = signal<Doc[]>([]);
  const [selectedId, setSelectedId] = signal<string | undefined>(undefined);
  const [createdOnly, setCreatedOnlySignal] = signal(false);
  const [grants, setGrants] = signal("");
  const [error, setError] = signal("");
  const selected = memo(() => docs().find((d) => d.id === selectedId()));
  let cancel: (() => void) | null = null;
  const message = (e: unknown) => (e as RequestError).message ?? String(e);

  async function load(of: string) {
    try {
      const [t, g] = await Promise.all([
        request<TypesResult>("db", "types", { view_as: of }),
        request<GrantsResult>("perm", "grants", { app: of }),
      ]);
      if (app() !== of) return;
      setTypes(typeRows(t.types));
      setGrants(grantsLine(g.grants.filter((x) => x.app === of)));
      const current = type();
      if (current === undefined || !(current in t.types)) chooseType(Object.keys(t.types).sort()[0]);
      setError("");
    } catch (e) {
      if (app() === of) setError(message(e));
    }
  }

  function follow() {
    cancel?.();
    cancel = null;
    setDocs([]);
    const of = app();
    const t = type();
    if (of === undefined || t === undefined) return;
    const where = createdOnly() ? { $createdBy: of } : {};
    const end = stream<WatchEvent>(
      "db",
      "watch",
      { type: t, where, orderBy: [["$updated", "desc"]], limit: MAX_DOCS, view_as: of },
      (part) => {
        setDocs((current) => db.applyWatch(current, part));
      },
      (e) => {
        if (cancel === end) cancel = null;
        if (e) setError(e.message);
      },
    );
    cancel = end;
  }

  function chooseType(t: string | undefined) {
    if (t === type() && cancel !== null) return;
    setType(t);
    setSelectedId(undefined);
    follow();
  }

  return {
    app,
    types,
    type,
    chooseType,
    docs,
    selected,
    select: setSelectedId,
    createdOnly,
    setCreatedOnly: (on) => {
      setCreatedOnlySignal(on);
      follow();
    },
    grants,
    error,
    watch: (next) => {
      if (next === app()) return;
      cancel?.();
      cancel = null;
      setApp(next);
      setTypes([]);
      setType(undefined);
      setDocs([]);
      setSelectedId(undefined);
      setGrants("");
      setError("");
      if (next !== undefined) void load(next);
    },
    reload: () => {
      const of = app();
      if (of !== undefined) void load(of);
    },
    refresh: () => {
      const of = app();
      if (of === undefined) return;
      void load(of);
      if (cancel === null) follow();
    },
  };
}
