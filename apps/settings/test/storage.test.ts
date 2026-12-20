// The Storage section's breakdown by type.

import assert from "node:assert/strict";
import { test } from "node:test";

import { rowTotal, usageRows } from "../src/storage.ts";

const usage = {
  types: {
    Mail: { count: 23000, bytes: 1_000_000_000, blob_bytes: 200_000_000 },
    Photo: { count: 400, bytes: 2_000_000, blob_bytes: 4_000_000_000 },
    Note: { count: 12, bytes: 30_000, blob_bytes: 0 },
  },
};

test("biggest first, then the files no document uses", () => {
  const rows = usageRows(usage, 4_500_000_000);
  assert.deepEqual(
    rows.map((r) => r.type),
    ["Photo", "Mail", "Note", null],
  );
  assert.equal(rows[3].files, 300_000_000);
  assert.equal(rowTotal(rows[0]), 4_002_000_000);
});

test("sorted by a column", () => {
  assert.deepEqual(
    usageRows(usage, 0, { key: "docs", dir: "desc" }).map((r) => r.type),
    ["Mail", "Photo", "Note"],
  );
  assert.deepEqual(
    usageRows(usage, 0, { key: "type", dir: "asc" }).map((r) => r.type),
    ["Mail", "Note", "Photo"],
  );
});

test("no unused row when the types use every file, or more (shared files)", () => {
  assert.equal(usageRows(usage, 4_200_000_000).length, 3);
  assert.equal(usageRows(usage, 1).length, 3);
  assert.deepEqual(usageRows({ types: {} }, 0), []);
});
