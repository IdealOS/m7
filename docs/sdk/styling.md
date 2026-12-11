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
  rule.
- **Properties** are colours, fonts and borders: `color`, `background` (a
  colour or a gradient), `border` and its parts, `border-radius`,
  `font-family`, `font-size` (px), `font-weight`, `font-style`,
  `accent-color`, `caret-color`, `selection-color`, `placeholder-color`.
  The [API reference](../api.md#style-sheets) lists them all, with gradients
  and gradient borders.
- **The cascade**: the more specific rule wins, then the app's sheet over the
  system's, then the later rule. A node's own colour props beat both. `color`,
  `accent-color` and fonts inherit.
- **Mistakes** leave out only what they're in, as in a browser, and each is
  logged as a warning with its line and column when the window opens. `osctl
  style check style.css` lists them without running the app.
- **Fonts** installed: Inter (the system's, `"Inter Variable"`), `"Space
  Grotesk"`, `"Space Mono"` and `"DejaVu Serif"`. End a `font-family` list with
  `sans-serif`, `serif` or `monospace`.
- **Primary buttons**: `class: "primary"` on a button gives it the accent
  colour. Use it for the one main action in a view.

## The dark theme

The user picks light or dark in Settings, and every window follows at once. A
sheet's `@dark { ... }` block (or `@media (prefers-color-scheme: dark)`)
applies in the dark theme. The system's variables already change with the
theme, so a sheet that uses `var(--surface)`, `var(--text)` and the rest, and
props that use theme tokens (`color: "$muted"`), needs no `@dark` block at all.
Fixed colours are what need one.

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
| `--row-inactive` | `#e2e7ee` | selected rows in a list without the focus |
| `--danger` | `#ef4444` | destructive actions and errors |
| `--backdrop`, `--scrim` | | shading behind dialogs and menus |
| `--bar` | | translucent bars |
| `--scrollbar`, `--scrollbar-hover`, `--scrollbar-active` | | scroll bars |
| `--divider-hover` | | a split's divider hovered |
| `--terminal`, `--terminal-text`, `--terminal-cursor`, `--terminal-selection` | | terminals |
| `--syntax-code`, `-keyword`, `-string`, `-comment`, `-number`, `-type`, `-function` | | a text area's syntax colours |

The full sheet, with the dark values, is
[`crates/compositor/src/system.css`](https://github.com/IdealOS/m7/blob/main/crates/compositor/src/system.css).

## Restyling while it runs

`osctl style set app:com.example.readinglist style.css` replaces the app's
sheet on the running desktop, and every window restyles at once; `osctl style
reset app:com.example.readinglist` puts it back. The Style Editor app does the
same with a live preview. Copy what you settle on into `src/style.css`.
