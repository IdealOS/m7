# Styling

Colours and fonts come from style sheets, written in a small dialect of CSS.
Layout (sizes, padding, gaps) stays in props. The system's sheet styles every
widget; an app's own sheet, passed to `openWindow`, applies on top of it inside
that app's windows only (never the title bar, the frame or system prompts).

```ts
import style from "./style.css";
await openWindow({ title: "Reading List", style }, build);
```

```css
/* style.css */
:root { --accent: #0f766e; --accent-hover: #115e59; --accent-pressed: #134e4a; }
@dark { :root { --accent: #2dd4bf; --accent-text: #042f2e; } }

.row       { background: var(--surface); border-radius: 6px; }
.done      { color: var(--muted); }
.title     { font-family: "Space Grotesk", sans-serif; font-size: 18px; font-weight: bold; }
.danger    { background: var(--danger); color: white; }
.danger:pressed { background: #b91c1c; }
```

Give a node classes with `class: "row done"` (a function of signals works, so
classes can follow state).

## The rules in short

- **Selectors** are a widget kind (`button`, `text_field`, `checkbox`,
  `select`, `slider`, `toggle`, `menu`, `toolbar`, `dialog`, `split`, ...), one
  class (`.primary`), or a kind and a class (`button.primary`), with at most one
  state: `:hover`, `:pressed`, `:focus`, `:disabled`, `:checked`. No
  combinators (`a b`, `a > b`) and no compound classes (`.a.b`). Commas share a
  rule. To see a state's look without being in it, set `force_state: "hover"`
  on the widget: it changes the style alone.
- **Properties** are colours, fonts and borders: `color`, `background` (a
  colour or a gradient), `border` and its parts, `border-radius`,
  `font-family`, `font-size` (px), `font-weight`, `font-style`,
  `accent-color`, `caret-color`, `selection-color`, `placeholder-color`.
  The [API reference](../api.md#style-sheets) lists them all, with gradients
  and gradient borders.
- **Shadows**: `box-shadow` takes up to four shadows, the first on top, as CSS
  writes them; `inset` draws one inside the border, over the background:

  ```css
  button:pressed { box-shadow: inset 0 2px 4px #0004; }
  .card:focus { box-shadow: 0 0 0 2px var(--accent), 0 0 12px 4px #3b82f666; }
  ```

  Window and menu shadows come from the system sheet (`.window`,
  `.window:focus` and `.menu-surface`), so an app's sheet can't change them.
- **Colours**: hex, the named colours, `rgb()`, `hsl()`, `hwb()`, `lab()`, `lch()`,
  `oklab()`, `oklch()` and `color()` (`display-p3`, `rec2020`...). The screen is sRGB,
  so a more vivid colour shows as the nearest channels allow, as in Chrome:

  ```css
  .badge { background: oklch(70% 0.17 55); color: color(display-p3 1 1 1 / 0.9); }
  ```
- **Gradients**: `linear-gradient()`, `radial-gradient()` and
  `conic-gradient()` (and their `repeating-` forms), up to sixteen stops,
  colour hints, and `in oklab` or `in oklch` to blend through a colour space
  other than sRGB:

  ```css
  .wheel  { background: conic-gradient(in oklch, red, yellow, lime, cyan, blue, magenta, red); }
  .sunset { background: linear-gradient(to right in oklab, #f97316, 30%, #7c3aed); }
  .checks { background: repeating-conic-gradient(#ddd 0 25%, white 0 50%); }
  ```
- **Gradient text**: `background-clip: text` with `color: transparent` fills a
  label's glyphs with its background gradient (not rich text's or HTML's):

  ```css
  .title { background: linear-gradient(90deg, #f97316, #db2777); background-clip: text; color: transparent; }
  ```
- **Grain**: `background-grain: 0.4` (0 to 1) puts still, film-like noise over
  a background, a flat colour or a gradient. It moves with the widget and a
  state rule may change it:

  ```css
  .card { background: linear-gradient(135deg, #f97316, #db2777); background-grain: 0.5; }
  .card:hover { background-grain: 0.7; }
  ```
- **Text shadows and outlines**: on a label, `text-shadow` takes up to four
  shadows as CSS writes them, plus an optional spread as a fourth size, and
  our own `text-outline: <width> <colour>, ...` rings the glyphs, innermost
  first. Both inherit, a state rule may set them and they fade with
  transitions; a label's own `shadow` or `outlines` prop beats them. Such text
  is drawn from its curves, which costs more:

  ```css
  .neon  { color: #fff; text-shadow: 0 0 12px 1px #ff00ff, 0 0 2px #ff00ff; }
  .badge { color: #fff; text-outline: 2px #b91c1c, 3px #fff; }
  ```
- **The cascade**: as on the web, the app's sheet beats the system's, however
  specific the system's rule is. Within a sheet, the more specific rule wins,
  then the later one. A node's own colour props beat both. `color`,
  `accent-color` and fonts inherit. So an app that sets a widget's
  `background` also sets its `:hover` and `:pressed` ones, or the widget stops
  changing when it's hovered or pressed:

  ```css
  .danger { background: var(--danger); color: #ffffff; }
  .danger:hover { background: #dc2626; }
  .danger:pressed { background: #b91c1c; }
  ```
- **Transitions**: a widget's colours fade when its state changes, over
  120 ms by default. `transition` sets how long and how, as in CSS, and the
  style a change goes *to* decides: the `:hover` rule's transition times the
  hover coming in, the plain rule's times it going away.

  ```css
  button { transition: background-color 250ms ease-in-out; }
  button:hover { transition-duration: 80ms; }
  ```

  Colours fade (`color`, `background`, `border-color`, `accent-color` and
  gradients), and so does `box-shadow`: its sizes move and its colour fades,
  and a shadow that appears or goes fades from or to a clear copy of itself,
  so `button:hover { box-shadow: 0 0 14px 3px var(--accent) }` eases a glow in. A press shows at once unless a `:pressed` rule sets a
  transition. Reduce motion turns every transition off. The [API
  reference](../api.md#style-sheets) has the details.
- **Mistakes** leave out only what they're in, as in a browser, and each is
  logged as a warning with its line and column when the window opens. `osctl
  style check style.css` lists them without running the app.
- **Fonts** installed: Inter (the system's, `"Inter Variable"`), `"Space
  Grotesk"`, `"Space Mono"` and `"DejaVu Serif"`. End a `font-family` list with
  `sans-serif`, `serif` or `monospace`.
- **Primary buttons**: `class: "primary"` on a button gives it the accent
  colour. Use it for the one main action in a view.

## Lengths and spacing

Sizes in a sheet are px, `rem` (16px), or a `calc()` of them (`+ - * /` and
brackets). A `:root` variable can hold a length, and the system sheet sets
these, which its rules use for every control:

| variable | built in | used for |
| --- | --- | --- |
| `--radius` | `3px` | the corners of controls, groups and progress bars |
| `--control-pad-y` | `4.5px` | the room above and below a control's content |
| `--control-pad-x` | `7px` | the room either side of a control's content |
| `--control-gap` | `3px` | the room between a button's icon and its label |

Padding is what sizes a control. A button, select, menu or text field is as tall
as a line of its text and the padding above and below it (26px with the system's
13px font), so one with bigger text is taller. The border is drawn inside the
padding and adds nothing. Where a control has to be one height whatever its text,
a rule can still say so (`.key { height: 32px }`), and so can a node's `h`.

An app's sheet can use them (`padding: 0 calc(var(--control-pad-x) * 2)`), and
can set them: as with colours, the value an app sets holds everywhere inside its
windows, in the system's rules too. So one line gives an app roomier controls:

```css
:root { --control-pad-x: 0.875rem; --control-pad-y: 0.5rem; }
```

To let the user choose, make the window's `style` follow a signal (see
[Restyling while it runs](#restyling-while-it-runs)).

## Parts and groups

Some widgets have parts a sheet styles by class:

- **Sliders and toggles**: `.slider-thumb`, `.slider-track`, `.toggle-thumb`.
- **Scroll bars**: `.scrollbar` and `.scrollbar-wide` (`height` is the
  thickness, `border-radius` the ends).
- **Progress bars**: `progress` is the track (`background`, `border-radius`, and
  `height` for its thickness) and `.progress-fill` the part done. A gradient
  on `.progress-fill` goes across the part done, whatever the value.
- **Button groups** (`buttonGroup`): `.segmented` is the group's outline,
  `.segment` each button (`.segment-first`, `.segment-last` and
  `.segment-only` round the ends), and `.segment-divider` the lines between.
- **List rows**: `.list-row`, with `:odd`, `:selected` (while the list has the
  focus) and, in a selectable table or tree table, `:hover` (its `background`
  only). What's in a selected row takes the `:selected` rule's `color`, even
  text that asks for `$text`, `$muted` or `$accent`, as those are chosen to
  read on a surface; any other colour stays.

## The dark theme

The user picks light or dark in Settings, and every window follows at once. A
sheet's `@dark { ... }` block (or `@media (prefers-color-scheme: dark)`)
applies only in the dark theme, and an `@light { ... }` block (or
`@media (prefers-color-scheme: light)`) only in the light one. The system's variables already change with the
theme, so a sheet that uses `var(--surface)`, `var(--text)` and the rest, and
props that use theme tokens (`color: "$muted"`), needs no `@dark` block at all.
Fixed colours are what need one. A block can set lengths for its theme too:
`@dark { :root { --control-pad-y: 6px; } }`.

To see both, switch the theme in Settings > Display while the app is open.

## The system variables

Use these instead of fixed colours, in sheets as `var(--name)` and in props as
`"$name"`. Each has a light and a dark value; the light one is shown.

| variable | light | used for |
| --- | --- | --- |
| `--surface` | `#ffffff` | window and panel backgrounds |
| `--surface-alt` | `#f3f5f8` | a second background: sidebars, wells |
| `--border` | `#b8c1cc` | lines between parts |
| `--text` | `#1f2937` | text |
| `--muted` | `#6b7280` | secondary text |
| `--accent` | `#3b82f6` | the accent: primary buttons, links, checked controls |
| `--accent-text` | `#ffffff` | text on the accent |
| `--accent-hover`, `--accent-pressed` | `#2563eb`, `#1d4ed8` | the accent hovered and pressed |
| `--control` | `#eef1f6` | buttons and fields |
| `--control-hover`, `--control-pressed` | `#e4e8ef`, `#c9d2df` | them hovered and pressed |
| `--control-border` | `#aeb8c6` | their borders |
| `--track`, `--track-hover` | `#c9d2df`, `#b8c3d3` | slider and toggle tracks |
| `--focus` | `#3b82f6` | the focus ring |
| `--selection` | `#bfdbfe` | selected text and rows |
| `--row-alt` | `#f6f8fa` | every other row of a table |
| `--row-hover` | `#ffedd6` | a table's row under the pointer |
| `--row-inactive` | `#e2e7ee` | selected rows in a list without the focus |
| `--danger` | `#ef4444` | destructive actions and errors |
| `--backdrop`, `--scrim` | | shading behind dialogs and menus |
| `--bar` | | translucent bars |
| `--scrollbar`, `--scrollbar-hover`, `--scrollbar-active` | | scroll bars |
| `--divider-hover` | | a split's divider hovered |
| `--terminal`, `--terminal-text`, `--terminal-cursor`, `--terminal-selection` | | terminals |
| `--syntax-code`, `-keyword`, `-string`, `-comment`, `-number`, `-type`, `-function` | | a text area's syntax colours |

Two more hold an icon's [Lucide](https://lucide.dev) name rather than a colour:

| variable | built in | used for |
| --- | --- | --- |
| `--disclosure-icon` | `chevron-right` | what opens a `treeTable`'s row or a `details` |
| `--disclosure-icon-open` | `chevron-down` | the same while it's open |

`:root { --disclosure-icon: plus; --disclosure-icon-open: minus }` changes every
tree and section. A name Lucide doesn't have is a mistake like any other: it's
left out, and the icon before it stays. A button of your own shows them with
`icon: "$disclosure-icon"`.

The full sheet, with the dark values, is
[`crates/ui/src/system.css`](https://github.com/moxonhq/moxon-os/blob/main/crates/ui/src/system.css).

## Restyling while it runs

An app can change its own sheet while a window is open. Give `openWindow` a
`style` that's a function of signals, and the window restyles whenever it
changes, as if it had opened with the new sheet:

```ts
import style from "./style.css";

const ROOMY = ":root { --control-pad-x: 0.875rem; --control-pad-y: 0.5rem }";
const [roomy, setRoomy] = signal(false);

await openWindow({ title: "Notes", style: () => (roomy() ? `${style}\n${ROOMY}` : style) }, () =>
  vstack({}, toggle({ label: "Roomy", checked: roomy, onChange: setRoomy }), ...));
```

The window `openWindow` resolves to also has `setStyle(css)` (null for the
system's sheet alone), which resolves to the sheet's mistakes. The Gallery's
Roomy toggle does this.

## A sheet for part of a window

A node's `style` is a sheet for that node and everything in it, and nothing
beside it:

```ts
vstack({ style: () => (picked() ? sheets[picked()] : null) }, ...samples);
```

It comes after the window's sheet, which comes after the system's, so its rules
win where they match the same things. As at the top of a window, colours and
fonts start again from `:root`, with the variables it sets, rather than from the
node it's in. A `style` inside another comes after that one. It has the same
limits as a window's and its mistakes are left out and logged the same way; at
most 64 nodes of a window may have one. The Style Editor's preview of an app's
sheet is this. To change how one thing looks, use a class in the window's sheet
instead.

## While you work on a sheet

While you work on a sheet, `osctl style set app:com.example.readinglist
style.css` replaces the app's sheet on the running desktop, and every window
restyles at once; `osctl style reset app:com.example.readinglist` puts it
back. The Style Editor app does the
same with a live preview: it has a section for each kind of element with the
properties it reads, where each value comes from, and a control to change it
(for both themes or one); every variable, with a swatch or an icon to pick; and the sheet's text,
with each mistake marked as you type. It finds the sheet your app came with if
that's `src/style.css`, as saved when the app was installed. Copy what you settle on into
`src/style.css`.

In the Style Editor, what can have several layers is a list of them, the first
on top:

- `background`: its gradients, and the colour under them. Choose a gradient to
  change its kind, angle, middle and colour space, and its stops: press the bar
  to add one, and drag them along it. Two gradients show at once, so one more
  goes in hidden. A gradient border (`padding-box` and `border-box`) is text.
- `box-shadow`, `text-shadow` and `text-outline`: up to four at once. "+" offers
  a drop shadow, an inset one, a glow or a ring to start from.

Drag a layer to move it, or use the arrows in its editor. The eye hides one, and
keeps it in the sheet in a comment, with its place in the list:

```css
.card {
  box-shadow: /* off 0: 0 0 14px 3px var(--accent) */ 0 1px 2px #0003;
}
```

`transition` is a line for each property that fades, with how long it takes and
its easing. Classes of your own go under **Your classes** (**The app's classes**
for an app's sheet), which lists every selector in the sheet that isn't one of
the built-in elements. With the code
open, what a control changes is flashed there.
