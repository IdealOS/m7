# How an app runs

A few ideas explain most of how IdealOS apps are written. This page goes
through them; [the architecture map](https://moxonhq.github.io/moxon-os/architecture.html)
shows the whole system.

## One process per app, in a sandbox

When an app starts, `session` (the system's supervisor) starts an `app-host`
process for it, which runs the app's TypeScript, a module per file, in
[QuickJS](https://bellard.org/quickjs/), a small JavaScript engine. Each app is
its own process, in its own sandbox: it sees no file system beyond its own
scratch folder, has no network unless granted it, runs as its own user on the
device, and can't see or signal other processes. Its JavaScript heap may grow
to 256 MB.

So an app's JavaScript is plain ES2023 with only these globals: `console`
(`log`, `info`, `warn`, `error`, `debug`), `setTimeout`, `setInterval`,
`clearTimeout`, `clearInterval` and `queueMicrotask`. There's no DOM, no
`fetch`, no `fs` and no `localStorage`, but there is `Intl`, for dates, numbers and
plurals in the user's language;
[JavaScript in IdealOS](javascript.md) has the full list. Everything else, data, windows,
networking and devices, comes through the bus, which the SDK wraps.

Top-level `await` works: an app's `main.ts` is a module that runs top to bottom,
and the app keeps running while it has a window open, a request or stream
waiting, or a timer set. When there's nothing left to wait for, or it calls
`exit()`, it ends.

## The bus

Every process talks to every other through one message bus. A service claims a
name (`db`, `compositor`, `audio`, `net`...), and anyone may send it a
request and get an answer, or open a stream and get parts until either side
ends it. The broker stamps each message with who sent it, so a service always
knows which app is asking, and refuses what that app isn't allowed.

The SDK's `request(to, method, params)` and `stream(to, method, params, onPart,
onEnd)` are the bus itself, and every service in the
[API reference](../api.md) can be called with them, with types for every method's
parameters and answer (`import type { Weather } from "@idealos/sdk"`). Most of
the time you'll use the SDK's friendlier wrappers: `db`, `openWindow` and the
widgets, `pty`, `web`, `pdf`, `video`, `permissions`.

## Documents, not files

There are no files for an app to open or save. All data, an email, a photo, a
contact, a song, a setting, is a document in the system database: an id, a
type, JSON data of up to 1 MiB, and its history. Big things (picture and audio
bytes) are blobs, named by their SHA-256 and referred to from documents.

This changes how apps are written:

- **Apps share data by type.** Contacts writes `Contact` documents and Mail
  reads them. An app for a new kind of thing invents a type; an app that works
  with an existing kind uses the system's.
- **Live queries keep windows current.** An app asks for "every Note, newest
  first" and gets a signal that's updated whenever any app changes a matching
  document. You write to the database and let the query update the window; you
  rarely keep your own copy of the data.
- **History is free.** Every change is kept, so undo, "what did this look like
  yesterday" and restoring a deleted document come with the database.
- **Text fields can edit documents directly.** A text widget bound to a
  document's field types straight into the database as collaborative text.

[data.md](data.md) has the details.

## Widgets live in the compositor

An app doesn't draw. It describes each window as a tree of nodes (stacks,
labels, buttons, text fields, lists, images) and sends that tree to the
compositor, which lays it out, draws it, and runs the widgets: it moves the
caret as you type, scrolls lists, drags sliders, opens menus and selects rows
without waiting for the app. The app hears the results (`onChange` with the new
text, `onClick`, `onSelectionChange`) and changes the tree in reply.

The SDK makes this feel like a reactive UI library. You build the tree once,
in the function you give `openWindow`. Props given as plain values are sent
once; props given as functions of signals are sent again whenever the signals
change:

```ts
const [name, setName] = signal("");
textField({ value: name, onChange: setName });
label({ text: () => `Hello, ${name() || "stranger"}` });
```

Changes are batched into one message per microtask, so a burst of changes is
one update. Because the compositor does the work, a slow app never makes typing
or scrolling stutter, and the system can draw a window even while the app is
busy.

There is no general way to draw pixels from JavaScript. For custom drawing
there are `path` (vector shapes), `rect`, `image`, `group` with transforms,
`canvas` (a pannable, zoomable surface) and `shader` (the compositor's GPU
effects over a picture).
See [ui.md](ui.md).

## Signals

Reactivity in the SDK is signals, like SolidJS's:

- `signal(initial)` gives a getter and a setter: `const [count, setCount] = signal(0)`.
- `memo(fn)` derives one: `const doubled = memo(() => count() * 2)`.
- `effect(fn)` runs `fn` now and again whenever a signal it read changes.
- `batch(fn)` makes several sets one change; `untrack(fn)` reads without
  subscribing.
- `root(fn)` and `onCleanup(fn)` manage lifetimes: effects made while building
  a window, or a row of an `each`, end with it.

`db.live(query)` is a signal too, as is `stored(key, parse).value`.

## Permissions

An app reaches nothing it isn't granted. Its manifest lists what it needs,
document types with the access it wants and capabilities such as `network`
or `service:audio`, and installing grants them. An app can also ask at run
time, which shows the user a prompt drawn by the system, not the app. See
[permissions.md](permissions.md).

## What happens when it's installed

`idealos build` gathers the app's source files into one, `dist/sources.json`, and
writes its manifest. Installing stores both in the database: the sources as a blob and the
manifest as an `App` document, which the Apps menu lists. Launching it, from
the menu or by `idealos install`, has `session` start an `app-host` that reads
the sources from the database and runs them, stripping the types from each file
as it's imported. Lines and columns stay where they were, so an exception's
stack trace points into your `.ts` files. There's nothing to clean up on disk:
the app is its document.
