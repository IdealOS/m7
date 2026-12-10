# Testing

## Unit tests

Keep what an app decides apart from the window and the database: sorting,
filtering, parsing, the rules of a game. Those are plain functions of plain
data, and `node --test` tests them quickly, with no desktop running.

```
src/books.ts          the logic: imports types from @idealos/sdk, nothing else that needs app-host
src/main.ts           the window: imports books.ts
test/books.test.ts    tests books.ts
test/tsconfig.json    adds Node's types for the tests
```

```ts
// test/books.test.ts
import assert from "node:assert/strict";
import { test } from "node:test";

import { shown, type Book } from "../src/books.ts";

test("shows the books to read", () => {
  const books: Book[] = [{ id: "1", title: "Dune", read: false }];
  assert.deepEqual(shown(books, "To read").map((b) => b.title), ["Dune"]);
});
```

`idealos check` type-checks the app and its tests and then runs every
`test/*.test.ts`. Tests may import from `@idealos/sdk` freely: types,
signals (`signal`, `memo`, `effect` work in Node), and pure helpers such as
`progressText`, `nextSort` and the date functions. What they can't do is call
the bus: a function that calls `db`, `request` or `openWindow` throws
"@idealos/sdk runs inside app-host" in Node.

The `list` template and the Tasks example (`examples/tasks`) are laid out this
way; Tasks tests its logic the same way.

## Testing code that uses the bus

The SDK reaches app-host through one global, `__idealos`, with `request`,
`stream` and `exit`. A test can put a stand-in there to answer as a service
would:

```ts
import { db } from "@idealos/sdk";

(globalThis as { __idealos?: unknown }).__idealos = {
  request: async (to: string, method: string, params: any) => {
    if (to === "db" && method === "query") return { docs: [] };
    throw Object.assign(new Error("unexpected"), { code: "bad_request" });
  },
  stream: () => () => {},
  exit: () => {},
};

assert.deepEqual(await db.query({ type: "ReadingListBook" }), []);
```

That's how the SDK's own tests check live queries and windows. It's handy for
a store module that wraps `db`; for windows, prefer checking them on a
desktop.

## Checking windows

On a running desktop (see [Getting started](getting-started.md#5-run-it)):

- `osctl inspect lint --app com.example.readinglist` looks for layout mistakes
  in the app's windows and exits 1 if it finds any: a window that doesn't grow
  when made taller, text cut off, a node of zero size, a node sticking out of
  its parent or clipped. Run it after a layout change, in both themes and at a
  couple of window sizes.
- `osctl inspect tree --app com.example.readinglist` prints the window's nodes
  with where each was laid out, to assert on in a script.
- `osctl inspect click --text Add --app com.example.readinglist`, `type`,
  `key` and `drag` drive the window as a person would (on a desktop started
  with input injection: `make mac` is).

## Screenshots

The system's repository can draw any app's window to a PNG with no desktop
running, from seeded documents, which is how its apps' pictures stay current
(`make app-shots`, and an app's `screenshot.json`). That tool is part of the
repository for now, not the SDK; on a desktop, take a screenshot as you would
of any window.
