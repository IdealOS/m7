# Permissions

An app can reach only what it's been granted. Grants are kept by the system's
permission service, enforced by the database, the bus broker and the
compositor, and listed and revoked by the user in Settings > Permissions.

## Rules

A grant is a rule of one of two kinds.

A **data rule** covers documents of a type:

```json
{ "type": "ReadingListBook", "access": ["read", "write", "create"] }
{ "type": "Setting", "access": ["read"], "filter": { "key": { "$in": ["appearance.theme", "location.place"] } } }
{ "type": "*", "access": ["read"] }
```

- `read`: query, get, search and watch them, and read their history and blobs.
- `write`: update, splice and delete them (and read them). A changed document
  must still be covered by the grant.
- `create`: make documents of the type; each must be covered by the filter.
- `filter`, in the [query language](data.md#reading), narrows the rule to the
  documents that match it.
- `"type": "*"` covers every type. Ask for it only if the app really is a
  browser of everything (the Inspector is).

A **capability** covers something else:

| capability | allows |
| --- | --- |
| `service:NAME` | calling the system service `NAME` (below) |
| `network` | network access beyond the device itself; takes effect when the app next starts |
| `clipboard` | reading the clipboard (copying, and pasting into text widgets, need nothing) |
| `storage` | the database's sizes and snapshots |
| `permissions` | managing other apps' grants (Settings) |
| `inspect`, `inspect_logs`, `inspect_data`, `inspect_bus` | seeing inside other apps, their source included (the Inspector) |
| `share` | turning screen sharing on and off |
| `printers` | seeing and cancelling every app's print jobs (Settings) |
| `wakeups` | seeing every app's wakeups, without their notes (the Activity Monitor) |
| `history` | seeing every change to every document, deleted ones too, and undoing it (History) |
| `microphone` | listening with the microphone, through `service:audio`'s `record` |

## Services

Every app may call `db`, `compositor`, `perm` and `secrets`, which check each
request themselves. Any other service needs `service:NAME`:

| service | what it does |
| --- | --- |
| `session` | open documents and web addresses in other apps, hear documents opened in this one, system info |
| `audio` | play music, and follow what's playing; play sound the app makes itself |
| `video` | play videos in a `surface` |
| `pdf` | show PDF pages in a `surface` |
| `print` | [print](ui.md#printing) a PDF, a picture or a page of HTML or text, through the system's print dialog |
| `web` | web pages in a `surface` (a browser) |
| `pty` | terminals |
| `net` | network status, Wi-Fi |
| `weather` | find places, and their weather |
| `sysmon` | CPU, memory, disk and process figures |
| `import` | import files from USB drives and shares |
| `backup` | backups |
| `mail`, `feed`, `jellyfin` | mail accounts, feeds, a Jellyfin server |
| `bluetooth` | Bluetooth devices |

Each service's methods are in the [API reference](../api.md).

Apps have no `fetch`. An app that needs data from the web gets it through a
service (`weather`, `feed`), or shows a page with `web`; even with `network`,
there's no HTTP client in the app's JavaScript yet.

## Asking in the manifest

List what the app needs in its manifest's `permissions`. Installing the app
grants them all, without asking, so ask for no more than the app uses: narrow
types with a `filter`, and prefer `read` alone where the app only shows data.
(When there's an app store, installing will show the user what's asked for.)

Installing a new version replaces the last one's permissions, so what you take
out of the manifest is taken away. What the user allowed at run time stays.

## Asking at run time

For something only some people need, ask when they first use it:

```ts
const ok = await permissions.request(
  [{ type: "Contact", access: ["read"] }],
  "to fill in names as you type",
);
if (!ok) { /* carry on without */ }
```

The system shows a prompt, drawn by the compositor where no app can draw over
or click it, naming the app, what it asks for and why. `request` answers
`true` if the user allows it. `permissions.granted()` lists what the app has.

## When it isn't allowed

A request or write the app isn't allowed fails with the error code
`permission_denied`, and a live query ends with it in `error()`. A query for a
type the app can read only some of returns just those documents. Catch these
and say so in the window, rather than leaving it empty: the user may have
revoked a grant in Settings, which takes effect at once.

## Opening a document grants it

An app that lists a type in its manifest's `opens` is granted read access to
each document of that type opened in it (from Files, search, or another app's
`session.open`), one document at a time. So a viewer needs no standing grant to
read every document of its type. The app keeps its access to the 500 documents
opened in it last; opening an older one grants it again. See [app-structure.md](app-structure.md#opening-documents).
