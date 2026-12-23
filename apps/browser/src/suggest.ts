// What the Database app offers as a clause's field and value are typed: the
// fields types have (from their schemas) and the values a field often holds.

/** What a schema says of a type's fields: each top-level field and, for one
 * that lists them, the values it may take (`enum`). Blob fields (a file's
 * bytes, a thumbnail) are left out: nothing useful compares them. */
export interface TypeFields {
  fields: Set<string>;
  enums: Map<string, string[]>;
}

/** The fields of a type's JSON schema, as `TypeFields`. */
export function schemaFields(schema: unknown): TypeFields {
  const fields = new Set<string>();
  const enums = new Map<string, string[]>();
  const props = (schema as { properties?: unknown } | null)?.properties;
  if (typeof props !== "object" || props === null) return { fields, enums };
  for (const [name, p] of Object.entries(props as Record<string, unknown>)) {
    const prop = (typeof p === "object" && p !== null ? p : {}) as Record<string, unknown>;
    if (prop["x-kind"] === "blob") continue;
    fields.add(name);
    const items = (prop.items ?? {}) as Record<string, unknown>;
    const values = Array.isArray(prop.enum) ? prop.enum : Array.isArray(items.enum) ? items.enum : [];
    const text = values.filter((v): v is string => typeof v === "string");
    if (text.length > 0) enums.set(name, text);
  }
  return { fields, enums };
}

/** Fields that hold a document's whole text or page, which a list doesn't show:
 * a hundred emails with theirs are 5 MB. */
const BODIES: ReadonlySet<string> = new Set(["html", "htmlTree", "htmlImages", "text", "body"]);

/** The fields a list of documents asks for: `titles` and the rest of its
 * type's schema, for one with no title, but not whole bodies. None (so all of
 * each document) for a type without a schema. */
export function listFields(titles: readonly string[], type: TypeFields | undefined): string[] {
  if (!type || type.fields.size === 0) return [];
  return [...new Set([...titles, ...type.fields])].filter((f) => !BODIES.has(f));
}

/** The fields worth offering, most common first: each field of the types
 * looked in (those with documents), by how many of them have it, then by how
 * many documents those hold, then by name. */
export function commonFields(types: readonly [string, number][], fieldsOf: (type: string) => TypeFields | undefined): string[] {
  const weight = new Map<string, [number, number]>();
  for (const [type, count] of types) {
    if (count <= 0) continue;
    for (const f of fieldsOf(type)?.fields ?? []) {
      const [t, d] = weight.get(f) ?? [0, 0];
      weight.set(f, [t + 1, d + count]);
    }
  }
  return [...weight].sort((a, b) => b[1][0] - a[1][0] || b[1][1] - a[1][1] || a[0].localeCompare(b[0])).map(([f]) => f);
}

/** The values to offer for a field: those its schemas list first (`enum`), then
 * those its documents hold, most used first, each once. */
export function commonValues(enums: readonly string[], counted: readonly [string, number][]): string[] {
  return [...new Set([...enums, ...counted.map(([v]) => v)])];
}

/** The options that fit what's typed, at most `max`: those starting with it
 * first, then those with it elsewhere, case aside, each in the order given.
 * Nothing typed offers the first `max`. An option that's exactly what's
 * typed isn't offered: it's been chosen. */
export function matching(options: readonly string[], typed: string, max: number): string[] {
  const t = typed.trim().toLowerCase();
  if (!t) return options.slice(0, max);
  if (options.some((o) => o.toLowerCase() === t)) return [];
  const starts = options.filter((o) => o.toLowerCase().startsWith(t));
  const inside = options.filter((o) => !o.toLowerCase().startsWith(t) && o.toLowerCase().includes(t));
  return [...starts, ...inside].slice(0, max);
}
