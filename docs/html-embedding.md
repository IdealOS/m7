# Embedding HTML in an app: the `html` node, API version 1

An app shows a web page, an email or its own help with the SDK's `html()`
node. The app never handles HTML itself. A sandboxed worker turns the HTML
into a tree (simplehtml's `Doc`). The app passes that tree to `html()`, and
the compositor lays it out, draws it, and handles the pointer and the keys in
it. The app hears what the person does through callbacks.

This page is the contract between the two: what version 1 of the embedding
API holds. The widget reference ([sdk/widgets.md](sdk/widgets.md#html)) lists
the same props with their types.

## Versions

`html()` sends the version it was written for as the node's `api` prop
(`HTML_API` in the SDK, `compositor::html::API` in the compositor). A
compositor that knows that version or a newer one shows the page as made.

A compositor older than the page's version logs it and shows the page's text
alone, under a note, the way it shows a page whose layout failed. The words
are there, and nothing the page relies on is half-working. A node without
`api` (an app built before versions) counts as version 1.

**What changes the version:** anything an app could notice breaking, such as a
prop or callback removed or renamed, a callback's value changing shape, or a
default changing what's drawn.

**What doesn't:** adding a prop or callback, or the page's tree gaining a
field it can do without. simplehtml's tree has its own `version`, which
the compositor checks separately (simplehtml's CONTRIBUTING.md).

## Version 1

### The page

| prop | what it is |
| --- | --- |
| `doc` | The page's tree, from the worker. `null` shows nothing. |
| `firstParty` | The page comes with the app (help, the app store), so it may use what first-party pages may. Never for mail, feeds or anything else from outside. |
| `source` | Where it came from (`mail 1234`), named in the log if the page can't be laid out. |
| `followTheme` | A page from outside follows the dark theme anyway (Feeds' articles). Colours only. |
| `textScale` | Its text's size, 0.5 to 3. |

### Pictures

| prop | what it is |
| --- | --- |
| `images` | The pictures the page names, as blob hashes by `cid:`, path or URL. The node fetches nothing itself. |
| `largeImages` | Pictures too big to have been fetched unasked: the label on each one's button, or its progress. |
| `onLoadImage` | That button was pressed: fetch the picture and add it to `images`. |

Pictures whose `width` and `height` attributes fix their box are fetched as
the page scrolls near them, not all when it opens (#1045).

### What the person does

| callback | told |
| --- | --- |
| `onLink` | A link was followed (click, or Enter after Tab). `#name` links scroll the page instead. |
| `onCommand` | A button with a custom command (`command="--name"`) was chosen. First-party pages only. |
| `onSelect` | What's selected (`{ text }`), once the selection settles, or `null` when it's dropped. Only changes are told. |
| `find` / `onFound` | Find in page: what to look for, and how many matches there are and which is current. |

The compositor itself handles the following. The app has nothing to do for
them:

- Tab and Shift-Tab move through the links.
- Text can be selected with the pointer, or with Shift and the arrow keys,
  and copied with Command-C or the menu a secondary click opens.
- `<details>` opens and closes when its summary is chosen.
- The Inspector shows the page's accessibility tree, with roles, names and
  bounds. No screen reader reads it yet.

## Profiles: what a page may use

simplehtml lays out two kinds of page, and the node decides which is which.
Only a node with `firstParty` gets a first-party page. A tree that only says
it's first-party is still demoted.

- **Untrusted** (mail, feeds, the web): the CSS that email uses, within limits
  on size and depth. No script, forms, fixed positioning, animation or web
  fonts.
- **First-party** (help, the app store): also flexbox and the app-layout
  features listed in simplehtml's README, such as shadows, gradients,
  positioning and grid, and buttons that send commands.

The README of the simplehtml version m7 pins (`Cargo.toml`) is the list.

## Coming in version 1

These parts of #477 add props and callbacks, so they keep version 1:

- **Dialogs and popovers** (#1043): `command="show-modal"` and the other
  built-in invoker commands open a `<dialog>` or `popover` in a first-party
  page, with no script and no callback. Escape and a click outside close
  them.
- **Host elements** (#1042): an element with `data-host="NAME"` in a
  first-party page, laid out by the page, with the app's own widget drawn in
  its box (`hosts: { NAME: node }`).
- **Forms** (#1044): fields in first-party pages, whose values the app hears
  when the form is sent.

None of these reach untrusted pages.
