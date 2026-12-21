// The Storage section's breakdown by type, apart from the widgets so it can be
// tested: a row for each document type (its documents' data and the files they
// use), and one for the files no document uses now.

import type { Sort, UsageResult } from "@idealos/sdk";

/** One row of the table. `type` is null for files no document uses now. */
export type UsageRow = { type: string | null; docs: number; data: number; files: number };

/** Their total, data and files. */
export function rowTotal(r: UsageRow): number {
  return r.data + r.files;
}

/**
 * The rows for `usage`, biggest first unless `sort` says otherwise, then the files
 * no current document uses (old versions', deleted documents' and cached pictures),
 * from all files (`allFiles`, from `stats`) less those the types use. A file two
 * types use counts for each, so that row is never below zero.
 */
export function usageRows(usage: UsageResult, allFiles: number, sort?: Sort): UsageRow[] {
  const rows: UsageRow[] = Object.entries(usage.types).map(([type, u]) => ({
    type,
    docs: u.count,
    data: u.bytes,
    files: u.blob_bytes,
  }));
  const key = (r: UsageRow): string | number => {
    switch (sort?.key) {
      case "type":
        return r.type ?? "";
      case "docs":
        return r.docs;
      case "data":
        return r.data;
      case "files":
        return r.files;
      default:
        return rowTotal(r);
    }
  };
  const dir = sort ? sort.dir : "desc";
  rows.sort((a, b) => {
    const [x, y] = [key(a), key(b)];
    const c = typeof x === "number" && typeof y === "number" ? x - y : String(x).localeCompare(String(y));
    return (dir === "asc" ? c : -c) || (a.type ?? "").localeCompare(b.type ?? "");
  });
  const used = rows.reduce((n, r) => n + r.files, 0);
  const unused = Math.max(0, allFiles - used);
  if (unused > 0) rows.push({ type: null, docs: 0, data: 0, files: unused });
  return rows;
}
