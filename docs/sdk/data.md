# Data

Everything an app keeps, it keeps as documents in the system database. This
page covers what an app does with them; the
[db service's reference](../api.md#db-documents) has every method.

## Documents

```ts
interface Doc {
  id: string;        // a UUIDv7: ids sort by creation time
  type: string;      // "ReadingListBook", "Contact", "Setting"...
  created: number;   // milliseconds since the epoch
  updated: number;
  data: Record<string, unknown>;   // any JSON object, up to 1 MiB
}
```

A type is just a name; you don't declare it. Documents of the system's own
types are checked against a schema when written (see [System
types](#system-types)), and documents of any other type can hold whatever JSON
you like. Since any app granted a type can write it, check what you read
rather than casting it.

## Reading

```ts
const doc = await db.get(id);
const recent = await db.query({ type: "ReadingListBook", where: { read: false }, orderBy: [["$created", "desc"]], limit: 20 });
const hits = await db.search("middlemarch", { type: "ReadingListBook" });
```

A query has a `type` (or `"*"` for every type the app may read), a `where`
filter, an `orderBy` of field paths and directions, and a `limit`. Field paths
reach inside objects with dots (`"from.address"`). Filters:

| filter | meaning |
| --- | --- |
| `{ field: value }`, `{ field: { $eq: value } }` | equal |
| `$ne`, `$gt`, `$gte`, `$lt`, `$lte` | compare |
| `$in`, `$nin` | one of a list, or none |
| `$contains` | a list field holds the value |
| `$exists` | the field is there (`true`) or not (`false`) |
| `$and`, `$or`, `$not` | combine filters |
| `$linksTo`, `$linkedFrom` | links to, or is linked from, a document |
| `$createdBy` | made by an app, by id |
| `$id` | one document by id, or a list of ids |
| `{ $created: { $gte: t } }`, `$updated` | when it was made or last changed |

`orderBy` also takes `$created` and `$updated`. Documents alike in every key go
by when they were made, in the last key's direction: newest first after a
`"desc"` key, otherwise oldest first. `db.search(text)` matches
documents whose text has every word, across all fields. Each result has its id,
type, title and a snippet around a match, plus any `fields` you ask for in the
options; `db.get(id)` gives the whole document.

A list should ask for only what it shows, with `fields`: `db.query({ type:
"Email", orderBy: [["date", "desc"]], limit: 50, fields: ["subject", "from",
"date"] })`. An email with its body averages 55 KB, so on a Pi that's the
difference between a slow list and a quick one. `fields` are top-level names.

An answer can be at most 4 MiB, which is about 75 such emails. A bigger one
fails with `limit_exceeded`: ask for only some `fields`, or a page at a time
with `limit` and `offset`. A live query has no such limit, since its result
comes in parts.

For a search box that answers as the user types, use `db.find(text, {types?,
limit?, fields?})`. The last word is a prefix (unless the text ends in a
space), documents whose title (`title`, `name`, `subject` or `key`) matches
come first, and each hit is small: its id, type, title, a snippet around a
match in the body, and only the `fields` you ask for. On a Pi it answers in
tens of milliseconds, so it can run on every keystroke.

## Live queries

Most windows show the result of a query, and should keep showing it as
documents change. `db.live(query)` gives a signal that does that:

```ts
const books = db.live({ type: "ReadingListBook", orderBy: [["title", "asc"]] });

label({ text: () => books.loading() ? "Loading…" : `${books().length} books` });
each(books, (d) => d.id, (d) => label({ text: () => String(d().data.title) }));
```

- `books()` is the current result: `[]` until the first answer.
- `books.ready()` says whether the first answer has come, `books.loading()`
  whether it's still on its way, and `books.error()` why it ended, if it did
  (a permission it doesn't have, say).
- `books.close()` stops following it. A live query made inside a window's
  build function should be closed when the window closes:
  `onCleanup(() => books.close())`.

The usual shape of an app is to write to the database and let live queries
update the windows, rather than updating a copy of the data yourself. Every
window, and every other app, then shows the same thing.

## Writing

```ts
const doc = await db.put("ReadingListBook", { title: "Dune", read: false });
await db.update(doc.id, { read: true });          // a JSON merge patch: only these fields change
await db.update(doc.id, { notes: null });         // null deletes a field
const changeSet = await db.remove(doc.id);
```

Every write is checked against the app's grants: a write it isn't allowed fails
with `permission_denied`, and a document it changes must still be covered by the
grant afterwards. Writes go through one service, so there's no locking to do:
two apps updating different fields of a document both win.

## Undo

Each write makes a change set, numbered. `db.remove` returns its change set,
and `db.undo(changeSet)` reverts one of the app's change sets with a new one
(which can itself be undone), so "undo delete" is:

```ts
const cs = await db.remove(id);
// later
await db.undo(cs);
```

Text widgets bound to a document have Command-Z built in.

A deleted document keeps its history, and the blobs in it, so deleting frees no
space. When the user wants a thing gone for good, ask first, then erase it:

```ts
const { blob_bytes } = await db.eraseSize(ids);  // what it would free; changes nothing
await db.erase(ids);                             // can't be undone
```

This takes live or deleted documents, removes them from restore points too, and
needs the same access as `db.remove`. Types that sync between devices are refused,
unless you say `{ everywhere: true }`: then they go from all of them.

`deleting` does all of this for a list of documents that hold files, as Videos and
Reader use it: `remove` with a notice and Undo, and `ask`, which says what would go and
from where before erasing. `eraseChoice` is what to call that in a menu.

```ts
const bin = deleting({ type: "Video", one: "video", many: "videos" });
// in the window: bin.notice(), and last of all bin.dialog()
bin.remove([{ id, title }]);   // can be undone
bin.ask([{ id, title }]);      // for good, if the user agrees
```

## History

Every version of every document is kept for 30 days, then one a day, then one
a week after a year.

```ts
const versions = await db.history(id);          // oldest first, each with its change set
const then = await db.at(id, versions[0].change_set);
await db.pin(id, versions[3].change_set);       // keep this version for good
```

The History app shows all of it, across every app, and takes changes back. What it's built
on (`db.timeline`, `db.deleted`, `db.putBack` and `db.undoEdits`) needs the `history`
[capability](permissions.md).

## Links

A field holding `{ "$link": id }` links one document to another. Queries can
follow links (`{ where: { book: { $linksTo: bookId } } }`), and `db.links(id)`
lists what a document links to and what links to it:

```ts
await db.put("ReadingListNote", { book: { $link: bookId }, text: "Chapter 3 drags" });
```

## Blobs

Big binary data (pictures, audio, PDFs) lives in blobs, named by their SHA-256
and referred to from documents as `{ "$blob": hash }`. An app reads a blob by
showing it: `image({ blob: hash })`. The system's services (import, mail,
feeds) store blobs; an app can't yet write one from JavaScript, so ship fixed
pictures as [assets](app-structure.md#assets).

## Editing text in place

A text field or area given `bind: { doc, path }` edits that field of the
document directly, as collaborative text. Typing goes from the compositor
straight to the database, so it's fast and never loses keystrokes, and edits
from elsewhere appear as they happen:

```ts
textArea({ bind: { doc: noteId, path: "body" }, syntax: "markdown", grow: 1 });
```

`db.splice(id, path, at, del, insert)` makes the same kind of edit from code.

## Settings

Settings are `Setting` documents, `{ key, value }`. `stored` keeps one in a
signal and saves it, creating the document the first time:

```ts
const sort = stored("com.example.readinglist.sort", (v) => (v === "title" ? "title" : "added"));
select({ options: ["added", "title"], value: () => sort.value(), onChange: (v) => sort.save(v === "title" ? "title" : "added") });
```

The second argument checks the stored value, and gives the default when
there's none. Make `stored` inside a window's build function: it follows the
document until the window closes. Setting keys are shared by every app, so
start yours with your app's id, and grant the app only its own keys:

```json
{ "type": "Setting", "access": ["read", "write", "create"], "filter": { "key": { "$in": ["com.example.readinglist.sort"] } } }
```

The system's own settings (`appearance.theme`, `display.scale`...) can be read
with a grant for their keys, which is how an app follows the theme or the
location. The API reference lists them.

## System types

These types have JSON schemas, and writes of them are checked: `Album`, `App`,
`Bookmark`, `Calendar`, `ChatAccount`, `Contact`, `Conversation`, `Document`,
`DocumentText`, `Email`, `Event`, `Feed`, `FeedItem`, `Image`, `JellyfinItem`,
`JellyfinServer`, `Label`, `MailAccount`, `Message`, `Palette`, `Playlist`, `SentFile`, `Setting`, `SheetFile`, `SpellingWord`,
`StyleSheet`, `TextDocument`, `Thread`,
`Track`, `Video` and `WordFile`. Use them when your app works with those things, so other
apps see its data and it sees theirs. The schemas are in the repository's
[`schemas/`](https://github.com/moxonhq/moxon-os/tree/main/schemas) folder; fields
they don't list are allowed, so an app can add its own.
