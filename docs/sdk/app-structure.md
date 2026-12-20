# An app's files and manifest

## The folder

```
my-app/
  package.json         name, version, and the manifest in its "idealos" section
  tsconfig.json        points TypeScript at the SDK (idealos create writes it)
  src/main.ts          where the app starts: the only required source file
  src/*.ts, *.css      the rest of the app, imported from main.ts
  assets/              files the app ships with: pictures, sounds, data
  help/                help pages: index.html first, and the pictures they show
  test/*.test.ts       unit tests, run by idealos check
  test/tsconfig.json   the tests' TypeScript settings (adds Node's types)
  dist/                what idealos build makes: sources.json, manifest.json, assets/
```

IdealOS runs your TypeScript as it is. Each file is a module of its own;
`idealos build` packs `src/main.ts` and every file it imports, the SDK's too,
into `dist/sources.json`, and the device strips the types as each one loads.
Two things follow:

- A relative import names the file exactly, extension and all: `"./view.ts"`,
  not `"./view"`. The SDK is `"@idealos/sdk"`.
- Types must be erasable: no `enum`, `namespace` with code in it, or parameter
  properties (`constructor(private x)`). Import types with `import type` or
  `import { type X }`. `idealos check` reports any that aren't.

Besides `.ts`, an app can import `.js` modules, a `.css` file as its text, for
`openWindow`'s `style` (a `.wgsl` file too), and a `.json` file as its value:

```ts
import style from "./style.css";
```

npm packages can't be imported by name. To use a plain JavaScript library (one
that doesn't touch the DOM, `fs` or `fetch`), put its ES module build, a single
`.js` file, in `src/` and import that: `"./vendor/library.js"`.

## The manifest

The manifest is the `idealos` section of `package.json`. `idealos build`
checks it and writes it to `dist/manifest.json`; installing turns it into the
app's `App` document.

```json
{
  "name": "reading-list",
  "version": "1.2.0",
  "type": "module",
  "idealos": {
    "id": "com.example.readinglist",
    "name": "Reading List",
    "category": "Productivity",
    "autostart": false,
    "permissions": [
      { "type": "ReadingListBook", "access": ["read", "write", "create"] },
      { "capability": "service:session" }
    ],
    "opens": ["ReadingListBook"]
  }
}
```

| field | required | what it is |
| --- | --- | --- |
| `id` | yes | The app's identity: a reverse-DNS name (`com.example.readinglist`), two or more parts of letters, digits and `-`. Grants, settings and the app's documents are tied to it, so don't change it once people use the app. |
| `name` | yes | What the Apps menu, the window's About item and permission prompts call it. |
| `version` | no | Taken from `package.json`'s `version` unless given here. Shown in the About item. |
| `category` | no | The Apps menu submenu it's listed in, such as `Games` (up to 32 characters). At the top level without one. |
| `autostart` | no | `true` starts the app with the desktop. Off by default; keep it off unless the app is something people expect always running. |
| `permissions` | no | What it may reach, granted when it's installed: data rules and capabilities. See [permissions.md](permissions.md). |
| `opens` | no | Document types it shows. When something opens a document of one of these types (Files, search, `osctl app open`), it's shown in this app, which is granted read access to that document. See below. |
| `widgets` | no | The desktop widgets it offers: `[{"id": "clock", "name": "Clock"}]`, each listed in the Apps menu's Widgets submenu. An `id` is lower case letters, digits and `-`. See [desktop widgets](desktop-widgets.md). |
| `schemes` | no | `"https"` and `"http"`: web addresses opened anywhere are shown in this app. For web browsers. |

### Keys

An app's actions (see [ui.md](ui.md#actions)) that aren't standard ones have no keys
until something gives them some. A `keymap.json` beside `package.json` does:

```json
{ "Mod+Shift+A": "readinglist.archive" }
```

`Mod` is whichever key the user chose for commands, Command or Ctrl. A key alone (`"Space"`,
`"K"`) may ask for one of the app's own actions, and does only where the focus isn't
typing. The app's code never sees the keys. [The keymap](../keymap.md#an-apps-own-keys)
says which chords an app may use.

### Opening documents

An app that lists a type in `opens` hears of each document opened in it with
`opens.onOpen`, which needs the `service:session` capability:

```ts
import { opens } from "@idealos/sdk";

opens.onOpen((doc, type) => {
  // show document `doc`; the app may read it, even with no standing grant for the type
});
```

The document the app was started for comes first. An app can open a document in
whichever app shows it with `request("session", "open", { doc })`.

## Assets

Files in `assets/` ship with the app: images, sounds, JSON. `idealos build`
copies them to `dist/assets/` and puts each one's SHA-256 in `dist/sources.json`;
installing stores them as blobs, which the app may read. Names are letters,
digits, `.`, `-` and `_`, with no folders.

```ts
import { asset, assetNames, image } from "@idealos/sdk";

image({ blob: asset("logo.png"), w: 64, h: 64 });
```

`asset(name)` gives the hash and throws if there's no such file, so a typo
shows at once. The same picture in many nodes is decoded once.

## Help pages

HTML files in `help/`, starting with `index.html`, and the pictures they show,
ship as assets too. `openHelp()` shows them in a window of their own, with
links from page to page and Back:

```ts
openWindow({
  title: "Reading List",
  actions: [{ id: "readinglist.help", label: "Help", run: () => void openHelp() }],
  menu: [{ action: "readinglist.help" }],
}, build);
```

Help pages are simple HTML: headings, paragraphs, lists, tables, links,
pictures and basic styling. No scripts, forms or remote content.

Links out of help open what they name, if the app has `service:session`:

| link | opens |
|---|---|
| `<a href="app:terminal">` | the app `org.idealos.terminal` |
| `<a href="settings:bluetooth">` | Settings at that section (its name in lower case, words joined by hyphens: `settings:date-time`) |
| `<a href="https://...">` | the page in Web |

Only the app's own pages get `app:` and `settings:` links. Mail, feed items
and other content from outside don't.

## The app menu and About

Every window's title bar has a menu with an About item, which shows the app's
name and version. `openWindow`'s `menu` adds the app's own items after it: actions
by name, or labels, of which `onMenu` hears the one chosen.
