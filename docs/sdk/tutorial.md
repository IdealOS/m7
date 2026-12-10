# Tutorial: a reading list

This builds a small app that keeps a list of books in the database: add a
title, tick it off when you've read it, delete it from a menu, and choose
which books to show, remembered between runs. Along the way it covers live
queries, writing documents, permissions, stored settings and tests. It assumes
you've done [Getting started](getting-started.md) and can install an app
somewhere.

## 1. Start from the window template

```sh
idealos create ~/code/reading-list --name "Reading List" --id com.example.readinglist
cd ~/code/reading-list
rm src/style.css
```

We won't need a style sheet; the system's look is fine.

## 2. Decide what the data looks like

There are no files. An app's data is documents in the system database: each
has an id, a type, and JSON data. We'll keep one document per book, of type
`ReadingListBook`, with a `title` and whether it's been `read`. A type's name is
shared by every app on the device, so name yours after your app unless you mean
to share it (the system's own types, such as `Contact` and `Image`, are meant to
be shared; see [data.md](data.md#system-types)).

An app reaches only the documents its permissions cover. Put this in
`package.json`'s `idealos` section:

```json
"permissions": [
  { "type": "ReadingListBook", "access": ["read", "write", "create"] }
]
```

`read` lets it query them, `create` make new ones, and `write` change and
delete them. Installing the app grants what the manifest lists.

## 3. Keep the logic apart

Put what the app does with its data in a file of its own, `src/books.ts`, apart
from the database and the window, so it can be tested on its own:

```ts
import type { Doc } from "@idealos/sdk";

export const TYPE = "ReadingListBook";

export interface Book {
  id: string;
  title: string;
  read: boolean;
}

/** A document as a Book, whatever's in it. */
export function bookOf(doc: Doc): Book {
  const { title, read } = doc.data;
  return { id: doc.id, title: typeof title === "string" ? title : "", read: read === true };
}

export type Show = "All" | "To read" | "Read";
export const SHOWS: Show[] = ["All", "To read", "Read"];

/** A stored choice, checked: anything else shows them all. */
export function showFrom(value: unknown): Show {
  return SHOWS.includes(value as Show) ? (value as Show) : "All";
}

/** The books to list. */
export function shown(books: readonly Book[], show: Show): Book[] {
  return books.filter((b) => show === "All" || b.read === (show === "Read"));
}
```

`bookOf` checks what it reads. Any app allowed to write these documents could
have put anything in them, so treat document data as input, not as a type
you can trust.

## 4. A live list

Replace `src/main.ts` with:

```ts
import { checkbox, db, each, memo, openWindow, scroll, vstack } from "@idealos/sdk";
import { bookOf, TYPE } from "./books.ts";

const docs = db.live({ type: TYPE, orderBy: [["$created", "asc"]] });

const win = await openWindow({ title: "Reading List", width: 400, height: 460 }, () => {
  const books = memo(() => docs().map(bookOf));
  return scroll(
    { grow: 1, padding: 12 },
    each(books, (book) => book.id, (book) =>
      checkbox({ label: () => book().title, checked: () => book().read }),
      { gap: 6 }),
  );
});

await win.closed;
docs.close();
```

- `db.live(query)` is a signal holding the query's result, kept current: when
  any app adds, changes or deletes a matching document, `docs()` changes, and
  everything that read it updates.
- `memo` derives a signal from others.
- `each(items, key, render)` makes a row per item and keeps rows by key, so a
  changed book updates its row instead of rebuilding the list. `render` gets a
  function (`book()`), which always gives the item's latest value.
- Props given as functions (`label: () => book().title`) are reactive: the SDK
  sends the compositor the new value whenever a signal they read changes.

Install it. The window is empty, because there are no books yet. Make one from
a terminal (add `--socket` on a Mac, as when installing) and watch it appear:

```sh
osctl db create ReadingListBook '{"title": "Middlemarch", "read": false}'
```

## 5. Adding books

Add a toolbar with a text field and a button above the list:

```ts
import { button, checkbox, db, each, memo, openWindow, scroll, signal, textField, toolbar, vstack } from "@idealos/sdk";
...
const win = await openWindow({ title: "Reading List", width: 400, height: 460 }, () => {
  const [title, setTitle] = signal("");
  const books = memo(() => docs().map(bookOf));

  const add = () => {
    const t = title().trim();
    if (t === "") return;
    setTitle("");
    db.put(TYPE, { title: t, read: false }).catch((e: Error) => console.error(`couldn't add ${t}: ${e.message}`));
  };

  return vstack(
    { grow: 1 },
    toolbar(
      { padding: 8, gap: 8 },
      textField({ value: title, placeholder: "Title", grow: 1, onChange: setTitle, onSubmit: add }),
      button({ label: "Add", class: "primary", onClick: add }),
    ),
    scroll({ grow: 1, padding: 12 }, /* the each(...) from before */),
  );
});
```

The text field runs in the compositor, so typing never waits for the app. The
app hears each change in `onChange` and Return in `onSubmit`. Setting `value`
from code (`setTitle("")`) replaces what's typed.

`add` doesn't put the new book in the list itself. It writes the document, and
the live query brings it back. That's the usual shape of an IdealOS app: write
to the database, and let live queries update the windows, which also keeps
every window and every other app showing the same thing.

## 6. Ticking off, and deleting

Give the checkbox an `onChange` that updates the document, and the row a
context menu (right-click, or Control-click on a Mac):

```ts
(book) =>
  hstack(
    { gap: 8, align: "center", contextMenu: ["Delete"], onContextMenu: () => void db.remove(book().id) },
    checkbox({
      label: () => book().title,
      checked: () => book().read,
      onChange: (read) => void db.update(book().id, { read }),
    }),
  ),
```

`db.update` takes a JSON merge patch: only the fields you give change.
`db.remove` deletes a document but keeps its history, and returns a change set
you could pass to `db.undo` to bring it back (see [data.md](data.md#undo)).

## 7. A choice that lasts

Add a menu to show all books, those to read, or those read, and remember the
choice. Settings are `Setting` documents, and the SDK's `stored` keeps one in a
signal. Allow the app that one setting, in `package.json`:

```json
{ "type": "Setting", "access": ["read", "write", "create"], "filter": { "key": "com.example.readinglist.show" } }
```

The `filter` limits the grant to documents matching it, so the app can't read
or change other apps' settings. Then, in the window:

```ts
const show = stored("com.example.readinglist.show", showFrom);
const books = memo(() => shown(docs().map(bookOf), show.value()));
...
select({ options: SHOWS, value: () => show.value(), onChange: (v) => show.save(showFrom(v)) }),
```

Setting keys are shared by every app too, so start yours with your app's id.

## 8. Test it

Make `test/books.test.ts`:

```ts
import assert from "node:assert/strict";
import { test } from "node:test";

import { shown, showFrom, type Book } from "../src/books.ts";

const books: Book[] = [
  { id: "1", title: "Middlemarch", read: true },
  { id: "2", title: "Dune", read: false },
];

test("shows the books asked for", () => {
  assert.deepEqual(shown(books, "All").map((b) => b.title), ["Middlemarch", "Dune"]);
  assert.deepEqual(shown(books, "Read").map((b) => b.title), ["Middlemarch"]);
  assert.deepEqual(shown(books, "To read").map((b) => b.title), ["Dune"]);
});

test("a stored choice is checked", () => {
  assert.equal(showFrom("Read"), "Read");
  assert.equal(showFrom(42), "All");
});
```

The tests need a `test/tsconfig.json`; copy the one `idealos create --template
list` makes, or write:

```json
{ "extends": "../tsconfig.json", "compilerOptions": { "types": ["node"] }, "include": [".", "PATH/TO/SDK/sdk/app-env.d.ts"] }
```

Then `idealos check` type-checks the app and the tests and runs them. More on
testing in [testing.md](testing.md).

## Where next

- [Windows and widgets](ui.md) for tables, split views, dialogs and keys.
- [Data](data.md) for queries, search, history and links between documents.
- The Tasks example in `examples/tasks` does all of this and more: areas,
  projects, drag to reorder, keyboard shortcuts, and a test suite.
