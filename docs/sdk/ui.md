# Windows and widgets

This page is a guide to building windows. The [widget reference](widgets.md)
has every widget with a picture, an example and a table of its props; your
editor shows the same documentation as you type, and the
[API reference](../api.md#compositor-windows-widgets-and-styles) has the
compositor's side.

## Windows

```ts
const win = await openWindow(
  { title: "Reading List", width: 400, height: 460, style, actions, menu: [{ action: "new-document" }], onClose },
  () => vstack({ padding: 12 }, /* ... */),
);
await win.closed;
```

- `width` and `height` are the content area's size in logical pixels (the
  compositor scales for the display, 2x on a Retina Mac). The user can resize
  it; `win.size()` follows.
- `title` may be a function, like any prop: ``title: () => `Cards - ${game()}` `` keeps the
  title bar and the window switcher up to date.
- The build function runs once. Everything reactive in the window is a signal
  read inside it, and effects made in it end when the window closes.
- `onClose` is called when the user closes the window or quits the app. Return
  nothing to let it close, `false` to hold on to it while you ask about unsaved
  changes (then call `win.close()` if it's to close), or `"refuse"` to keep it.
  Answer at once: an app that says nothing for a second has its window closed
  for it.
- `win.close()` closes it from code. `win.closed` resolves when it's gone,
  either way.
- An app may open several windows. It keeps running while any is open.
- `win.raise()` brings a window forward with the keyboard (the one already
  showing a document opened again, say). It works while one of the app's
  windows is on top, or just after the user pressed a key or clicked, so an app
  behind can't take the keyboard; it resolves to whether it did.
- A button's `onClick` hears `{mod}`: whether Mod was held, to do more with the
  click (open a document in a new window).

### Modifiers on clicks and drags

`onClick` and `onTrack` also hear what the modifier keys ask, by name: `constrain`
(keep to one direction, a shape or even steps), `add_to_selection` and `duplicate`
(drag a copy). They're Shift, Shift and Alt until the user's
[keymap](../keymap.md#pointer-modifiers) says otherwise, so go by the names:

```ts
rect({ w: 200, h: 24, onTrack: (e) => setAngle(e.constrain ? Math.round(e.x / 15) * 15 : e.x) })
```

`onTrack` hears a `move` when they change while the node is held, even if the pointer
doesn't move. A canvas with `edit` does all this itself, and its `onEdit` says
`duplicate: true` when copies were dragged.

## Actions

An app never handles shortcuts. It says what it does, by name, and the system asks:

```ts
await openWindow({
  title: "Reading List",
  actions: () => [
    { id: "new-document", label: "New Book", run: addBook },
    { id: "undo", enabled: canUndo(), run: undo },
    { id: "readinglist.archive", label: "Archive", enabled: chosen() !== null, run: archive },
  ],
  menu: [{ action: "new-document" }, { action: "readinglist.archive" }],
}, build);
```

- Which keys ask for an action is [the keymap](../keymap.md)'s business, and the user's.
  The standard actions there have keys already; give your own (`app.name-of-action`)
  their first keys in [`keymap.json`](app-structure.md#keys). Your own may have keys
  alone there, such as a player's `Space` or `K`: they act only where the focus isn't
  in a text field, terminal or surface and the focused widget doesn't use the key.
- Give `hold` instead of `run` for something done only while its keys are down. It's
  called with `true`, then always with `false`, even if the window loses the focus
  first ([when it ends](../keymap.md#held-actions)). With `"Space": "drawing.pan"` in
  `keymap.json`, this pans a canvas while Space is held:

  ```ts
  const [panning, setPanning] = signal(false);
  // in actions:
  { id: "drawing.pan", label: "Pan", hold: setPanning }
  // and the canvas:
  canvas({ view, onView: setView, pan: panning }, ...shapes)
  ```
- `undo`, `copy` and the other editing actions go to the focused text field, list or
  page first, and come to the app if it has no use for them.
- A window with a search field answers `find`, so the same keys (`Mod+F`) search in
  every app. `findAction` makes the action: it focuses the field with its text selected,
  to type over. Put it in the `menu` too:

  ```ts
  const search = textControl();
  // in openWindow's options:
  actions: () => [findAction(search, "Find Book")],
  menu: [{ action: "find" }],
  // and the field:
  textField({ control: search, placeholder: "Search", value: query, onChange: setQuery })
  ```

  Pass `{ enabled }` when the field isn't always there, and `{ show }` to bring it on
  screen first.
- `enabled: false` dims it in menus, and nothing runs it. Give `actions` as a function
  so it follows signals.
- A `dialog` takes `actions` too. While it's open, the window's own wait.
- In `menu` and `contextMenu`, `{ action: id }` is an item with the action's label and
  its keys.

## Layout

Layout is props, not CSS. A window's content is a tree of containers:

| builder | lays out its children |
| --- | --- |
| `vstack(props, ...children)` | in a column |
| `hstack(props, ...children)` | in a row |
| `toolbar(props, ...children)` | in a row, on a bar |
| `grid({ columns, ... }, ...children)` | in equal columns, row by row |
| `scroll(props, ...children)` | in a column that scrolls when it's taller than its box |
| `split({ ratio, vertical }, first, second)` | two panes with a divider the user drags |
| `group(props, ...children)` | at their own `x` and `y`, later ones on top; can rotate and scale |
| `canvas({ view, page }, ...children)` | at document coordinates, in an area that pans and zooms; with `bounds` it stops at the edges, and canvases with the same `link_x` or `link_y` scroll together, as a grid's headings do |
| `dialog(props, ...children)` | as a `vstack`, in a panel over the window that takes its input while shown |
| `pressable({ label, onClick, row }, ...children)` | as one control: a stack that takes focus, a click, Space or Return |

Stacks take `gap`, `padding` (one length, `[vertical, horizontal]`, or `[top,
right, bottom, left]`; a length is a number of pixels, or a string with its unit,
`"8px"` or `"0.5rem"`, a rem being 16px as in style sheets), `align` (across: `start`, `center`, `end`, `stretch`),
`justify` (along: `start`, `center`, `end`, `between`, `around`) and `wrap`.

Every node takes sizes: `w` and `h` as pixels, a percentage of the parent
(`"50%"`) or `"fill"`; `grow` for a share of the space left over; `min_w`,
`max_w`, `min_h`, `max_h`; and `hidden`. Without a size a node takes what its
content needs: a button, select, menu or text field is its text and the
[padding](styling.md#lengths-and-spacing) the style sheet gives it.

The usual window is a column with a fixed bar and a part that grows:

```ts
vstack({ grow: 1 },
  toolbar({ padding: 8, gap: 8 }, /* buttons */),
  split({ ratio: 0.3 },
    scroll({ padding: 8 }, /* the sidebar */),
    vstack({ grow: 1, padding: 12 }, /* the detail */)));
```

When something isn't where you expect, `osctl inspect lint` finds the common
mistakes (a window that doesn't grow, text cut off, a node sticking out), and
`Ctrl+Alt+I` shows each node's box. See [debugging.md](debugging.md).

## Widgets

| builder | what it is | what it reports |
| --- | --- | --- |
| `label({ text })` | text; `runs` for rich text, `truncate` for one line with "…" | |
| `button({ label, icon })` | a push button; `class: "primary"` for the main action | `onClick` |
| `buttonGroup(props, ...buttons)` | buttons joined in a row (a segmented control), each given as `button`'s props | each button's `onClick` |
| `checkbox({ label, checked })`, `toggle(...)` | a box, or a switch | `onChange(checked)` |
| `slider({ value, min, max, step })` | a slider | `onChange(value)` |
| `select({ options, value })` | a button that opens a menu and keeps the choice | `onChange(value)` |
| `menu({ label, icon, options })` | a button that opens a menu of actions | `onChoose(option)` |
| `textField({ value, placeholder })` | one line of text; `secret` for passwords, `search` for one Escape clears, `scrub` for a number to drag | `onChange`, `onSubmit`, `onSelect`, `onScrub` |
| `textArea({ value, syntax })` | many lines; `syntax` styles Markdown or code as it's typed | `onChange`, `onSelect` |
| `richText({ paragraphs, control, pages })` | a document of styled paragraphs, lists and pictures on pages ([below](#documents)) | `onEdit`, `onParagraph`, `onPages` and more |
| `icon({ name, size })` | a [Lucide](https://lucide.dev/icons) icon, by name | |
| `image({ blob, fit })` | a PNG or JPEG from a blob | `onClick`, `onState` |
| `rect({ color, radius, gradient })` | a filled box, for colour and decoration | `onClick` |
| `path({ d, view_box })` | an SVG-style vector shape, sharp at any size | `onClick` |
| `graph({ values, count })` | a bar graph of recent values | |
| `progressBar({ value })` | a progress bar, with `loadWithProgress` (below) | |
| `progress({ value })` | a bare progress bar: `value` from 0 to 1, or null while there's no telling | |
| `html({ doc })` | a simple HTML page (an email, a help page), as app-host parses it | `onLink` |
| `terminal({ pty })` | a terminal on a session from `pty.open()` | |
| `surface({ service, id })` | frames another service draws: a web page, a PDF page, a video | |
| `shader({ effect, blob })` | one of the compositor's GPU effects (frosted glass, shadow, CRT...) over a picture | |
| `virtualList`, `table`, `treeTable` | long lists, tables and trees (below) | selection and more |
| `details({ summary, open, name }, ...body)` | a section that opens and closes, as HTML's `<details>`; those with one `name` open one at a time | `onToggle(open)` |
| `datePicker()`, `colorPicker()` | ready-made dialogs | `onPick`, `onChange` |

Colours in props are written as in CSS (`"#336699"`, `"tomato"`) or as a theme
token, `"$accent"`, `"$muted"`, `"$danger"` and the rest of the
[system variables](styling.md#the-system-variables), which follow the light and dark
themes. Prefer tokens and style sheet classes to fixed colours.

`colorPicker` offers sliders in RGB, HSL, HWB, Lab, LCH, Oklab and OKLCH, takes any CSS
colour as text, and has a tab of palettes. Open Color comes with it. To offer the
palettes installed on the computer too, ask for `{ "type": "Palette", "access": ["read"] }`
in your permissions:

```ts
const picker = colorPicker({ palettes: installedPalettes() });
picker.open("oklch(66.9% 0.158 248)", setColour); // hears "#rrggbb"; format: "css" keeps the form it's picked in
```

A palette is a `Palette` document: `{"name": "Brand", "colors": [{"color": "#f60", "name":
"Orange"}], "columns": 8}`. People add them in Settings, under Colours, from a list of CSS
colours, a GIMP palette or JSON (`parsePalette` reads all three), and
`osctl db create Palette JSON` does it from a terminal.


### Documents

`richText` is what a word processor edits: paragraphs with their own alignment, indent,
spacing and list markers, text in any mix of fonts, sizes and colours, and pictures,
laid out on paper of the size `pages` gives. The Writer app is built on it.

Typing never waits for the app. The text area makes each edit at once and tells the app
with `onEdit`; the app makes the same edit to its own copy, and saves that. To change how
something looks, or to paste or undo, the app sends paragraphs back:

```ts
const control = richControl();
richText({
  control,
  paragraphs: [{ runs: [{ text: "Hello, " }, { text: "world", weight: "bold" }] }],
  pages: { w: 816, h: 1056, margins: [96, 96, 96, 96], numbers: true }, // US Letter
  onEdit: (e) => {
    rev = e.rev;
    // Take `e.remove` characters out at `e.at`, and put `e.insert` in, looking like `e.look`.
  },
});
// Paragraph 0 centred, as the app last heard of it:
control.change({ rev, at: 0, remove: 1, insert: [{ align: "center", runs }] });
```

- **`rev`** is the last edit the app had heard of. Anything typed since is made again over
  the change, so nothing is lost. The other way round, `onEdit`'s `seen` says how many of
  the app's changes an edit was made after: move one made before a change along by what
  that change did to the text (`crossed` in `apps/writer/src/model.ts` does it).
- **`onParagraph`** reports Tab, Shift-Tab, and Return or Backspace where they'd mean
  something else in a list or at a paragraph's start. Nothing happens until the app acts.
- **Undo and the clipboard** are the app's: offer the `undo` and `redo` actions, and hear
  `onCopy`, `onCut` and `onPaste`.
- **A PDF**: the window's `exportCanvas` takes a `richText`, and writes a page for each.
- Paper is white and its text dark in both themes. The document's colours are its own.

**Things placed on the pages** are pictures and shapes that aren't in the text. Give
`things` two canvases with `edit`, one behind the words and one in front, whose children
are `pinned`:

```ts
richText({
  control, paragraphs, pages,
  things: {
    behind: canvas({ edit: true }),
    front: canvas(
      { edit: true, onEdit },
      pinned({ para: "p2" }, rect({ object: "note", x: 96, y: 0, w: 120, h: 80, color: "#fff3a3" })),
    ),
  },
});
```

- **Where they are**: `x` is from the paper's left edge, and `y` from the top of a page
  (`{ page: 0 }`) or of the paragraph with that `name` (`{ para: "p2" }`), which it then
  moves with.
- **Making room for them**: the text runs straight on past a thing unless `avoid` says to
  stop above it and go on below: `[{ object: "note", on: { para: "p2" }, y: 0, h: 80 }]`.
  With `x` and `w` too, it goes beside it, on the side with more room.
  A thing that goes with a paragraph is where that would start if it took no room, so it
  doesn't push itself down.
- **Editing** is a canvas's: `onEdit`, `onObjects` and the rest. They scroll and zoom with
  the pages, and snap to the paper, its margins and each other.
- **Pinning one elsewhere**: each change in `onEdit`, and `onPlaces` for what's selected,
  says which page and paragraph it's by, and how far each is from where it's pinned now.
  Take that from its `y` as you change its pin, and it stays where it is.
- **A text box** is a `group` that's an object and holds a `richText` with `fits`, as large
  as it. A double click or Enter opens it to type in, Escape goes back to the object, and
  the canvas's `onTyping` says which one is open. It never scrolls: `onTall` says how tall
  its words are, for the app to make both that tall.
- **`least`** in `pages` keeps pages the text doesn't reach.
- **`bare`** in `pages` is for cards and posters: there's no text to type, only what's
  placed. `onPages` then says which page is looked at, and `onParas` where the paragraphs
  things were pinned to are, to pin them to their pages instead.

It has no tables, columns, footnotes or links yet, and pictures in the text sit in a
paragraph of their own. Every paragraph is measured when a document opens, so a very long one opens slowly.

### Text you edit from code

A text widget given a `control` can be told to select and focus:

```ts
const find = textControl();
textField({ control: find, value: query, onChange: setQuery });
find.focus();
find.select(0, 5);
find.focusAll(); // the focus, with all its text selected
```

A text widget given `bind: { doc, path }` edits a document's text field
directly: typing goes straight to the database as collaborative text, with no
round trip through the app, and changes made elsewhere show as they happen. It's
how the Editor works. See [data.md](data.md#editing-text-in-place).

## Lists

`each(items, key, render)` makes a column with a row for each item of a signal,
kept by key: a row whose key stays keeps its nodes and gets the new value
through its accessor, new keys get new rows, and rows for keys that went are
destroyed with their effects.

```ts
each(books, (b) => b.id, (book) => label({ text: () => book().title }), { gap: 4 })
```

`eachInRow` is the same across a row (tags; with `wrap: true`, on as many lines
as they need).

`each` makes nodes for every item. For long lists, hundreds of rows or more,
use `virtualList`, which makes nodes only for the rows on screen:

```ts
virtualList(
  {
    count: () => songs().length,
    rowHeight: 28,
    selectable: "multiple",
    selected,
    onSelectionChange: setSelected,
    onActivate: (row) => play(songs()[row]),
    grow: 1,
  },
  (row) => label({ text: () => songs()[row]?.title ?? "", truncate: true }),
);
```

The compositor draws the selection and moves it with the mouse and keyboard
(Shift and Command clicks, arrows, Command-A); the app hears each change.
`onReorder(from, to)` lets the user drag rows to new places.
`listStatus({ loading, empty })` beside a list shows "Loading…" until the data
comes, then the `empty` message, so give that as a function that's `""` while
there are rows: `empty: () => (books().length ? "" : "No books yet.")`.

`table` is a virtual list with column headers the user can resize and click to
sort. Render each row as an `hstack` with one node per column:

```ts
const [sort, setSort] = signal<Sort | undefined>(undefined);
table(
  {
    columns: [
      { key: "title", title: "Title", width: 200, grow: 1, sortable: true },
      { key: "year", title: "Year", width: 60, align: "right", sortable: true },
    ],
    sort,
    onSort: (key) => setSort(nextSort(sort(), key)),
    count: () => rows().length,
    rowHeight: 24,
    striped: true,
    grow: 1,
  },
  (i) => hstack({},
    label({ text: () => rows()[i]?.title ?? "", truncate: true }),
    label({ text: () => String(rows()[i]?.year ?? ""), align: "right" })),
);
```

`treeTable` is a table whose rows open and close, with `treeModel` and
`loadChildren` to load children as they're opened (Files and the Inspector use
it). `children.refresh(item)` loads a row's again, its old ones shown until the
new come; `children.forget()` drops them, to load when next opened.

## Menus, dialogs and keys

- **App menu**: `openWindow`'s `menu` and `onMenu` (above).
- **Context menus**: any node takes `contextMenu: ["Rename", "Delete"]` and
  `onContextMenu(item)`, shown on a right-click, two-finger click or
  Control-click. On a selectable list the click selects the row first. For a
  click that does something at once instead (a flag on a game's board),
  `onSecondaryClick({ x, y, w, h })` hears it and where it was.
- **Dialogs**: put a `dialog` last in the window's content and show it with
  `hidden`. It takes all the window's input while shown; `onCancel` hears
  Escape. Its top stays where it opened as its content grows or shrinks, unless it
  would no longer fit.

  ```ts
  const [asking, setAsking] = signal(false);
  dialog({ hidden: () => !asking(), padding: 16, gap: 12, onCancel: () => setAsking(false) },
    label({ text: "Delete this book?" }),
    hstack({ gap: 8, justify: "end" },
      button({ label: "Cancel", onClick: () => setAsking(false) }),
      button({ label: "Delete", class: "primary", onClick: remove })));
  ```

- **Keys**: any node takes `onKey(e)`, which hears the keys the focused widget
  didn't use, as the web names them (`e.key` is `"ArrowLeft"`, `"Enter"`,
  `"z"`), with `e.mods` (`shift`, `ctrl`, `alt`, and `logo` for Command). Add
  `focusable: true` so Tab can reach it. Text fields (but for Escape), lists and
  buttons keep the keys they use, but Command with a letter (other than the Edit
  menu's A, C, V, X and Z) comes here from them too. It's for keys that are the
  app's input, such as a game's arrows. For a command, declare an
  [action](#actions) instead, even one with a key alone (a game's `H` for Hint),
  which then never comes here
  (`isCommand` and `printing.isPrintKey` are deprecated).

## Dragging

- **Rows of a list**: `virtualList`'s `onReorder`, above.
- **Free dragging**: a node with `onClick` and `drag: { group, rank }` can be
  picked up; the compositor moves it (and the nodes of its group with the same
  rank or higher, a card and the cards on it) under the pointer. A node with
  `dropTarget: "name"` receives it, and `onDragDrop(target)` hears where it
  landed. Set the dragged nodes' new `x` and `y` to keep them there; otherwise
  they slide back. Cards uses this.
- **Animation**: `transition: { x: 200, color: [150, "ease-in-out"] }` makes
  the compositor move those props to new values over that many milliseconds
  instead of jumping. `layers(items, key, render)` is `each` in a `group`, so
  reordering items raises their nodes without rebuilding them;
  `canvasEach(items, key, render, props)` is the same on a `canvas`.

## Progress

A service method that takes a while (a big picture from the web, files from a
share) can report how it's going. The SDK keeps that in signals:

```ts
const load = loadWithProgress("feed", "load_picture", { item: id, url });
vstack({ gap: 6 },
  progressBar({ value: load.progress }),
  label({ text: () => progressText(load.progress()) }));   // "1.2 MB of 4.5 MB"
// load.state() is "loading", "done" or "failed"; load.result is the answer; load.cancel() stops it
```

A service that doesn't report progress just answers, so this is safe to use
for any request.

`requestWithProgress(to, method, params, onProgress)` is the same without
signals.

## Clipboard

`setClipboard(text)` copies. Reading with `clipboard()` needs the `clipboard`
capability; pasting into a text widget needs nothing, because the compositor
does it for the user.

The compositor also copies for the user: Command-C (or Ctrl-C) copies what's
selected in a text field, a text area, an `html` page or a label with
`selectable: true`. Pages and selectable labels are selected by dragging over
them (a double click takes a word, a triple click a paragraph, Shift-click
extends it), Command-A selects all of one, and a secondary click on a selection
offers Copy, Select All and Speak Selection, which says it aloud. Every window's
app menu has an Edit submenu (Undo, Redo, Cut, Copy, Paste, Select All, Speak Selection) that does what those shortcuts do, so an
app with `onCopy`, `onCut` or `onPaste` gets the menu items too, with nothing
more to write. Web pages (a `surface` showing `web`) copy, cut, paste and
select all with the same shortcuts, the Edit menu and a secondary click, through
the same clipboard. The clipboard can hold a picture as well as text
(`setClipboard({text, image})`, the picture by its blob): a paste brings every
form in `PasteEvent`, and a text field or area with `onPaste` hears a pasted
picture or files (it can't type them in), as the Editor does to put it in a document.
Photos copies the photo it shows. Files copies files (`files`, each by its blob,
read in by importd's `copy_file`; drives and shares stay read-only), which Mail
compose takes as attachments, as it does a picture. A page's copied text has a new line between blocks and at each
`<br>`, and leaves out list bullets. It goes as styled text too (`html`): a
clean fragment of its paragraphs, headings, list items, bold, italic, code and
web links, written afresh from the laid-out page. A text area with
`pasteHtml: true` hears a paste that has `html` in `onPaste` rather than typing
its text in: the Editor, in Markdown, turns it into Markdown
(`htmlToMarkdown`, which drops scripts, styles, attributes and any link that
isn't to the web or an address).

Where the focus isn't text (a list, a canvas, nothing), Command-C, -X and -V
(Ctrl off a Mac) go to the nearest node with `onCopy`, `onCut` or `onPaste`
that is the focused node or holds it, as keys go to `onKey`. In a selectable
`virtualList` a copy or cut says which rows are selected (`e.rows`, as
`[first, last]` ranges); put them on the clipboard with `setClipboard`. A paste
brings the clipboard's `text` (and `doc`), so an app doesn't need the
`clipboard` capability to paste what the user pasted.

```ts
virtualList({
  count: () => todos().length,
  rowHeight: 40,
  selectable: "multiple",
  onCopy: () => void setClipboard(selected().map((t) => t.title).join("\n")),
  onPaste: (e) => e.text.split("\n").forEach(addTodo),
}, row);
```

## Printing

With the `service:print` capability, an app prints a `Document` (a PDF) or an
`Image` (a JPEG or PNG) it may read:

```ts
import { button, openWindow, printing, vstack } from "moxonkit";

const print = () => void printing.print(doc);
openWindow({ title: "Letter", actions: [{ id: "print", run: print }], menu: [{ action: "print" }] }, () => vstack(
  {},
  button({ icon: "printer", label: "Print", onClick: print }),
  printing.status(),
));
```

`printing.print(id)` shows the system's print dialog, where the user picks the
printer, the pages and so on. It resolves with the job's id once they press
Print, or `undefined` if they cancel, and rejects if the app may not read the
document (`permission_denied`) or its dialog is already showing
(`limit_exceeded`). An app can't print without the dialog, or see what was chosen
in it. The job goes on without the app.

For a document made to be printed on both sides, `printing.print(id, { sides: "long" })`
starts the dialog with that. `"long"` turns the paper over its long edge and `"short"`
over its short one, which is right for a sideways page read like a book.

`printing.status()` is a node with a row for each of the app's jobs: how far it
has got, what's holding it up ("out of paper"), and a Cancel button. It takes no
room while there are none. To show them your own way, `printing.watchJobs()` is a
signal of the jobs, `printing.jobText(job)` says how one is going, and
`printing.cancel(id)` stops it.

To print what has no pages of its own, pass a page instead of an id: plain `text`, or
the same HTML tree, `images` and `firstParty` an `html` node takes.

```ts
void printing.print({ title: "Shopping", heading: [], text: "Milk\nEggs" });
void printing.print({ title: "Lunch", heading: [{ label: "From:", text: "Ann" }], html: tree, images });
```

The system splits it into pages of the paper the user picks, without cutting through a
line, a picture or a table row. A `heading` prints the title and its lines above; leave
it out to print only the page. Other nodes, a canvas or a list, can't be printed yet.

The dialog can also save a page as a PDF among the user's documents, where Reader and
search find it. There's nothing for the app to do: `print` resolves with `undefined`, as
there's no job, and `printing.status()` says it was saved for a moment. If it couldn't be,
`print` rejects with `not_saved`. The app isn't given the document.

### SVG, PDF, JPEG and PNG files

`window.exportCanvas(canvas, { format })` writes a canvas as a `"pdf"`, `"svg"`, `"jpeg"` or `"png"` file
that looks as it does on screen, and `importSvg` reads an SVG file as nodes to put on
one:

```ts
const drawing = await importSvg(fileText);
const main = await openWindow({ title: "Slide" }, () => (slide = canvas({ page: [960, 540], w: 640, h: 360 }, svg(drawing, { x: 40, y: 40, w: 400 }))));
const { blob, left_out } = await main.exportCanvas(slide, { format: "pdf", title: "Slide" });
await db.put("Document", { type: "application/pdf", title: "Slide", blob: { $blob: blob } });
```

A JPEG or a PNG has a pixel for each of the canvas's own, so its `page` says how large it is, at
most 4096 each way. To put one in Photos, make an `Image` document of it
(`{ blob: { $blob: blob }, type: "image/jpeg", width, height }`). A JPEG suits photos; a PNG keeps every pixel, so
the words in a screenshot stay sharp.

A list of canvases makes a PDF with a page each. To put several on one sheet of paper,
such as business cards or the sides of a card that folds, give the `sheets` too:

```ts
const places = [0, 1, 2, 3, 4].flatMap((row) => [72, 408].map((x) => ({ page: 0, x, y: 48 + row * 192 })));
await main.exportCanvas(card, { format: "pdf", sheets: [{ w: 816, h: 1056, places }] });
```

A place says which page goes there, counted from 0, and where its top left corner is,
in pixels, 96 to an inch. A page keeps its own size. `turn` turns it clockwise by
quarters, and `x` and `y` are then the corner of the room it takes. A sheet's `lines`,
each `[x1, y1, x2, y2]`, are drawn thin over it, to show where to cut.

Text in a PDF is text, to select and
search; in an SVG it's its letters' outlines, so it looks right without the fonts.
`left_out` says what isn't in the file: a video, a web page, a shader's effect.
See-through parts, such as soft shadows and faded groups, come out a little stronger
in the file than on screen when they're dark on light, and a little fainter when
they're light on dark: SVG and PDF viewers blend colours on their sRGB values, and the
desktop blends linear light.

`importSvg` gives plain data (`drawing.nodes`: paths, labels, images and groups), so a
document can keep it, and `drawing.unsupported` says what the file asks for that nodes
can't do: filters, patterns, markers, text along a path. Its embedded pictures are
stored in db; refer to their blobs from a document before you show them.
