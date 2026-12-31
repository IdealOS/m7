# Widget reference

Every widget and container the SDK builds, each with a picture, the code that
drew it, and its props. The pictures are drawn by the compositor from the code
beside them, in the light theme. For how to put widgets together, see
[Windows and widgets](ui.md); for colours and fonts, [Styling](styling.md).

Props given as functions of signals follow them: `text: () => name()`. A type
written `Prop<T>` takes either. Every node also takes the [common
props](#common-props): size, `grow`, `hidden`, `class`, context menus, keys
and dragging.

<!-- Written by tools/widget-docs.ts from sdk/widget-examples/ and the SDK's types: edit those, then run make widget-docs. -->

- **Text and controls**: [label](#label), [button](#button), [buttonGroup](#buttongroup), [checkbox](#checkbox), [toggle](#toggle), [slider](#slider), [select](#select), [menu](#menu), [textField](#textfield), [textArea](#textarea), [richText](#richtext)
- **Shapes and pictures**: [icon](#icon), [rect](#rect), [path](#path), [image](#image), [graph](#graph), [progressBar](#progressbar), [progress](#progress), [shader](#shader), [magnifier](#magnifier)
- **Layout**: [vstack](#vstack), [hstack](#hstack), [pressable](#pressable), [grid](#grid), [toolbar](#toolbar), [split](#split), [scroll](#scroll), [details](#details), [group](#group), [canvas](#canvas), [dialog](#dialog)
- **Lists**: [each](#each), [virtualList](#virtuallist), [table](#table), [treeTable](#treetable), [listStatus](#liststatus)
- **Ready-made dialogs**: [datePicker](#datepicker), [timePicker](#timepicker), [colorPicker](#colorpicker)
- **Content from services**: [html](#html), [terminal](#terminal), [surface](#surface)
- [Common props](#common-props)

## Text and controls

### label

Text in one style, or rich text in several (`runs`).

![label](widgets/label.png)

```ts
import { label, vstack } from "moxonkit";

export default () =>
  vstack({ padding: 16, gap: 8 },
    label({ text: "Reading List", size: 20, weight: "bold" }),
    label({ text: "Three books to read this winter", color: "$muted" }),
    label({ runs: [{ text: "Rich text " }, { text: "in runs", weight: "bold", color: "$accent" }, { text: " that wrap together." }] }),
    label({ text: "A long title that doesn't fit is cut short with an ellipsis", truncate: true, w: 260 }));
```

| prop | type | what it does |
| --- | --- | --- |
| `text` | `Prop<string>` | Its text; or give `runs`. |
| `runs` | `Prop<readonly TextRun[]>` | Rich text: runs of their own font, size, weight, slant and colour, read end to end as one text that wraps together. Each row is as tall as its largest run. Used in place of `text`. |
| `size` | `Prop<number>` | The font size in pixels (14 unless the style sheet says otherwise). |
| `color` | `Prop<string>` | A colour as CSS writes it (`#rrggbb`, `rgb()`, `tomato`, ...) or a theme token (`$muted`, `$accent`, ...). |
| `weight` | `Prop<"normal" \| "bold">` | `bold`, or `normal`. |
| `align` | `Prop<"left" \| "center" \| "right">` | Where each line sits in the label's width. |
| `truncate` | `Prop<boolean>` | One line, ending in "…" where it doesn't fit (a table's cells). |
| `selectable` | `Prop<boolean>` | Its text can be selected with the pointer (a double click takes a word, a triple click a line) and copied with Command-C. Not with `truncate`. |
| `stroke` | `Prop<string>` | Outlined text: a line round each glyph in this colour, drawn over it (with `color: "transparent"`, the outline alone). |
| `stroke_width` | `Prop<number>` | The outline's width in px (default 1). |
| `stroke_join` | `Prop<"miter" \| "round" \| "bevel">` | How its corners are drawn: `miter` (the default), `round` or `bevel`. |
| `outlines` | `Prop<readonly Outline[]>` | Bands round the glyphs, behind them, innermost first: each `width` px past the one inside it (an old movie poster's title). |
| `shadow` | `Prop<Shadow \| undefined>` | A copy of the glyphs and their outlines under them, moved and blurred: a drop shadow, or with no offset, a glow. |

### button

A push button, with a label, an icon, or both. `class: "primary"` marks the main action.

![button](widgets/button.png)

```ts
import { button, hstack } from "moxonkit";

export default () =>
  hstack({ padding: 16, gap: 8 },
    button({ label: "Cancel", onClick: () => console.log("cancelled") }),
    button({ label: "Save", class: "primary", onClick: () => console.log("saved") }),
    button({ label: "Share", icon: "share" }),
    button({ icon: "trash-2" }));
```

| prop | type | what it does |
| --- | --- | --- |
| `label` | `Prop<string>` | The text. A button with an `icon` may leave it out to be just the icon. |
| `icon` | `Prop<IconName>` | An icon drawn before the label. |
| `onClick` | `(e: ClickEvent) => void` | It was clicked, or pressed with Space or Return while it had the focus; `mod` says a click had Mod held. |
| `size` | `Prop<number>` | The font size of its label, in pixels. |
| `color` | `Prop<string>` | Its background, as CSS writes a colour or a theme token: better a class in the style sheet. |
| `text_color` | `Prop<string>` | Its label's colour, as `color`. |

### buttonGroup

Buttons joined in a row, as a segmented control, with one outline round them all.

![buttonGroup](widgets/buttonGroup.png)

```ts
import { buttonGroup, signal, vstack } from "moxonkit";

export default () => {
  const [view, setView] = signal("Week");
  const pick = (label: string) => ({ label, onClick: () => setView(label), class: () => (view() === label ? "primary" : "") });
  return vstack({ padding: 16, gap: 12 },
    buttonGroup({}, pick("Day"), pick("Week"), pick("Month")),
    buttonGroup({}, { icon: "align-left" }, { icon: "align-center" }, { icon: "align-right" }));
};
```

| prop | type | what it does |
| --- | --- | --- |
| `gap` | `Prop<Length>` | Room between children: pixels, or a string such as `"0.5rem"`. |
| `padding` | `Prop<Length \| Length[]>` | One length, `[vertical, horizontal]`, or `[top, right, bottom, left]`, each pixels or a string such as `"0.5rem"`. |
| `align` | `Prop<"start" \| "center" \| "end" \| "stretch">` | Where children sit across the stack (left to right in a column): `stretch` fills it. |
| `justify` | `Prop<"start" \| "center" \| "end" \| "between" \| "around">` | Where children sit along the stack when they don't fill it: `between` spreads them out to the ends. |
| `wrap` | `Prop<boolean>` | Put children that don't fit on further lines, as CSS `flex-wrap: wrap` does (`hstack`, `vstack` and `toolbar`). The lines go where `align` puts children, so a stack that fits on one line looks the same either way. |
| `onClick` | `() => void` | The pointer clicked it (a row of text that opens something). With `focusable: true` too it's one control, as a button is: a Tab stop with a focus ring that Enter and Space press (see `pressable`). Without, it takes no keyboard focus, so offer the same action another way. |

### checkbox

A box that's ticked or not, with a label.

![checkbox](widgets/checkbox.png)

```ts
import { checkbox, signal, vstack } from "moxonkit";

export default () => {
  const [read, setRead] = signal(true);
  return vstack({ padding: 16, gap: 10 },
    checkbox({ label: "Middlemarch", checked: read, onChange: setRead }),
    checkbox({ label: "Dune", checked: false }));
};
```

| prop | type | what it does |
| --- | --- | --- |
| `label` | `Prop<string>` | The text beside it, which can be clicked too. |
| `checked` | `Prop<boolean>` | Whether it's on. Setting it replaces what the user chose. |
| `onChange` | `(checked: boolean) => void` | The user turned it on or off. |

### toggle

A switch for a setting that takes effect at once.

![toggle](widgets/toggle.png)

```ts
import { toggle, vstack } from "moxonkit";

export default () =>
  vstack({ padding: 16, gap: 10 },
    toggle({ label: "Wi-Fi", checked: true, onChange: (on) => console.log("Wi-Fi", on) }),
    toggle({ label: "Bluetooth", checked: false }));
```

| prop | type | what it does |
| --- | --- | --- |
| `label` | `Prop<string>` | The text beside it, which can be clicked too. |
| `checked` | `Prop<boolean>` | Whether it's on. Setting it replaces what the user chose. |
| `onChange` | `(checked: boolean) => void` | The user turned it on or off. |

### slider

A value chosen by dragging along a track.

![slider](widgets/slider.png)

```ts
import { hstack, label, signal, slider } from "moxonkit";

export default () => {
  const [volume, setVolume] = signal(60);
  return hstack({ padding: 16, gap: 12, align: "center" },
    label({ text: "Volume" }),
    slider({ value: volume, min: 0, max: 100, step: 1, onChange: setVolume, grow: 1 }),
    label({ text: () => `${volume()}%`, w: 40, align: "right" }));
};
```

| prop | type | what it does |
| --- | --- | --- |
| `value` | `Prop<number>` | Where the thumb is, from `min` to `max`. |
| `min` | `Prop<number>` | The value at the left end (0 unless given). |
| `max` | `Prop<number>` | The value at the right end (100 unless given). |
| `step` | `Prop<number>` | What the value moves in (1 unless given). |
| `onChange` | `(value: number) => void` | The user moved it: called as it's dragged. |

### select

A button that opens a menu of options and keeps the one chosen.

![select](widgets/select.png)

```ts
import { hstack, label, select, signal } from "moxonkit";

export default () => {
  const [sort, setSort] = signal("Title");
  return hstack({ padding: 16, gap: 10, align: "center" },
    label({ text: "Sort by" }),
    select({ options: ["Title", "Author", "Date added"], value: sort, onChange: setSort }));
};
```

| prop | type | what it does |
| --- | --- | --- |
| `options` (required) | `Prop<string[]>` | The choices, as their labels. |
| `icon` | `Prop<IconName>` | An icon before the chosen option. |
| `value` | `Prop<string>` | The option chosen. Setting it replaces the user's choice. |
| `onChange` | `(value: string) => void` | The user chose an option. |

### menu

A button that opens a menu of actions. Unlike a select, it keeps no value.

![menu](widgets/menu.png)

```ts
import { hstack, menu } from "moxonkit";

export default () =>
  hstack({ padding: 16, gap: 10 },
    menu({ label: "Book", options: ["Mark as read", "Rename…", "Delete"], onChoose: (item) => console.log(item) }),
    menu({ icon: "ellipsis", options: ["Share", "Export"] }));
```

| prop | type | what it does |
| --- | --- | --- |
| `label` | `Prop<string>` | The button's text. A menu with an `icon` may leave it out (a ⋯ menu). |
| `icon` | `Prop<IconName>` | An icon on the button. |
| `options` (required) | `Prop<string[]>` | The actions, as their labels. |
| `onChoose` | `(option: string) => void` | Called with the option chosen. |

### textField

One line of text. `secret` hides it, for a password; `scrub` makes it a number to drag. A double click selects a word, and a triple click all of it.

![textField](widgets/textField.png)

```ts
import { label, signal, textField, vstack } from "moxonkit";

export default () => {
  const [name, setName] = signal("Ada");
  const [size, setSize] = signal("12px");
  return vstack({ padding: 16, gap: 8 },
    textField({ value: name, placeholder: "Your name", onChange: setName, onSubmit: (v) => console.log("hello", v) }),
    textField({ placeholder: "Password", secret: true }),
    textField({ value: size, scrub: { min: 8, max: 72 }, onScrub: setSize, onSubmit: setSize }),
    label({ text: () => `Hello, ${name() || "stranger"}`, color: "$muted" }));
};
```

| prop | type | what it does |
| --- | --- | --- |
| `value` | `Prop<string>` | The text. Setting it replaces what the user typed. |
| `placeholder` | `Prop<string>` | Shown, faded, while it's empty. |
| `bind` | `{ doc: string; path: string }` | Edit a text field of a document directly: typing goes straight to the database (it's collaborative text there), with no round trip to the app. The field follows the document, so changes made elsewhere show too. |
| `size` | `Prop<number>` | The font size in pixels. |
| `onChange` | `(value: string) => void` | The text changed: each edit, with the whole text. |
| `onSelect` | `(selection: [number, number]) => void` | Where the caret and selection are, `[anchor, caret]` (equal when nothing is selected), each time they move. Positions count characters (code points, as `Array.from(text)` does), as db's text does. |
| `control` | `TextControl` | Moves this widget's selection and focus from code (see `textControl`). |
| `onSubmit` | `(value: string) => void` | Return was pressed, with the text. |
| `secret` | `boolean` | Show bullets instead of the text (a password), and keep it off the clipboard. |
| `search` | `boolean` | It searches or filters: Escape clears it (`onChange` hears `""`), before it closes the dialog or floating window the field is in. |
| `scrub` | `Prop<ScrubRange \| null>` | Its text is a number, with or without a unit (`12`, `1.5rem`), to change by dragging across it: a step every few pixels, kept within this range. Up and Down step it too while it has the focus (with Shift, ten at a time), and a click edits it as text. Null, or text that isn't a number, makes it a field like any other. |
| `onScrub` | `(value: string) => void` | It was dragged or stepped, with the text as it is now: each step, as it's made. |

### textArea

Several lines of text, styled as Markdown or code as it's typed with `syntax`. A double click selects a word, and a triple click the paragraph.

![textArea](widgets/textArea.png)

```ts
import { textArea, vstack } from "moxonkit";

export default () =>
  vstack({ padding: 16 },
    textArea({
      value: "# Notes\n\nChapter 3 *drags*, but the ending is **worth it**.\n\n- Lydgate\n- Dorothea",
      syntax: "markdown",
      h: 150,
    }));
```

| prop | type | what it does |
| --- | --- | --- |
| `syntax` | `Prop<Syntax \| null>` | Style the text as it's typed: Markdown (headings, emphasis, code, links, quotes, lists, and fenced code in its language), or code in a language. The compositor does it, so it keeps up with typing. `null`: plain text. |
| `marks` | `Prop<readonly (readonly [number, number])[]>` | Stretches of the text to mark as mistakes, each `[from, to]` in characters (code points, as `onSelect` counts them): tinted and underlined in the theme's `--danger`. A checker sets them as the text changes; `[]` clears. |
| `highlight` | `Prop<readonly (readonly [number, number])[]>` | Stretches of the text to point out, as `marks` gives them, tinted in the theme's `--accent`: what something outside the text just changed, say. (A selection shows only while the area has the focus.) `[]` clears. |
| `lineNumbers` | `Prop<boolean>` | Number the lines, in a gutter left of the text: each line once, however many rows it wraps onto, the caret's brighter, and a faint band across the caret's row while it has the focus. For code. |
| `tabs` | `Prop<string \| boolean>` | Type indents, for code: what Tab types, a level of indent (`"\t"`, or spaces such as `"    "`; `true` is a tab). Tab and Shift-Tab indent and outdent the selected lines, Enter keeps the line's indent (a level more after `{`, `(`, `[`, or a colon in Python), and Backspace in an indent of spaces goes back a level. The focus then moves on with the keymap's other keys for `next-control` (Sys-Tab). Unset, Tab moves the focus. |
| `pasteHtml` | `Prop<boolean>` | A paste with styled text (its `html`, copied from a page, say) goes to `onPaste` here, rather than its plain text into the area: for an app that keeps styles in its text, as the Editor does in Markdown. Text alone still pastes as usual. |
| `emoji` | `Prop<boolean>` | Complete emoji names: a colon and a letter (`:ta`) open a list of the emoji whose names match, which Return, Tab or a click puts in the text. A whole name and a colon (`:tada:`) becomes its emoji at once. For prose, not code. |
| `readOnly` | `Prop<boolean>` | Only show the text: it can be selected, copied and scrolled, but typing, pasting and cutting do nothing. The app still sets `value`. |
| `value` | `Prop<string>` | The text. Setting it replaces what the user typed. |
| `placeholder` | `Prop<string>` | Shown, faded, while it's empty. |
| `bind` | `{ doc: string; path: string }` | Edit a text field of a document directly: typing goes straight to the database (it's collaborative text there), with no round trip to the app. The field follows the document, so changes made elsewhere show too. |
| `size` | `Prop<number>` | The font size in pixels. |
| `onChange` | `(value: string) => void` | The text changed: each edit, with the whole text. |
| `onSelect` | `(selection: [number, number]) => void` | Where the caret and selection are, `[anchor, caret]` (equal when nothing is selected), each time they move. Positions count characters (code points, as `Array.from(text)` does), as db's text does. |
| `control` | `TextControl` | Moves this widget's selection and focus from code (see `textControl`). |

### richText

A document of styled paragraphs, lists and pictures, on pages with `pages`. The app keeps a copy, and hears each edit.

![richText](widgets/richText.png)

```ts
import { richControl, richText, vstack } from "moxonkit";

export default () =>
  vstack({ padding: 16 },
    richText({
      control: richControl(),
      h: 190,
      paragraphs: [
        { runs: [{ text: "Garden plan", size: 24, weight: "bold", color: "#1f4e8c" }], after: 6 },
        { runs: [{ text: "The plot gets " }, { text: "sun until four", weight: "bold" }, { text: ", and needs:" }], after: 6 },
        { runs: [{ text: "tomatoes, " }, { text: "staked", italic: true }], indent: 28, marker: "\u2022" },
        { runs: [{ text: "lavender", highlight: "#fff2a8" }, { text: " for the bees" }], indent: 28, marker: "\u2022" },
      ],
    }));
```

| prop | type | what it does |
| --- | --- | --- |
| `paragraphs` (required) | `readonly RichParagraph[]` | What it holds at first. Later changes go through `control`. |
| `control` (required) | `RichControl` |  |
| `pages` | `Prop<RichPages \| null>` | Its paper; without, it's one long page as wide as the area. |
| `zoom` | `Prop<number>` | How large it's shown, 0.5 to 2 (1). |
| `highlight` | `Prop<readonly (readonly [number, number])[]>` | Stretches of the text to point out, as `[from, to]` characters: what's found, say. |
| `marks` | `Prop<readonly (readonly [number, number])[]>` | Mistakes, as `[from, to]` characters: underlined in the theme's `--danger`. What's typed moves them along until they're set again. |
| `onMark` | `(at: readonly [number, number]) => readonly string[] \| Promise<readonly string[]>` | A secondary click on one of `marks` selected it and opened the text's menu: what can be done about it, up to 20 labels for the top of that menu. They may take a moment to come. |
| `onMarkMenu` | `(item: string, at: readonly [number, number]) => void` | One of the labels `onMark` gave was chosen. |
| `onLink` | `(address: string) => void` | A link was clicked with Command held: its address, as the document has it. Check it before opening it if the document may hold any. |
| `fits` | `Prop<boolean>` | Never scroll: show all of it, and say by `onTall` how tall to make it. For words in an object on a canvas, which a double click or Enter opens to type in and Escape closes. |
| `onTall` | `(h: number) => void` | With `fits`: how tall it has to be for its words, in px. |
| `readOnly` | `Prop<boolean>` | It can be read, selected and copied but not typed in. |
| `onEdit` | `(e: RichEdit) => void` | The user edited it. Make the same edit to the app's copy: see {@link RichEdit}. |
| `onSelect` | `(selection: [number, number]) => void` | The selection moved, `[anchor, caret]`. After an edit, it comes after `onEdit`. |
| `onParagraph` | `(e: ParagraphKey) => void` | A list's or an indent's key: see {@link ParagraphKey}. |
| `onPages` | `(e: { page: number; pages: number; y?: number }) => void` | The page the caret is on, from 1, and how many there are. On `bare` ones, the page in the middle of the view, and about how far down it (`y`) that is. |
| `onLost` | `(rev: number) => void` | A change of the app's came too late to make: send the whole document again, as a change from this edit. |
| `things` | `PageThings` | Things placed on its pages: see {@link pinned}. |
| `avoid` | `Prop<readonly Avoid[]>` | What its text makes room for. |
| `tables` | `Prop<Readonly<Record<string, RichTable>>>` | How its tables look, by their ids. Paragraphs in one that isn't here are as any others. |
| `onTable` | `(e: { table: string; columns: { id: string; w: number }[] }) => void` | A line between two columns was dragged: the table's columns as they're to be, `w` in px. They show like that until `tables` has other columns for it. |
| `onParas` | `(at: Readonly<Record<string, { page: number; y: number }>>) => void` | Where the paragraphs that have something pinned to them are, by `name`: the page, and how far down that each starts. |

## Shapes and pictures

### icon

A Lucide icon (lucide.dev), by name, drawn like a character of text.

![icon](widgets/icon.png)

```ts
import { hstack, icon } from "moxonkit";

export default () =>
  hstack({ padding: 16, gap: 16, align: "center" },
    icon({ name: "book-open", size: 24 }),
    icon({ name: "star", size: 24, color: "$accent" }),
    icon({ name: "heart", size: 24, color: "$danger" }),
    icon({ name: "music", size: 24, color: "$muted" }));
```

| prop | type | what it does |
| --- | --- | --- |
| `name` (required) | `Prop<IconName>` | The icon, by its name on lucide.dev (`"play"`, `"book-open"`). |
| `size` | `Prop<number>` | Its size in pixels (default: the text size). |
| `color` | `Prop<string>` | A colour as CSS writes it (`#rrggbb`, `rgb()`, `tomato`, ...) or a theme token (`$muted`, `$accent`, ...); the text colour by default. |

### rect

A filled box, for colour and decoration: a solid colour, a gradient, a border.

![rect](widgets/rect.png)

```ts
import { hstack, rect } from "moxonkit";

export default () =>
  hstack({ padding: 16, gap: 12 },
    rect({ w: 64, h: 64, color: "$accent", radius: 8 }),
    rect({ w: 64, h: 64, color: "#f59e0b", gradient: "#dc2626", radius: 32 }),
    rect({ w: 64, h: 64, color: "transparent", border_color: "$border", border_width: 2, radius: 8 }));
```

| prop | type | what it does |
| --- | --- | --- |
| `color` | `Prop<string>` | Its fill, as CSS writes a colour or a theme token (`$accent`); with `gradient`, where the gradient starts. |
| `radius` | `Prop<number>` | Its corners' radius in pixels. |
| `border_color` | `Prop<string>` | Its border's colour; it has none without `border_width`. |
| `border_width` | `Prop<number>` | Its border's width in pixels, drawn inside it. |
| `gradient` | `Prop<string \| string[]>` | Fill with a gradient (linear unless `gradient_shape` says otherwise): from `color` to one colour, or through a list of two to eight colours (any past the eighth are left out). Colours blend as in CSS, in premultiplied sRGB: red to blue is purple halfway, and a fade to `transparent` keeps its hue. With a border, it's laid out across the inside of the border and repeats out under it, the border's colour over it, as CSS draws a background. |
| `gradient_stops` | `Prop<number[]>` | Where each colour of a `gradient` list sits along it, 0 (start) to 1 (end), one number per colour; spread evenly without. As in CSS, a position may be past either end, and one before the stop ahead of it moves up to it, making a hard edge. |
| `gradient_angle` | `Prop<number>` | A linear gradient's direction in CSS degrees: 0 up, 90 right, 180 (the default) down. |
| `gradient_shape` | `Prop<"linear" \| "circle" \| "ellipse">` | The gradient's shape: straight bands (`"linear"`, the default), or rings round `gradient_center` as in CSS's `radial-gradient()`, `"circle"` or `"ellipse"`. Its stops are then placed out from the centre: 0 at it, 1 at `gradient_size`. |
| `gradient_center` | `Prop<[number, number]>` | A radial gradient's centre, `[x, y]` as fractions of the rect: `[0.5, 0.5]`, its middle, by default. Outside the rect is allowed. |
| `gradient_size` | `Prop<"closest-side" \| "farthest-side" \| "closest-corner" \| "farthest-corner" \| number \| [number, number]>` | How far a radial gradient reaches, as in CSS: to the closest or farthest side or corner of the rect (`"farthest-corner"` by default), a radius in px, or for an ellipse its `[x, y]` radii in px. An ellipse sized to a corner keeps the shape the side would give it. |
| `gradient_grain` | `Prop<number>` | Still, film-like grain over its fill, 0 (none) to 1 (the most): a flat `color` or a gradient. It moves with the rect. Beats a style sheet's `background-grain`. |
| `border_gradient` | `Prop<string \| string[]>` | Shade the border (`border_width` wide) with a gradient instead of `border_color`: from `border_color` to one colour, or through a list, as `gradient` does. It's laid out across the whole rect, as CSS lays out a `border-box` background, and lies under the fill, which covers it inside the border: a translucent fill shows it through, and a fill's `gradient` is laid out across the inside of the border. The other `border_gradient_` props are as the fill's. A style sheet's `border-image` or gradient-border background gives one too; a rect's own beats it. |
| `border_gradient_stops` | `Prop<number[]>` | Where each of `border_gradient`'s colours is, 0 to 1, as `gradient_stops`. |
| `border_gradient_angle` | `Prop<number>` | `border_gradient`'s angle, as `gradient_angle`. |
| `border_gradient_shape` | `Prop<"linear" \| "circle" \| "ellipse">` | `border_gradient`'s shape, as `gradient_shape`. |
| `border_gradient_center` | `Prop<[number, number]>` | A radial `border_gradient`'s centre, as `gradient_center`. |
| `border_gradient_size` | `Prop< "closest-side" \| "farthest-side" \| "closest-corner" \| "farthest-corner" \| number \| [number, number] >` | A radial `border_gradient`'s size, as `gradient_size`. |
| `border_gradient_slice` | `Prop<number>` | Draw `border_gradient` as CSS's `border-image` does: sliced this many px in from each edge, the corners stretched to the border's corners and the edges along it, over the fill. Its corners are square whatever `radius` is (the fill keeps it), as browsers draw it. |
| `onClick` | `() => void` | The pointer clicked it. A rect takes no keyboard focus, so offer the same action another way too. |

### path

A vector shape from SVG path data, filled or stroked, sharp at any size.

![path](widgets/path.png)

```ts
import { hstack, path } from "moxonkit";

const HEART = "M12 21s-7-4.4-9.5-9C1 8.5 3 5 6.5 5c2 0 3.5 1.2 5.5 3.5C14 6.2 15.5 5 17.5 5 21 5 23 8.5 21.5 12 19 16.6 12 21 12 21z";

export default () =>
  hstack({ padding: 16, gap: 16 },
    path({ d: HEART, view_box: [0, 0, 24, 24], w: 64, h: 64, fill: "$danger" }),
    path({ d: HEART, view_box: [0, 0, 24, 24], w: 64, h: 64, fill: "transparent", stroke: "$accent", stroke_width: 1.5 }));
```

| prop | type | what it does |
| --- | --- | --- |
| `d` | `Prop<string>` | SVG path data (`M`, `L`, `H`, `V`, `C`, `S`, `Q`, `T`, `A`, `Z`, and their relative forms), at most 256 KB. Data that isn't valid, or makes more than 50,000 curves, is refused: the commit fails, saying why. |
| `blob` | `Prop<string>` | For big artwork instead of `d`: a blob of SVG path data (at most 4 MB), by its SHA-256. If it isn't valid, `onError` hears why. |
| `view_box` | `Prop<readonly [number, number, number, number]>` | The part of path space to show, `[x, y, w, h]`, scaled to fit the node keeping its shape, and centred, as SVG's `viewBox` does. Without it, a path unit is a px from the node's top left. |
| `fill` | `Prop<string>` | Its colour: `#rrggbb`, `#rrggbbaa` or a theme variable (default: the text colour), or `none`. A path with a `stroke` and no `fill` is only stroked. Or a CSS gradient, `linear-gradient(45deg, red, var(--accent))`, or `radial-`, `conic-` or `repeating-` ones, laid out across the shape's own box, its px path units; one that isn't valid is refused, as `d` is. |
| `fill_rule` | `Prop<"nonzero" \| "evenodd">` | Which parts of a shape that crosses itself, or has holes, are inside: `nonzero` (the default) or `evenodd`. |
| `stroke` | `Prop<string>` | An outline along it, in this colour, or a gradient as `fill` takes, across the same box. |
| `stroke_width` | `Prop<number>` | The outline's width, in path units (px without a view box); 1 unless set. 0 is a hairline: one device pixel wide at any zoom. |
| `stroke_cap` | `Prop<"butt" \| "round" \| "square">` | How open ends finish: `butt` (the default), `round` or `square`. |
| `stroke_join` | `Prop<"miter" \| "round" \| "bevel">` | How corners are drawn: `miter` (the default), `round` or `bevel`. |
| `stroke_miter` | `Prop<number>` | How far a miter may reach, in stroke widths, before the corner is bevelled instead (default 4). |
| `stroke_dash` | `Prop<readonly number[]>` | Dashes: on and off lengths, in path units (an odd list goes round twice). |
| `stroke_dash_offset` | `Prop<number>` | How far into the dash pattern the line starts. |
| `outlines` | `Prop<readonly Outline[]>` | Bands round it, behind it, innermost first: each `width` path units past the one inside it. |
| `shadow` | `Prop<Shadow \| undefined>` | A copy of it and its outlines under it, moved and blurred. |
| `onError` | `(error: { message: string }) => void` | Its blob's path data couldn't be used. |

### image

An image from a blob; its natural size unless given `w` and `h`.

No picture: It shows a picture from a blob: an asset (`asset("logo.png")`) or a document's.

| prop | type | what it does |
| --- | --- | --- |
| `blob` (required) | `Prop<string>` | The blob holding the image (a PNG or JPEG), by its SHA-256. |
| `radius` | `Prop<number>` | Its corners' radius in pixels: the picture is clipped to them. |
| `fit` | `Prop<"cover" \| "contain">` | How the picture fills a box of another shape (given `w` and `h`): `cover` fills the box and crops what overflows, `contain` fits all of it inside, centred. Left out, it's stretched to the box. |
| `turn` | `Prop<number>` | Quarter turns clockwise to draw it turned by (`1` is a quarter turn right, `-1` or `3` left); its own size turns with it. The blob is unchanged. |
| `onClick` | `() => void` | The pointer clicked it. An image takes no keyboard focus, so offer the same action another way too (a button, or a list's Enter). |
| `onState` | `(state: "shown" \| "failed") => void` | Its picture is drawn (`shown`), or can't be (`failed`: not there, or not a picture). Until then it's a placeholder box; a big photo takes a moment to read and decode. Told again for each new `blob`. |

### graph

A bar graph of recent values, each 0 to 1, newest on the right.

![graph](widgets/graph.png)

```ts
import { graph, vstack } from "moxonkit";

const LOAD = [0.12, 0.3, 0.22, 0.45, 0.38, 0.6, 0.52, 0.7, 0.41, 0.55, 0.66, 0.8, 0.58, 0.47, 0.62];

export default () =>
  vstack({ padding: 16 },
    graph({ values: LOAD, count: 20, h: 80, color: "$accent" }));
```

| prop | type | what it does |
| --- | --- | --- |
| `values` (required) | `Prop<readonly number[]>` | One bar per number, each 0 to 1 (clamped), oldest first. |
| `count` | `Prop<number>` | Slots across the graph; the bars fill them from the right. Defaults to `values.length`. |
| `color` | `Prop<string>` | The bars' colour, such as `$accent` or `#22c55e`. Defaults to the accent. |
| `radius` | `Prop<number>` | The bars' corners' radius in pixels. |

### progressBar

How far something has got, from a service's progress or a total of your own.

![progressBar](widgets/progressBar.png)

```ts
import { progressBar, vstack } from "moxonkit";

export default () =>
  vstack({ padding: 16, gap: 14 },
    progressBar({ value: { done: 1_200_000, total: 4_500_000, unit: "bytes" }, text: true }),
    progressBar({ value: { done: 12, total: 40, unit: "items" }, noun: "files", text: true }),
    progressBar({ value: { done: 3_000_000, unit: "bytes" }, text: true }));
```

| prop | type | what it does |
| --- | --- | --- |
| `value` (required) | `Prop<Progress \| null \| undefined>` | What to show; null hides the bar's fill (nothing yet). |
| `text` | `Prop<boolean>` | Show the words (`progressText`) under the bar (default true). |
| `noun` | `string` | Names the items for `progressText` ("files"). |
| `thickness` | `number` | The bar's height in px (default: the style sheet's `progress` height, 6 in the built-in one). |
| `gap` | `Prop<Length>` | Room between children: pixels, or a string such as `"0.5rem"`. |
| `padding` | `Prop<Length \| Length[]>` | One length, `[vertical, horizontal]`, or `[top, right, bottom, left]`, each pixels or a string such as `"0.5rem"`. |
| `align` | `Prop<"start" \| "center" \| "end" \| "stretch">` | Where children sit across the stack (left to right in a column): `stretch` fills it. |
| `justify` | `Prop<"start" \| "center" \| "end" \| "between" \| "around">` | Where children sit along the stack when they don't fill it: `between` spreads them out to the ends. |
| `wrap` | `Prop<boolean>` | Put children that don't fit on further lines, as CSS `flex-wrap: wrap` does (`hstack`, `vstack` and `toolbar`). The lines go where `align` puts children, so a stack that fits on one line looks the same either way. |
| `onClick` | `() => void` | The pointer clicked it (a row of text that opens something). With `focusable: true` too it's one control, as a button is: a Tab stop with a focus ring that Enter and Space press (see `pressable`). Without, it takes no keyboard focus, so offer the same action another way. |

### progress

A bare progress bar, drawn by the compositor and themed by style sheets.

![progress](widgets/progress.png)

```ts
import { progress, vstack } from "moxonkit";

export default () =>
  vstack({ padding: 16, gap: 14 },
    progress({ value: 0.25 }),
    progress({ value: 0.7, h: 10 }),
    // No value: there's no telling how far, so it shows a soft stripe.
    progress({ value: null }));
```

| prop | type | what it does |
| --- | --- | --- |
| `value` | `Prop<number \| null>` | How much is done, from 0 to 1. Leave it out, or set it to null, while there's no telling: the bar shows a soft stripe instead. |

### shader

One of the compositor's built-in effects over a picture, run on the GPU.

No picture: It runs one of the compositor's effects over a picture from a blob.

| prop | type | what it does |
| --- | --- | --- |
| `effect` (required) | `Prop<string>` | Which of the compositor's built-in effects: Shader Lab's library (github.com/joshmarinacci/shader-lab), by file name, as `"frosted"`, `"shadow"`, `"liquid_glass"` or `"crt"` (crates/compositor/src/effects). One it doesn't have draws nothing. |
| `blob` (required) | `Prop<string>` | The source picture (a PNG or JPEG blob, by its SHA-256), stretched over the node. |
| `backdrop` | `Prop<string>` | What's beneath, for `bg()` and the glass effects: the source when left out. |
| `params` | `Prop<Readonly<Record<string, ShaderValue>>>` | The effect's parameters (its `// |
| `progress` | `Prop<number>` | How far a transition effect (zoom, dissolve) has got, 0 to 1 (default 1: shown). |
| `padding` | `Prop<number>` | Room left round the picture for shadows and glows, in px (default 0). |
| `animate` | `Prop<boolean>` | Redraw every frame, for effects that move with time (default false: they hold still). |
| `radius` | `Prop<number>` | Its corners' radius in pixels. |

### magnifier

What's under the window on the screen, enlarged with hard-edged pixels: the middle of it shows what's right under its middle.

No picture: It shows the screen under its window.

| prop | type | what it does |
| --- | --- | --- |
| `zoom` | `Prop<number>` | How many of the screen's pixels each one shown is across: a whole number, 1 to 32 (default 8). |

## Layout

### vstack

Children in a column, with `gap`, `padding`, `align` and `justify`.

![vstack](widgets/vstack.png)

```ts
import { button, label, vstack } from "moxonkit";

export default () =>
  vstack({ padding: 16, gap: 8, align: "start" },
    label({ text: "Middlemarch", weight: "bold" }),
    label({ text: "George Eliot", color: "$muted" }),
    button({ label: "Open" }));
```

| prop | type | what it does |
| --- | --- | --- |
| `gap` | `Prop<Length>` | Room between children: pixels, or a string such as `"0.5rem"`. |
| `padding` | `Prop<Length \| Length[]>` | One length, `[vertical, horizontal]`, or `[top, right, bottom, left]`, each pixels or a string such as `"0.5rem"`. |
| `align` | `Prop<"start" \| "center" \| "end" \| "stretch">` | Where children sit across the stack (left to right in a column): `stretch` fills it. |
| `justify` | `Prop<"start" \| "center" \| "end" \| "between" \| "around">` | Where children sit along the stack when they don't fill it: `between` spreads them out to the ends. |
| `wrap` | `Prop<boolean>` | Put children that don't fit on further lines, as CSS `flex-wrap: wrap` does (`hstack`, `vstack` and `toolbar`). The lines go where `align` puts children, so a stack that fits on one line looks the same either way. |
| `onClick` | `() => void` | The pointer clicked it (a row of text that opens something). With `focusable: true` too it's one control, as a button is: a Tab stop with a focus ring that Enter and Space press (see `pressable`). Without, it takes no keyboard focus, so offer the same action another way. |

### hstack

Children in a row. `grow` gives a child the space left over.

![hstack](widgets/hstack.png)

```ts
import { button, hstack, label } from "moxonkit";

export default () =>
  hstack({ padding: 16, gap: 8, align: "center" },
    label({ text: "Dune", grow: 1 }),
    button({ label: "Edit" }),
    button({ icon: "trash-2" }));
```

| prop | type | what it does |
| --- | --- | --- |
| `gap` | `Prop<Length>` | Room between children: pixels, or a string such as `"0.5rem"`. |
| `padding` | `Prop<Length \| Length[]>` | One length, `[vertical, horizontal]`, or `[top, right, bottom, left]`, each pixels or a string such as `"0.5rem"`. |
| `align` | `Prop<"start" \| "center" \| "end" \| "stretch">` | Where children sit across the stack (left to right in a column): `stretch` fills it. |
| `justify` | `Prop<"start" \| "center" \| "end" \| "between" \| "around">` | Where children sit along the stack when they don't fill it: `between` spreads them out to the ends. |
| `wrap` | `Prop<boolean>` | Put children that don't fit on further lines, as CSS `flex-wrap: wrap` does (`hstack`, `vstack` and `toolbar`). The lines go where `align` puts children, so a stack that fits on one line looks the same either way. |
| `onClick` | `() => void` | The pointer clicked it (a row of text that opens something). With `focusable: true` too it's one control, as a button is: a Tab stop with a focus ring that Enter and Space press (see `pressable`). Without, it takes no keyboard focus, so offer the same action another way. |

### pressable

A card that's one control: click it, or Tab to it and press Enter or Space.

![pressable](widgets/pressable.png)

```ts
import { label, pressable, signal, vstack } from "moxonkit";

export default () => {
  const [opened, setOpened] = signal("Nothing opened yet");
  const card = (title: string, detail: string) =>
    pressable(
      { label: `${title}, ${detail}`, onClick: () => setOpened(`Opened ${title}`), padding: 12, gap: 4, w: 200 },
      label({ text: title, weight: "bold" }),
      label({ text: detail, size: 12, color: "$muted" }),
    );
  return vstack({ padding: 16, gap: 12 },
    card("Lisbon trip", "Dec 4 – 6"),
    card("Design review", "Tue 3:00 PM"),
    label({ text: opened, color: "$muted" }));
};
```

| prop | type | what it does |
| --- | --- | --- |
| `onClick` (required) | `() => void` | It was clicked, or pressed with Enter or Space while it had the focus. |
| `label` (required) | `Prop<string>` | Its name, said for it as a button's label is (`"Wednesday, December 2, 3 events"`): what its children show may not say what pressing it does. |
| `row` | `boolean` | Its children in a row, not a column. |
| `gap` | `Prop<Length>` | Room between children: pixels, or a string such as `"0.5rem"`. |
| `padding` | `Prop<Length \| Length[]>` | One length, `[vertical, horizontal]`, or `[top, right, bottom, left]`, each pixels or a string such as `"0.5rem"`. |
| `align` | `Prop<"start" \| "center" \| "end" \| "stretch">` | Where children sit across the stack (left to right in a column): `stretch` fills it. |
| `justify` | `Prop<"start" \| "center" \| "end" \| "between" \| "around">` | Where children sit along the stack when they don't fill it: `between` spreads them out to the ends. |
| `wrap` | `Prop<boolean>` | Put children that don't fit on further lines, as CSS `flex-wrap: wrap` does (`hstack`, `vstack` and `toolbar`). The lines go where `align` puts children, so a stack that fits on one line looks the same either way. |

### grid

Children in equal columns, filling row by row.

![grid](widgets/grid.png)

```ts
import { grid, label, rect, vstack } from "moxonkit";

const COLOURS = ["#ef4444", "#f59e0b", "#10b981", "#3b82f6", "#8b5cf6", "#ec4899"];

export default () =>
  grid({ columns: 3, padding: 16, gap: 10 },
    ...COLOURS.map((c) => vstack({ gap: 4, align: "center" }, rect({ w: 64, h: 40, color: c, radius: 6 }), label({ text: c, size: 12, color: "$muted" }))));
```

| prop | type | what it does |
| --- | --- | --- |
| `gap` | `Prop<Length>` | Room between children: pixels, or a string such as `"0.5rem"`. |
| `padding` | `Prop<Length \| Length[]>` | One length, `[vertical, horizontal]`, or `[top, right, bottom, left]`, each pixels or a string such as `"0.5rem"`. |
| `align` | `Prop<"start" \| "center" \| "end" \| "stretch">` | Where children sit across the stack (left to right in a column): `stretch` fills it. |
| `justify` | `Prop<"start" \| "center" \| "end" \| "between" \| "around">` | Where children sit along the stack when they don't fill it: `between` spreads them out to the ends. |
| `wrap` | `Prop<boolean>` | Put children that don't fit on further lines, as CSS `flex-wrap: wrap` does (`hstack`, `vstack` and `toolbar`). The lines go where `align` puts children, so a stack that fits on one line looks the same either way. |
| `onClick` | `() => void` | The pointer clicked it (a row of text that opens something). With `focusable: true` too it's one control, as a button is: a Tab stop with a focus ring that Enter and Space press (see `pressable`). Without, it takes no keyboard focus, so offer the same action another way. |
| `columns` (required) | `Prop<number>` | How many columns. |

### toolbar

A row of controls on a bar, for the top of a window.

![toolbar](widgets/toolbar.png)

```ts
import { button, hstack, label, textField, toolbar, vstack } from "moxonkit";

export default () =>
  vstack({},
    toolbar({ padding: 8, gap: 8 },
      button({ icon: "plus" }),
      textField({ search: true, placeholder: "Search", grow: 1 }),
      button({ icon: "settings" })),
    hstack({ padding: 16 }, label({ text: "The rest of the window", color: "$muted" })));
```

| prop | type | what it does |
| --- | --- | --- |
| `gap` | `Prop<Length>` | Room between children: pixels, or a string such as `"0.5rem"`. |
| `padding` | `Prop<Length \| Length[]>` | One length, `[vertical, horizontal]`, or `[top, right, bottom, left]`, each pixels or a string such as `"0.5rem"`. |
| `align` | `Prop<"start" \| "center" \| "end" \| "stretch">` | Where children sit across the stack (left to right in a column): `stretch` fills it. |
| `justify` | `Prop<"start" \| "center" \| "end" \| "between" \| "around">` | Where children sit along the stack when they don't fill it: `between` spreads them out to the ends. |
| `wrap` | `Prop<boolean>` | Put children that don't fit on further lines, as CSS `flex-wrap: wrap` does (`hstack`, `vstack` and `toolbar`). The lines go where `align` puts children, so a stack that fits on one line looks the same either way. |
| `onClick` | `() => void` | The pointer clicked it (a row of text that opens something). With `focusable: true` too it's one control, as a button is: a Tab stop with a focus ring that Enter and Space press (see `pressable`). Without, it takes no keyboard focus, so offer the same action another way. |

### split

Two panes with a divider the user can drag.

![split](widgets/split.png)

```ts
import { label, split, vstack } from "moxonkit";

export default () =>
  split({ ratio: 0.35, h: 140, onChange: (r) => console.log("ratio", r) },
    vstack({ padding: 12, gap: 6, class: "sidebar" }, label({ text: "Library", weight: "bold" }), label({ text: "To read" }), label({ text: "Read" })),
    vstack({ padding: 12 }, label({ text: "Pick a list on the left." })));
```

| prop | type | what it does |
| --- | --- | --- |
| `toString` (required) | `() => string` | Returns a string representation of a string. |
| `charAt` (required) | `(pos: number) => string` | Returns the character at the specified index. |
| `charCodeAt` (required) | `(index: number) => number` | Returns the Unicode value of the character at the specified location. |
| `concat` (required) | `(...strings: string[]) => string` | Returns a string that contains the concatenation of two or more strings. |
| `indexOf` (required) | `(searchString: string, position?: number \| undefined) => number` | Returns the position of the first occurrence of a substring. |
| `lastIndexOf` (required) | `(searchString: string, position?: number \| undefined) => number` | Returns the last occurrence of a substring in the string. |
| `localeCompare` (required) | `{ (that: string): number; (that: string, locales?: string \| string[] \| undefined, options?: CollatorOptions \| undefined): number; (that: string, locales?: LocalesArgument, options?: CollatorOptions \| undefined): number; }` | Determines whether two strings are equivalent in the current locale. Determines whether two strings are equivalent in the current or specified locale. |
| `match` (required) | `{ (regexp: string \| RegExp): RegExpMatchArray \| null; (matcher: { [Symbol.match](string: string): RegExpMatchArray \| null; }): RegExpMatchArray \| null; }` | Matches a string with a regular expression, and returns an array containing the results of that search. Matches a string or an object that supports being matched against, and returns an array containing the results of that search, or null if no matches are found. |
| `replace` (required) | `{ (searchValue: string \| RegExp, replaceValue: string): string; (searchValue: string \| RegExp, replacer: (substring: string, ...args: any[]) => string): string; (searchValue: { ...; }, replaceValue: string): string; (searchValue: { ...; }, replacer: (substring: string, ...args: any[]) => string): string; }` | Replaces text in a string, using a regular expression or search string. Passes a string and {@linkcode replaceValue} to the `[Symbol.replace]` method on {@linkcode searchValue}. This method is expected to implement its own replacement algorithm. Replaces text in a string, using an object that supports replacement within a string. |
| `search` (required) | `{ (regexp: string \| RegExp): number; (searcher: { [Symbol.search](string: string): number; }): number; }` | Finds the first substring match in a regular expression search. |
| `slice` (required) | `(start?: number \| undefined, end?: number \| undefined) => string` | Returns a section of a string. |
| `split` (required) | `{ (separator: string \| RegExp, limit?: number \| undefined): string[]; (splitter: { [Symbol.split](string: string, limit?: number \| undefined): string[]; }, limit?: number \| undefined): string[]; }` | Split a string into substrings using the specified separator and return them as an array. |
| `substring` (required) | `(start: number, end?: number \| undefined) => string` | Returns the substring at the specified location within a String object. |
| `toLowerCase` (required) | `() => string` | Converts all the alphabetic characters in a string to lowercase. |
| `toLocaleLowerCase` (required) | `{ (locales?: string \| string[] \| undefined): string; (locales?: LocalesArgument): string; }` | Converts all alphabetic characters to lowercase, taking into account the host environment's current locale. |
| `toUpperCase` (required) | `() => string` | Converts all the alphabetic characters in a string to uppercase. |
| `toLocaleUpperCase` (required) | `{ (locales?: string \| string[] \| undefined): string; (locales?: LocalesArgument): string; }` | Returns a string where all alphabetic characters have been converted to uppercase, taking into account the host environment's current locale. |
| `trim` (required) | `() => string` | Removes the leading and trailing white space and line terminator characters from a string. |
| `length` (required) | `number` | Returns the length of a String object. |
| `substr` (required) | `(from: number, length?: number \| undefined) => string` | Gets a substring beginning at the specified location and having the specified length. |
| `valueOf` (required) | `() => string` | Returns the primitive value of the specified object. |
| `codePointAt` (required) | `(pos: number) => number \| undefined` | Returns a nonnegative integer Number less than 1114112 (0x110000) that is the code point value of the UTF-16 encoded code point starting at the string element at position pos in the String resulting from converting this object to a String. If there is no element at that position, the result is undefined. If a valid UTF-16 surrogate pair does not begin at pos, the result is the code unit at pos. |
| `includes` (required) | `(searchString: string, position?: number \| undefined) => boolean` | Returns true if searchString appears as a substring of the result of converting this object to a String, at one or more positions that are greater than or equal to position; otherwise, returns false. |
| `endsWith` (required) | `(searchString: string, endPosition?: number \| undefined) => boolean` | Returns true if the sequence of elements of searchString converted to a String is the same as the corresponding elements of this object (converted to a String) starting at endPosition – length(this). Otherwise returns false. |
| `normalize` (required) | `{ (form: "NFC" \| "NFD" \| "NFKC" \| "NFKD"): string; (form?: string \| undefined): string; }` | Returns the String value result of normalizing the string into the normalization form named by form as specified in Unicode Standard Annex #15, Unicode Normalization Forms. |
| `repeat` (required) | `(count: number) => string` | Returns a String value that is made from count copies appended together. If count is 0, the empty string is returned. |
| `startsWith` (required) | `(searchString: string, position?: number \| undefined) => boolean` | Returns true if the sequence of elements of searchString converted to a String is the same as the corresponding elements of this object (converted to a String) starting at position. Otherwise returns false. |
| `anchor` (required) | `(name: string) => string` | Returns an `<a>` HTML anchor element and sets the name attribute to the text value |
| `big` (required) | `() => string` | Returns a `<big>` HTML element |
| `blink` (required) | `() => string` | Returns a `<blink>` HTML element |
| `bold` (required) | `() => string` | Returns a `<b>` HTML element |
| `fixed` (required) | `() => string` | Returns a `<tt>` HTML element |
| `fontcolor` (required) | `(color: string) => string` | Returns a `<font>` HTML element and sets the color attribute value |
| `fontsize` (required) | `{ (size: number): string; (size: string): string; }` | Returns a `<font>` HTML element and sets the size attribute value |
| `italics` (required) | `() => string` | Returns an `<i>` HTML element |
| `link` (required) | `(url: string) => string` | Returns an `<a>` HTML element and sets the href attribute value |
| `small` (required) | `() => string` | Returns a `<small>` HTML element |
| `strike` (required) | `() => string` | Returns a `<strike>` HTML element |
| `sub` (required) | `() => string` | Returns a `<sub>` HTML element |
| `sup` (required) | `() => string` | Returns a `<sup>` HTML element |
| `padStart` (required) | `(maxLength: number, fillString?: string \| undefined) => string` | Pads the current string with a given string (possibly repeated) so that the resulting string reaches a given length. The padding is applied from the start (left) of the current string. |
| `padEnd` (required) | `(maxLength: number, fillString?: string \| undefined) => string` | Pads the current string with a given string (possibly repeated) so that the resulting string reaches a given length. The padding is applied from the end (right) of the current string. |
| `trimEnd` (required) | `() => string` | Removes the trailing white space and line terminator characters from a string. |
| `trimStart` (required) | `() => string` | Removes the leading white space and line terminator characters from a string. |
| `trimLeft` (required) | `() => string` | Removes the leading white space and line terminator characters from a string. |
| `trimRight` (required) | `() => string` | Removes the trailing white space and line terminator characters from a string. |
| `matchAll` (required) | `(regexp: RegExp) => RegExpStringIterator<RegExpExecArray>` | Matches a string with a regular expression, and returns an iterable of matches containing the results of that search. |
| `replaceAll` (required) | `{ (searchValue: string \| RegExp, replaceValue: string): string; (searchValue: string \| RegExp, replacer: (substring: string, ...args: any[]) => string): string; }` | Replace all instances of a substring in a string, using a regular expression or search string. |
| `at` (required) | `(index: number) => string \| undefined` | Returns a new String consisting of the single UTF-16 code unit located at the specified index. |
| `__@iterator@58` (required) | `() => StringIterator<string>` | Iterator |

### scroll

A column that scrolls when its content is taller than its box.

![scroll](widgets/scroll.png)

```ts
import { label, scroll } from "moxonkit";

export default () =>
  scroll({ padding: 12, gap: 6, h: 120 },
    ...Array.from({ length: 20 }, (_, i) => label({ text: `Chapter ${i + 1}` })));
```

| prop | type | what it does |
| --- | --- | --- |
| `control` | `ScrollControl` | Scrolls it from the app: see {@link scrollControl}. |
| `place` | `Prop<string>` | A name for what it shows now, for a view that shows one thing after another (a browser's pages). When it changes, the view remembers how far the old one was scrolled, and goes to where the new one was left, or to its top if it hasn't shown it. Change it together with the content, from the same signal, so the place isn't cut to the old content's length. |
| `onNearTop` | `() => void` | Less than a view's height is left above what shows: the time to add what comes before it (a conversation's older messages), after `control`'s `holdPlace`. Called as the view gets there, and again while it's still there each time its content's length changes, so do nothing when there's no more to add, or it's on its way. It isn't called while everything fits the view, so start with enough to fill it. |
| `gap` | `Prop<Length>` | Room between children: pixels, or a string such as `"0.5rem"`. |
| `padding` | `Prop<Length \| Length[]>` | One length, `[vertical, horizontal]`, or `[top, right, bottom, left]`, each pixels or a string such as `"0.5rem"`. |
| `align` | `Prop<"start" \| "center" \| "end" \| "stretch">` | Where children sit across the stack (left to right in a column): `stretch` fills it. |
| `justify` | `Prop<"start" \| "center" \| "end" \| "between" \| "around">` | Where children sit along the stack when they don't fill it: `between` spreads them out to the ends. |
| `wrap` | `Prop<boolean>` | Put children that don't fit on further lines, as CSS `flex-wrap: wrap` does (`hstack`, `vstack` and `toolbar`). The lines go where `align` puts children, so a stack that fits on one line looks the same either way. |
| `onClick` | `() => void` | The pointer clicked it (a row of text that opens something). With `focusable: true` too it's one control, as a button is: a Tab stop with a focus ring that Enter and Space press (see `pressable`). Without, it takes no keyboard focus, so offer the same action another way. |

### details

A section that opens and closes under its summary; those with the same `name` open one at a time.

![details](widgets/details.png)

```ts
import { details, label, vstack } from "moxonkit";

export default () =>
  vstack({ padding: 16, gap: 8 },
    details({ summary: "Ingredients", name: "recipe", open: true, padding: [4, 0, 4, 22], gap: 4 },
      label({ text: "Flour, butter, two eggs" }),
      label({ text: "A pinch of salt", color: "$muted" })),
    details({ summary: "Method", name: "recipe", padding: [4, 0, 4, 22] },
      label({ text: "Rub the butter into the flour." })));
```

| prop | type | what it does |
| --- | --- | --- |
| `summary` (required) | `Prop<string> \| UiNode` | What's always shown, beside the chevron: text, or a node of your own. |
| `open` | `Prop<boolean>` | Whether the body shows (closed unless given). The user's clicks change it too; a signal that changes sets it again. |
| `name` | `Prop<string \| undefined>` | Those of a window with the same name have at most one open: opening one closes the others, and of several already open the first stays. It may follow a signal; undefined for no group. |
| `onToggle` | `(open: boolean) => void` | It was opened or closed, by the user or by another of its name opening. |
| `gap` | `Prop<Length>` | Room between the body's nodes, as a stack's `gap`. |
| `padding` | `Prop<Length \| Length[]>` | Room round the body, as a stack's `padding`. |

### group

Children placed by their own x and y, later ones on top, which can be turned and scaled together.

![group](widgets/group.png)

```ts
import { group, label, rect } from "moxonkit";

export default () =>
  group({ w: 300, h: 140 },
    rect({ x: 20, y: 20, w: 120, h: 80, color: "#93c5fd", radius: 8 }),
    rect({ x: 70, y: 45, w: 120, h: 80, color: "#fca5a5", radius: 8 }),
    group({ x: 200, y: 30, w: 80, h: 80, rotate: 20 },
      rect({ w: 80, h: 80, color: "$accent", radius: 8 }),
      label({ x: 0, y: 30, w: 80, h: 20, text: "Turned", align: "center", color: "#ffffff" })));
```

| prop | type | what it does |
| --- | --- | --- |
| `clip` | `Prop<boolean>` | Clip the children to the group's box. |
| `rotate` | `Prop<number>` | Turn the group and everything in it, in degrees clockwise, about its `origin_x`, `origin_y`. Layout doesn't see transforms: the group takes the room it would upright, as with CSS transforms. Text in a transformed group is drawn from its glyphs' outlines, so it stays sharp at any angle or scale. |
| `scale` | `Prop<number>` | Scale the group and everything in it, both ways; `scale_x` and `scale_y` on top of it. |
| `scale_x` | `Prop<number>` | Scale it across, on top of `scale`. |
| `scale_y` | `Prop<number>` | Scale it up and down, on top of `scale`. |
| `skew_x` | `Prop<number>` | Slant the group, in degrees: `skew_x` leans its verticals, `skew_y` its horizontals. |
| `skew_y` | `Prop<number>` | Slant its horizontals, in degrees. |
| `origin_x` | `Prop<number>` | The point it turns and scales about, as a fraction of its size: the middle (0.5) unless set. |
| `origin_y` | `Prop<number>` | The point it turns and scales about, down from its top, as a fraction of its height (0.5 unless set). |
| `opacity` | `Prop<number>` | Fade the group, 0 to 1, as one thing: what overlaps in it doesn't show through itself. A group with this or any effect below is drawn into a texture first, kept until something in it changes. |
| `clip_path` | `Prop<string \| null>` | Show the group only inside this shape: SVG path data, from the group's top left. |
| `clip_rule` | `Prop<"nonzero" \| "evenodd">` | What's inside a `clip_path` that crosses itself: `nonzero` unless set. |
| `mask` | `Prop<"none" \| "alpha" \| "luminance">` | Make the group's first child its mask, which isn't drawn: the rest show as much as it's opaque (`alpha`), or as it's light (`luminance`). |
| `blend` | `Prop<"normal" \| "multiply" \| "screen" \| "overlay" \| "darken" \| "lighten">` | Mix the group's colours with what's under it, as CSS's `mix-blend-mode`: with what's drawn before it in the nearest group with an effect, canvas or window. That's drawn into a texture too, so a canvas is cheaper to blend in than a whole window. |
| `keep_shape` | `Prop<boolean>` | With `object`: a corner's handle keeps its shape, unless the key that constrains a drag is held. |

### canvas

A pannable, zoomable area with coordinates of its own, for drawings and slides.

![canvas](widgets/canvas.png)

```ts
import { canvas, label, rect, signal } from "moxonkit";

export default () => {
  const [view, setView] = signal({ x: 0, y: 0, zoom: 1.5 });
  return canvas({ view, onView: setView, h: 160 },
    rect({ x: 20, y: 20, w: 100, h: 60, color: "#fde68a", radius: 6 }),
    label({ x: 30, y: 40, w: 80, h: 20, text: "Idea" }),
    rect({ x: 150, y: 50, w: 100, h: 60, color: "#a7f3d0", radius: 6 }),
    label({ x: 160, y: 70, w: 80, h: 20, text: "Plan" }));
};
```

| prop | type | what it does |
| --- | --- | --- |
| `edit` | `Prop<boolean \| CanvasEdit>` | Let the user edit what's on it: the children with an `object` name. A click selects one by its true shape (Shift adds to them), and a drag moves what's selected or, by its handles, scales or turns it. Shift constrains a drag and Alt drags a copy, unless the user's keymap has other keys for them. A double click on a path, or Enter, shows its points to drag. The keyboard does the same: Tab goes from one to the next, arrows move (Shift further), Alt and arrows resize, `[` and `]` turn, and Escape cancels a drag or lets go. The compositor does it all, so it keeps up with the pointer, and `onEdit` hears each finished change once. |
| `selected` | `Prop<readonly string[]>` | The names of the objects selected. The user changes them without asking, and `onObjects` hears. |
| `points` | `Prop<string \| null>` | The name of the object whose path's points are shown to edit, if any; `onPoints` hears the user change it. |
| `onObjects` | `(selected: string[]) => void` | The user selected other objects: these. |
| `onEdit` | `(e: CanvasEditEvent) => void` | The user changed objects. Set these props on them, in the order heard: until the app does, what's shown is only the compositor's, and goes back. Each `end` is one step to undo. |
| `onPlaces` | `(places: Readonly<Record<string, PlaceOn>>) => void` | On a {@link richText}'s pages: where each object selected could be pinned, by name. |
| `onTyping` | `(name: string \| null) => void` | The words of object `name`, a {@link richText} in it, were opened to type in, or closed (null). They're still open while a toolbar is used. |
| `onPoints` | `(name: string \| null) => void` | The user opened object `name`'s path to edit its points, or closed it (null). |
| `view` | `Prop<CanvasView>` | Where it looks. Setting it moves the view there; the pointer moves it on from there without asking, and `onView` hears where to. |
| `zoom_min` | `Prop<number>` | How far it zooms out and in: 0.1 and 32 unless set. |
| `zoom_max` | `Prop<number>` | How far it zooms in (32 unless set). |
| `bounds` | `Prop<readonly [number, number]>` | How large what's on it is, `[w, h]` from its origin: it scrolls as far as the edges of that and no further. |
| `link_x` | `Prop<string>` | Canvases in a window with the same `link_x` scroll sideways as one, whichever the pointer's over: a spreadsheet's column letters over its cells. Each hears its own `onView`. A `view` the app sets moves only the canvas it's set on. |
| `link_y` | `Prop<string>` | As `link_x`, up and down: row numbers beside cells. |
| `pan` | `Prop<boolean>` | The hand tool: a drag anywhere on it moves the view, and nothing on it hears the press, or is selected by it with `edit`. Turned off mid-drag, the drag ends. For a key that pans while it's held, turn it on and off from an action's `hold`. |
| `page` | `Prop<readonly [number, number] \| null>` | A page `[w, h]` in document units, shown scaled to fit and centred (a slide), clipped to it. A canvas with a page doesn't pan or zoom; `null` takes the page away. |
| `onView` | `(view: CanvasView) => void` | The view moved: scrolled, pinched or Ctrl+scrolled. |
| `control` | `Pick<CanvasControl, "focus">` | Focuses and scrolls it from code: a {@link canvasControl}. |

### dialog

A panel over its window, which takes all the window's input while it shows.

![dialog](widgets/dialog.png)

```ts
import { button, dialog, hstack, label, signal, vstack } from "moxonkit";

export default () => {
  const [asking, setAsking] = signal(true);
  return vstack({ padding: 16, grow: 1 },
    button({ label: "Delete…", onClick: () => setAsking(true) }),
    dialog({ hidden: () => !asking(), padding: 16, gap: 12, onCancel: () => setAsking(false) },
      label({ text: "Delete this book?", weight: "bold" }),
      label({ text: "You can undo this from the Edit menu.", color: "$muted" }),
      hstack({ gap: 8, justify: "end" },
        button({ label: "Cancel", onClick: () => setAsking(false) }),
        button({ label: "Delete", class: "primary", onClick: () => setAsking(false) }))));
};
```

| prop | type | what it does |
| --- | --- | --- |
| `onCancel` | `() => void` | Escape was pressed. |
| `actions` | `Prop<readonly AppAction[]>` | What can be asked for while it's open, as `openWindow`'s `actions`: the window's own wait until it closes. |
| `gap` | `Prop<Length>` | Room between children: pixels, or a string such as `"0.5rem"`. |
| `padding` | `Prop<Length \| Length[]>` | One length, `[vertical, horizontal]`, or `[top, right, bottom, left]`, each pixels or a string such as `"0.5rem"`. |
| `align` | `Prop<"start" \| "center" \| "end" \| "stretch">` | Where children sit across the stack (left to right in a column): `stretch` fills it. |
| `justify` | `Prop<"start" \| "center" \| "end" \| "between" \| "around">` | Where children sit along the stack when they don't fill it: `between` spreads them out to the ends. |
| `wrap` | `Prop<boolean>` | Put children that don't fit on further lines, as CSS `flex-wrap: wrap` does (`hstack`, `vstack` and `toolbar`). The lines go where `align` puts children, so a stack that fits on one line looks the same either way. |
| `onClick` | `() => void` | The pointer clicked it (a row of text that opens something). With `focusable: true` too it's one control, as a button is: a Tab stop with a focus ring that Enter and Space press (see `pressable`). Without, it takes no keyboard focus, so offer the same action another way. |

## Lists

### each

A column with a row for each item, made by `render` and kept by `key`: an item whose key stays keeps its row (its signal follows the item), new keys get new rows, and rows of gone keys are destroyed.

No picture: It makes a column of whatever `render` makes; see [ui.md](ui.md#lists).

No props of its own.

### virtualList

A long list that makes nodes only for the rows on screen, with selection by mouse and keyboard.

![virtualList](widgets/virtualList.png)

```ts
import { hstack, label, signal, virtualList } from "moxonkit";

const BOOKS = ["Middlemarch", "Dune", "Beloved", "Ulysses", "Emma", "Persuasion", "Rebecca", "Possession"];

export default () => {
  const [selected, setSelected] = signal<readonly number[]>([1]);
  return virtualList(
    { count: BOOKS.length, rowHeight: 28, selectable: "single", selected, onSelectionChange: setSelected, h: 150 },
    (row) => hstack({ padding: [0, 12], align: "center" }, label({ text: BOOKS[row] ?? "" })),
  );
};
```

| prop | type | what it does |
| --- | --- | --- |
| `count` (required) | `Prop<number>` | How many rows there are. |
| `rowHeight` (required) | `Prop<number>` | Every row's height. Changing it keeps the list scrolled by the same pixels; scroll to a row with `control` to stay on it. |
| `onVisibleRows` | `(first: number, last: number, atEnd: boolean) => void` | The rows on screen changed: the first and last, partly shown or not, and whether the list is scrolled to its end (so the last row is the one read, though the one before it starts higher up). |
| `contentWidth` | `Prop<number>` | How wide the rows are, when wider than the list: it scrolls sideways then too (the wheel, Left and Right, a thumb along the bottom), as a table does when its columns don't fit. |
| `scrollKeys` | `boolean` | For a list without a selection, such as a document's pages: clicking it gives it the keyboard, and the arrows, Page Up and Down, Space, Home and End scroll it. |
| `control` | `ListControl` | Scrolls the list and focuses it from code (see `listControl`). |
| `selectable` | `"single" \| "multiple"` | Lets the user select rows: one, or several (Shift-click for a range, Command-click to add or take away one, Shift-arrows, Command-A). The compositor draws the selection and moves it with clicks and the keyboard; the app hears each change in `onSelectionChange`. |
| `selected` | `Prop<readonly number[]>` | The rows selected, by index. Setting it replaces the user's selection, and scrolls the list just enough to show its first row (unless `control` scrolls it to a row at the same time). |
| `onSelectionChange` | `(rows: number[]) => void` | The selected rows changed, by click or key: every selected index, in order. |
| `onActivate` | `(row: number) => void` | A row was double-clicked, or Enter pressed on it (a song to play). |
| `tree` | `Prop<boolean>` | Makes it a tree's list: Left and Right on the row the keyboard is on call `onExpand` instead of scrolling sideways (`treeTable` is built on it). |
| `onExpand` | `(row: number, open: boolean) => void` | Left (`open` false) or Right (`open` true) was pressed on row `row` of a `tree` list. |
| `striped` | `Prop<boolean>` | Every other row shaded, as a table's are. |
| `overscan` | `number` | Rows to keep beyond the visible ones, so scrolling doesn't show gaps. |
| `onReorder` | `(from: number, to: number) => void` | Makes the rows draggable to new places. The compositor runs the drag (a line shows where the row would go, the list scrolls near its edges, Escape cancels) and calls this once, when a row is dropped somewhere new: the row at `from` belongs at index `to`, as removing it and inserting it at `to` would put it. The list doesn't move rows itself; change what `count` and the rows show. Dragging needs a pointer, so offer the same moves another way too (Move up and Move down in a row's menu). |
| `reorderable` | `Prop<boolean>` | With `onReorder`: whether rows can be dragged now (yes by default). A sorted playlist turns it off, since its rows aren't in their own order. |
| `dragOut` | `Prop<boolean>` | Lets the selection be dragged onto another list in the window that takes drops (`onDrop`). Pressing inside a selection of several rows keeps it, so all of it can be dragged; letting go without dragging selects just the row pressed. The other list hears which list it came from, and reads what was dragged from that list's selection. |
| `dropRows` | `Prop<boolean \| readonly number[]>` | Which rows take drops from a `dragOut` list: all (`true`, the default with `onDrop`), or these. |
| `onDrop` | `(row: number, source: number) => void` | Rows were dropped on row `row`, dragged from the list whose node id is `source` (compare it with the `id` of the list's node). |

### table

A virtual list with column headers the user can resize and click to sort.

![table](widgets/table.png)

```ts
import { hstack, label, nextSort, signal, table, type Sort } from "moxonkit";

const BOOKS = [
  { title: "Middlemarch", author: "George Eliot", year: 1871 },
  { title: "Dune", author: "Frank Herbert", year: 1965 },
  { title: "Beloved", author: "Toni Morrison", year: 1987 },
  { title: "Emma", author: "Jane Austen", year: 1815 },
];

export default () => {
  const [sort, setSort] = signal<Sort | undefined>({ key: "year", dir: "asc" });
  const rows = () => [...BOOKS].sort((a, b) => (a.year - b.year) * (sort()?.dir === "desc" ? -1 : 1));
  return table(
    {
      columns: [
        { key: "title", title: "Title", width: 140, grow: 1 },
        { key: "author", title: "Author", width: 140 },
        { key: "year", title: "Year", width: 60, align: "right", sortable: true },
      ],
      sort,
      onSort: (key) => setSort(nextSort(sort(), key)),
      count: BOOKS.length,
      rowHeight: 26,
      striped: true,
      h: 140,
    },
    (i) => hstack({},
      label({ text: () => rows()[i]?.title ?? "", truncate: true }),
      label({ text: () => rows()[i]?.author ?? "", truncate: true }),
      label({ text: () => String(rows()[i]?.year ?? ""), align: "right" })),
  );
};
```

| prop | type | what it does |
| --- | --- | --- |
| `columns` (required) | `Prop<readonly Column[]>` | The columns, left to right: each row's children go into them in order. |
| `sort` | `Prop<Sort \| undefined>` | Which column it's sorted by, and which way: shown as an arrow in its title. |
| `onSort` | `(key: string) => void` | A sortable column's title was clicked: the app sorts its rows (`nextSort` helps). |
| `onColumnsChange` | `(widths: Record<string, number>) => void` | The user finished dragging a column's edge: every column's width, by key. |
| `count` (required) | `Prop<number>` | How many rows there are. |
| `rowHeight` (required) | `Prop<number>` | Every row's height. Changing it keeps the list scrolled by the same pixels; scroll to a row with `control` to stay on it. |
| `onVisibleRows` | `(first: number, last: number, atEnd: boolean) => void` | The rows on screen changed: the first and last, partly shown or not, and whether the list is scrolled to its end (so the last row is the one read, though the one before it starts higher up). |
| `contentWidth` | `Prop<number>` | How wide the rows are, when wider than the list: it scrolls sideways then too (the wheel, Left and Right, a thumb along the bottom), as a table does when its columns don't fit. |
| `scrollKeys` | `boolean` | For a list without a selection, such as a document's pages: clicking it gives it the keyboard, and the arrows, Page Up and Down, Space, Home and End scroll it. |
| `control` | `ListControl` | Scrolls the list and focuses it from code (see `listControl`). |
| `selectable` | `"single" \| "multiple"` | Lets the user select rows: one, or several (Shift-click for a range, Command-click to add or take away one, Shift-arrows, Command-A). The compositor draws the selection and moves it with clicks and the keyboard; the app hears each change in `onSelectionChange`. |
| `selected` | `Prop<readonly number[]>` | The rows selected, by index. Setting it replaces the user's selection, and scrolls the list just enough to show its first row (unless `control` scrolls it to a row at the same time). |
| `onSelectionChange` | `(rows: number[]) => void` | The selected rows changed, by click or key: every selected index, in order. |
| `onActivate` | `(row: number) => void` | A row was double-clicked, or Enter pressed on it (a song to play). |
| `tree` | `Prop<boolean>` | Makes it a tree's list: Left and Right on the row the keyboard is on call `onExpand` instead of scrolling sideways (`treeTable` is built on it). |
| `onExpand` | `(row: number, open: boolean) => void` | Left (`open` false) or Right (`open` true) was pressed on row `row` of a `tree` list. |
| `striped` | `Prop<boolean>` | Every other row shaded, as a table's are. |
| `overscan` | `number` | Rows to keep beyond the visible ones, so scrolling doesn't show gaps. |
| `onReorder` | `(from: number, to: number) => void` | Makes the rows draggable to new places. The compositor runs the drag (a line shows where the row would go, the list scrolls near its edges, Escape cancels) and calls this once, when a row is dropped somewhere new: the row at `from` belongs at index `to`, as removing it and inserting it at `to` would put it. The list doesn't move rows itself; change what `count` and the rows show. Dragging needs a pointer, so offer the same moves another way too (Move up and Move down in a row's menu). |
| `reorderable` | `Prop<boolean>` | With `onReorder`: whether rows can be dragged now (yes by default). A sorted playlist turns it off, since its rows aren't in their own order. |
| `dragOut` | `Prop<boolean>` | Lets the selection be dragged onto another list in the window that takes drops (`onDrop`). Pressing inside a selection of several rows keeps it, so all of it can be dragged; letting go without dragging selects just the row pressed. The other list hears which list it came from, and reads what was dragged from that list's selection. |
| `dropRows` | `Prop<boolean \| readonly number[]>` | Which rows take drops from a `dragOut` list: all (`true`, the default with `onDrop`), or these. |
| `onDrop` | `(row: number, source: number) => void` | Rows were dropped on row `row`, dragged from the list whose node id is `source` (compare it with the `id` of the list's node). |

### treeTable

A table whose rows open and close.

No picture: It needs a tree model (`treeModel`, `loadChildren`); Files and the Inspector use it.

| prop | type | what it does |
| --- | --- | --- |
| `tree` (required) | `TreeModel<T>` | The rows: a model from `treeModel`, which opens and closes them and loads their children. |
| `columns` (required) | `Prop<readonly Column[]>` | The first column holds the tree: its rows are indented, with their open-and-close button. |
| `selected` | `Prop<string \| undefined>` | The selected row's key, if the app chooses it (the user's choice otherwise). |
| `onSelect` | `(key: string \| undefined, item: T \| undefined) => void` | The user chose a row (or the tree closed over it, choosing its parent). |
| `onActivate` | `(item: T) => void` | Enter or a double-click on a row that can't open (one that can opens or closes). |
| `sort` | `Prop<Sort \| undefined>` | Which column it's sorted by, and which way: shown as an arrow in its title. |
| `onSort` | `(key: string) => void` | A sortable column's title was clicked: the app sorts its rows (`nextSort` helps). |
| `onColumnsChange` | `(widths: Record<string, number>) => void` | The user finished dragging a column's edge: every column's width, by key. |
| `rowHeight` (required) | `Prop<number>` | Every row's height. Changing it keeps the list scrolled by the same pixels; scroll to a row with `control` to stay on it. |
| `onVisibleRows` | `(first: number, last: number, atEnd: boolean) => void` | The rows on screen changed: the first and last, partly shown or not, and whether the list is scrolled to its end (so the last row is the one read, though the one before it starts higher up). |
| `contentWidth` | `Prop<number>` | How wide the rows are, when wider than the list: it scrolls sideways then too (the wheel, Left and Right, a thumb along the bottom), as a table does when its columns don't fit. |
| `scrollKeys` | `boolean` | For a list without a selection, such as a document's pages: clicking it gives it the keyboard, and the arrows, Page Up and Down, Space, Home and End scroll it. |
| `control` | `ListControl` | Scrolls the list and focuses it from code (see `listControl`). |
| `striped` | `Prop<boolean>` | Every other row shaded, as a table's are. |
| `overscan` | `number` | Rows to keep beyond the visible ones, so scrolling doesn't show gaps. |
| `onReorder` | `(from: number, to: number) => void` | Makes the rows draggable to new places. The compositor runs the drag (a line shows where the row would go, the list scrolls near its edges, Escape cancels) and calls this once, when a row is dropped somewhere new: the row at `from` belongs at index `to`, as removing it and inserting it at `to` would put it. The list doesn't move rows itself; change what `count` and the rows show. Dragging needs a pointer, so offer the same moves another way too (Move up and Move down in a row's menu). |
| `reorderable` | `Prop<boolean>` | With `onReorder`: whether rows can be dragged now (yes by default). A sorted playlist turns it off, since its rows aren't in their own order. |
| `dragOut` | `Prop<boolean>` | Lets the selection be dragged onto another list in the window that takes drops (`onDrop`). Pressing inside a selection of several rows keeps it, so all of it can be dragged; letting go without dragging selects just the row pressed. The other list hears which list it came from, and reads what was dragged from that list's selection. |
| `dropRows` | `Prop<boolean \| readonly number[]>` | Which rows take drops from a `dragOut` list: all (`true`, the default with `onDrop`), or these. |
| `onDrop` | `(row: number, source: number) => void` | Rows were dropped on row `row`, dragged from the list whose node id is `source` (compare it with the `id` of the list's node). |

### listStatus

What a list shows in place of rows: "Loading…", then why it's empty.

![listStatus](widgets/listStatus.png)

```ts
import { listStatus, vstack } from "moxonkit";

export default () =>
  vstack({ padding: 4 },
    listStatus({ padding: 12, loading: true }),
    listStatus({ padding: 12, loading: false, empty: "No books yet. Add one above." }));
```

| prop | type | what it does |
| --- | --- | --- |
| `loading` (required) | `Prop<boolean>` | The list's rows are on their way, such as a live query's first result (`db.live(...).loading`): it says "Loading…". |
| `empty` | `Prop<string>` | Once loaded, why the list has no rows ("No mail yet."), or "" while it has some. |
| `gap` | `Prop<Length>` | Room between children: pixels, or a string such as `"0.5rem"`. |
| `padding` | `Prop<Length \| Length[]>` | One length, `[vertical, horizontal]`, or `[top, right, bottom, left]`, each pixels or a string such as `"0.5rem"`. |
| `align` | `Prop<"start" \| "center" \| "end" \| "stretch">` | Where children sit across the stack (left to right in a column): `stretch` fills it. |
| `justify` | `Prop<"start" \| "center" \| "end" \| "between" \| "around">` | Where children sit along the stack when they don't fill it: `between` spreads them out to the ends. |
| `wrap` | `Prop<boolean>` | Put children that don't fit on further lines, as CSS `flex-wrap: wrap` does (`hstack`, `vstack` and `toolbar`). The lines go where `align` puts children, so a stack that fits on one line looks the same either way. |
| `onClick` | `() => void` | The pointer clicked it (a row of text that opens something). With `focusable: true` too it's one control, as a button is: a Tab stop with a focus ring that Enter and Space press (see `pressable`). Without, it takes no keyboard focus, so offer the same action another way. |

## Ready-made dialogs

### datePicker

A ready-made dialog for choosing a day. Put its node last in the window.

![datePicker](widgets/datePicker.png)

```ts
import { button, datePicker, signal, vstack } from "moxonkit";

export default () => {
  const [day, setDay] = signal("2026-12-10");
  const picker = datePicker({ title: "Due date", today: () => new Date(2026, 11, 10) });
  picker.open(day(), setDay);
  return vstack({ padding: 16, grow: 1 },
    button({ icon: "calendar", label: () => day(), onClick: () => picker.open(day(), setDay) }),
    picker.node);
};
```

| prop | type | what it does |
| --- | --- | --- |
| `title` | `string` | The dialog's title (default "Choose a date"). |
| `allowNoYear` | `boolean` | Offer "No year", for a day of any year (a birthday). |
| `clearable` | `boolean` | Offer Clear, which chooses no date (""). |
| `today` | `() => Temporal.PlainDate` | What today is, for the Today button and its mark (default: the clock). |

### timePicker

A ready-made dialog for choosing a time of day. Put its node last in the window.

![timePicker](widgets/timePicker.png)

```ts
import { button, signal, timePicker, vstack } from "moxonkit";

export default () => {
  const [time, setTime] = signal("09:30");
  const picker = timePicker({ title: "Starts", step: 15 });
  picker.open(time(), setTime);
  return vstack({ padding: 16, grow: 1 },
    button({ icon: "clock", label: () => time(), onClick: () => picker.open(time(), setTime) }),
    picker.node);
};
```

| prop | type | what it does |
| --- | --- | --- |
| `title` | `string` | The dialog's title (default "Choose a time"). |
| `step` | `number` | The minutes the menu offers, in this step (default 5): 15 offers 00, 15, 30, 45. |
| `clearable` | `boolean` | Offer Clear, which chooses no time (""). |
| `twelveHour` | `boolean` | Use AM and PM (default: as the app's language does). |
| `now` | `() => ClockTime` | What now is, for a picker opened with no time (default: the clock, to the next step). |

### colorPicker

A ready-made dialog for choosing a colour. Put its node last in the window.

![colorPicker](widgets/colorPicker.png)

```ts
import { button, colorPicker, signal, vstack } from "moxonkit";

export default () => {
  const [colour, setColour] = signal("#3b82f6");
  const picker = colorPicker();
  picker.open(colour(), setColour);
  return vstack({ padding: 16, grow: 1 },
    button({ label: () => colour(), onClick: () => picker.open(colour(), setColour) }),
    picker.node);
};
```

| prop | type | what it does |
| --- | --- | --- |
| `format` | `"hex" \| "css"` | What `onChange` gets for a colour that isn't a named one: `#rrggbb` ("hex", unless given), or as CSS writes it in the model or palette it was picked in ("css": `oklch(66.5% 0.158 247)`), for a style sheet. |
| `palettes` | `() => readonly Palette[]` | The palettes to offer, in place of Open Color alone. |
| `swatches` | `readonly string[]` | Colours to offer as swatches under the sliders. |
| `title` | `string` | The dialog's title (default "Choose a colour"). |
| `named` | `{ title: string; colors: () => readonly NamedColor[] }` | Colours to choose by name, in a tab of their own with this title. |

## Content from services

### html

An HTML email or help page, laid out at the node's width and drawn by the compositor.

No picture: It shows a page app-host parsed, such as a help page (`helpPage`) or an email.

| prop | type | what it does |
| --- | --- | --- |
| `doc` (required) | `Prop<unknown>` | The page as a simple HTML tree, made from HTML by a sandboxed worker (the `simplehtml` crate's `Doc`, as JSON): an email's body or a help page. |
| `docFrom` | `Prop<{ service: string; id: string } \| null>` | A page whose tree a service holds for the compositor, in place of `doc` (which is then null): `weblite`'s `page` asked for with `held` gives the `id` as `htmlHeld`. The compositor takes the tree from the service, so a long page's megabyte of JSON doesn't pass through the app. The page shown stays until the new one has come. If the service doesn't hold it any more, `onError` hears, and the page is to be asked for again. |
| `onError` | `(error: { message: string }) => void` | The page of `docFrom` couldn't be had. |
| `images` | `Prop<Record<string, string>>` | The pictures the page names by `cid:` (an email's inline parts), by a relative path (a help page's) or by web URL (an article's or email's pictures a service fetched safely and kept as blobs): blob hashes by Content-ID, path or URL, matched ignoring case. The node fetches nothing itself; others draw as boxes. |
| `largeImages` | `Prop<Record<string, string \| { label: string; progress: number }>>` | Pictures by web URL that are too big to have been fetched unasked: what the button on each one's box says, such as "Load picture (19 MB)", or while it loads, its label and how far along it is (0 to 1), which fills the button as a bar. Its box is a fixed size until the picture is in `images`. |
| `onLoadImage` | `(picture: { src: string }) => void` | The button on a `largeImages` picture's box was pressed: fetch it (by its URL, as `largeImages` gives it) and put it in `images`. |
| `onLink` | `(link: HtmlLink) => void` | A link was clicked, or Enter pressed on the one Tab moved to. Links to a `#name` in the page scroll there instead; the app decides what to do with the rest (open a browser, ask first). |
| `source` | `Prop<string>` | Where the page came from, such as `mail 1234` for a message: named in the compositor's log if the page can't be laid out (it panicked, ran out of layout fuel or went too deep), so a bad page can be found again. |
| `firstParty` | `boolean` | The page comes with the app (its help, made by `helpPage`), so it may use what first-party pages may: see simplehtml's `Profile`. Without it, every page is taken as untrusted, whatever made it says. Never set it for mail, feed items or anything else from outside the app. |
| `webPage` | `boolean` | The page is a website's, shown as a page of its own (Web Lite), made by simplehtml's `normalize_web`: it's laid out with flexbox, grid and positioning too. Without it, such a page is laid out as mail is. It gets nothing else that first-party pages do, and wins over `firstParty`. |
| `followTheme` | `boolean` | The page from outside the app follows the theme anyway: in a dark one its colours are turned dark, as a help page's are, instead of it being shown on white as a browser would. For pages that are mostly plain text (Feeds' articles), not for ones styled for a white page (mail). It changes only colours, never what the page may do. |
| `textScale` | `Prop<number>` | How big the page's text is, as a share of the size it asks for (default 1, from 0.5 to 3). Its boxes and pictures keep their sizes, so the text wraps again in them. |
| `find` | `Prop<HtmlFind \| null>` | Find in page: every match of `text` (ignoring case; a space matches any space or line break) is highlighted, match `at` (from 0) more strongly and scrolled into view. `null` or an empty `text` stops. |
| `onFound` | `(found: HtmlFound) => void` | How many matches `find` found, and which is current (past the last is the last); told again when the page changes or is laid out anew. |
| `onCommand` | `(command: HtmlCommand) => void` | A button with a custom command (`command="--name"`) was chosen, in a `firstParty` page only: the app carries it out. |
| `onSelect` | `(selection: HtmlSelection \| null) => void` | What's selected in the page, once the selection settles (the pointer let go, Command-A, Shift and an arrow key), or `null` when it's dropped. Told only when it changes. |
| `hosts` | `Record<string, UiNode \| UiNode[]>` | The app's own widgets for the page's host elements (`data-host="name"`, in a `firstParty` page only), by name: each is placed in its host's box, which the page lays out, and the page's own content there isn't drawn. Several widgets for a name go in its hosts in the page's order. |
| `onSubmit` | `(form: HtmlSubmit) => void` | A form in the page was sent: its submit button was chosen, in a `firstParty` page only. Given this, the page's forms' fields, boxes and selects are drawn as the app's own widgets, starting as the page's markup does, and what the user changes in them is sent here, not to `onCommand`. The page's `doc` should be fixed, not a signal. |
| `forms` | `Prop<unknown>` | A web page's forms (`webPage`), as `weblite`'s `page` gives them (`forms`), or null for a page with none: with `onSubmit`, their fields, boxes, selects and submit buttons are drawn as widgets where the page has them, and follow this as the page changes. Choosing a button, or Return in a field, tells `onSubmit` where the page would send the form and what; nothing is sent unless the app does. |

### terminal

A terminal showing a pty session the app opened.

No picture: It shows a session from `pty.open()`.

| prop | type | what it does |
| --- | --- | --- |
| `pty` (required) | `string` | The pty session to show, from `pty.open`. |
| `size` | `number` | Type size of the cells (default 14). |

### surface

Pixels a service draws: a web page, say.

No picture: It shows frames a service draws: a web page (`web.open`), a PDF page or a video.

| prop | type | what it does |
| --- | --- | --- |
| `service` | `string` | The service drawing it (`"web"`). None if the app draws it itself (`ownSurface`). |
| `id` (required) | `string` | The app's session there (a page's id, from `web.open`), or its own surface's name. |
| `input` | `boolean` | `false` for pixels to look at only, such as a PDF page: the pointer, the wheel and the keys go to what's under it (the list of pages, which then scrolls) instead of to the service, and Tab passes it by. |

## Common props

Every node takes these, as well as its own.

| prop | type | what it does |
| --- | --- | --- |
| `x` | `Prop<number>` | Position in the parent, for a node not placed by a stack, grid or split. |
| `y` | `Prop<number>` | Its place from the parent's top, as `x` is from its left. |
| `w` | `Prop<Size>` | Its width: pixels, a percentage of the parent's (`"50%"`), or `"fill"` for the room left. Left out, what its content needs. |
| `h` | `Prop<Size>` | Its height, as `w`. |
| `grow` | `Prop<number>` | Its share of the room its stack has left over (`1` takes it all, or splits it with the other growers). |
| `min_w` | `Prop<number>` | The narrowest it may be laid out. |
| `min_h` | `Prop<number>` | The shortest it may be laid out. |
| `max_w` | `Prop<number>` | The widest it may be laid out. |
| `max_h` | `Prop<number>` | The tallest it may be laid out. |
| `hidden` | `Prop<boolean>` | Leave it out: not drawn, and taking no room. |
| `class` | `Prop<string>` | Style classes, separated by spaces, for the app's style sheet (`.primary`). |
| `force_state` | `Prop<WidgetState \| null>` | Draw it as if it were in this state, to show what a style sheet gives it there. Only its style changes: it isn't hovered, pressed or focused, has no focus ring, and works as ever. A check mark is `checked`'s to draw. |
| `style` | `Prop<string \| null>` | A style sheet for this node and everything in it, over the window's: its rules win where both match, and colours and fonts start again from its `:root`, as at the top of a window. Null takes it away. Mistakes are left out and logged, as for `openWindow`'s `style`. At most 64 nodes of a window may have one; for the look of one node, a class in the window's sheet does. |
| `transition` | `Prop<Partial<Record<"x" \| "y" \| "color" \| "text_color" \| "border_color" \| "gradient" \| "border_gradient" \| TransformProp, Transition>>>` | Props the compositor moves to their new value instead of jumping, with how long in milliseconds and, optionally, an easing: `{ x: 200, color: [150, "ease-in-out"] }`. `x` and `y` (for nodes placed by them, not by a stack), the colour props, and a group's transform props (`rotate`, `scale`, ...). |
| `contextMenu` | `Prop<readonly MenuItem[]>` | What a secondary click on the node offers (the right button, a two-finger click, Control-click on a Mac): a menu of these at the pointer. On a selectable list the click first selects the row under it, unless it's selected already, so act on the selection in `onContextMenu`. An item that's an action (`{ action: "delete" }`) runs the window's action of that name. |
| `onContextMenu` | `(item: string) => void` | A label in `contextMenu` was chosen. |
| `onKey` | `(e: KeyEvent) => void` | A key the focused widget didn't use: heard by the nearest node with `onKey` that is the focused node or holds it, or with nothing focused, the window's first. Text fields (but for Escape), lists and pressed buttons keep the keys they use, Tab moves the focus, and an open dialog keeps keys from what's behind it. |
| `onCopy` | `(e: CopyEvent) => void` | Command-C (Ctrl+C off a Mac) where the focus isn't text: heard by the nearest node with `onCopy` that is the focused node or holds it, or with nothing focused, the window's first, as for `onKey`. Put the selection on the clipboard with `setClipboard`. Text fields, text areas and terminals copy their own text. |
| `onCut` | `(e: CopyEvent) => void` | Command-X (Ctrl+X), heard as `onCopy` is: copy the selection, then remove it. |
| `onPaste` | `(e: PasteEvent) => void` | Command-V (Ctrl+V), heard as `onCopy` is, with what's on the clipboard. The app needs no `clipboard` capability for this: the user pasted. |
| `onTrack` | `(e: TrackEvent) => void` | The pointer pressed the node and, until it's let go, where it goes: to make a control of your own that's dragged, such as a dial. The node holds the pointer meanwhile, off its edges too. A node over it that takes clicks keeps its own presses, as does a field to type in; other widgets in it don't get theirs. Dragging needs a pointer, so take the arrow keys too (`onKey` with `focusable`: pressing the node focuses it), or offer a field for the same value. |
| `onSecondaryClick` | `(e: ClickPlace) => void` | A secondary click on the node (the right button, a two-finger click, Control-click on a Mac), and where: for a quick second thing a click can do, such as putting a flag on a game's board. A node with a `contextMenu` opens that instead, and most apps want one: it says what it offers. Offer the same from the keyboard. |
| `onHover` | `(over: boolean) => void` | The pointer came onto the node (true) or left it (false). Of nodes over each other that listen, only the topmost hears. For a widget's own look, a style sheet's `:hover` does, without asking the app. |
| `focusable` | `Prop<boolean>` | With `onKey`: whether Tab stops at the node, so the keyboard can get back to it. |
| `tabKey` | `Prop<boolean>` | With `onKey`: Tab and Shift-Tab come to it as keys (`"Tab"`) while it, or a text field in it, has the focus, for a grid whose cells they go between. The keymap's other keys for the next control (Ctrl-Tab at first) still leave it. |
| `drag` | `Prop<DragKey \| null>` | Lets a node that hears clicks (`onClick`) be dragged: pressed and moved, it takes the nodes of its `group` of the same `rank` or higher with it (a card and the cards on it). The compositor moves them under the pointer; Escape puts them back. Null, or left out, for a node that can't be dragged now. |
| `object` | `Prop<string \| null>` | On a canvas with `edit`: this node, with what's in it, is an object the user can select and change, known to `selected` and `onEdit` by this name, its own on the canvas. A `group` with a `w` and `h` moves, scales and turns; any other node moves and is resized. |
| `dropTarget` | `Prop<string>` | What dropping dragged nodes on this node (or inside it) drops them on. |
| `onDragDrop` | `(target: string \| null) => void` | The dragged nodes were let go: on the `dropTarget` named, or null if none. Set their new `x` and `y` to move them; nodes left as they were slide back. |
| `debug` | `string \| false` | The name the layout inspector shows for the node. Left out, it's the app's function that made the node, the nearest named one (`const threadRow = (i) => hstack(...)` names its nodes `threadRow`); `false` gives it none. |
