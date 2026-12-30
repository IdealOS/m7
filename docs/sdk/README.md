# The Moxon app SDK

Apps for Moxon are written in TypeScript. Each one runs in its own sandboxed
process on the device, keeps its data as documents in the system database, and
describes its windows as a tree of widgets that the compositor draws and runs.
The SDK is everything you need to write one: the `@idealos/sdk` library, a
command line that makes, checks, builds and installs apps, templates and
example apps, and this guide.

Moxon was called IdealOS until December 2026. Commands, packages, folders and app ids
still use `idealos` for now; [#1602](https://github.com/moxonhq/moxon-os/issues/1602) tracks changing them.

## What's in the download

Download it from the [SDK releases](https://github.com/moxonhq/moxon-os/releases?q=sdk-v)
on GitHub, or build it from the repository with `make sdk-pack`.

```
idealos-sdk-0.1.1/
  idealos              the command line (see cli.md)
  README.md            this page
  docs/                the guide, and the full API reference (api.md)
  sdk/src/             the @idealos/sdk library, as TypeScript source
  sdk/templates/       what `idealos create` starts an app from
  tools/build-app.ts   gathers an app's sources, for the command line
  examples/            Counter, Notes and Tasks, ready to build
```

You need [Node.js](https://nodejs.org) 22.18 or later, which runs the command
line and the tests, and an internet connection the first time you check an app,
when `npx` fetches TypeScript into its cache. Nothing is
installed into your app's folder: there's no `node_modules`.

## The guide

1. **[Getting started](getting-started.md)**: make an app, check it, and see it
   running, on a Mac or on a device.
2. **[Tutorial: a reading list](tutorial.md)**: build a small app that keeps
   its data in the database, step by step.
3. **[How an app runs](concepts.md)**: the sandbox, the bus, documents, and why
   widgets live in the compositor. **[JavaScript in Moxon](javascript.md)**:
   which standard objects apps have, and which they don't. `Intl` is
   there, and the SDK's date, number and size helpers use it.
4. **[An app's files and manifest](app-structure.md)**: the folder layout,
   every manifest field, assets and help pages.
5. **[Windows and widgets](ui.md)**: layout, the widgets, lists and tables,
   menus, dialogs, keys, drag and drop. **[Widget reference](widgets.md)**:
   every widget with a picture, example code and its props.
   **[Desktop widgets](desktop-widgets.md)**: small windows that live on the
   desktop, such as a clock.
6. **[Data](data.md)**: documents, queries and live queries, writing, undo,
   links, blobs and settings.
7. **[Styling](styling.md)**: style sheets, the system's colour variables, and
   the dark theme.
8. **[Permissions](permissions.md)**: what an app may reach, how to ask for
   it, and the services it can call.
9. **[Testing](testing.md)**: unit tests with `node --test`, and checking
   layout.
10. **[Debugging](debugging.md)**: logs, the layout inspector and the
    Inspector app.
11. **[Shipping](shipping.md)**: installing on a device, versions, and apps
    that come with the system.
12. **[The command line](cli.md)**: every `idealos` command.

The [API reference](../api.md) lists every service on the bus and every
method; this guide links into it where you need the detail.

## The smallest app

```ts
import { button, label, openWindow, signal, vstack } from "@idealos/sdk";

const [count, setCount] = signal(0);

await openWindow({ title: "Counter", width: 260, height: 130 }, () =>
  vstack({ padding: 18, gap: 14 },
    label({ text: () => `Count: ${count()}`, size: 22, weight: "bold" }),
    button({ label: "Add one", onClick: () => setCount((n) => n + 1) })));
```

## Status

The SDK is version 0.1. The library is the one the system's own apps use, so
it's complete and well exercised, but its API can still change between
releases; [shipping.md](shipping.md#versions) says how to tell. There's no app
store yet, and apps aren't signed: an app installed with `idealos install` is
granted every permission its manifest lists, without asking.
