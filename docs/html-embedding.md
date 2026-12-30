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
| `docFrom` | In place of `doc`: `{service, id}` names a tree a service holds for the compositor, which takes it with the service's `tree` method (a descriptor of its JSON) and checks it as it does a `doc`. Only `weblite` holds trees (`page` asked for with `held`). A long page's tree is a megabyte and more, and this way it doesn't pass through the app. The page shown stays until the new one comes; if the service doesn't hold it any more, the node's `onError` hears. |
| `firstParty` | The page comes with the app (help, the app store), so it may use what first-party pages may. Never for mail, feeds or anything else from outside. |
| `webPage` | The page is a website's, shown as a page of its own (Web Lite), so it's laid out with flexbox, grid and positioning. It gets nothing else that first-party pages do, and wins over `firstParty`. |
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
| `onSubmit` | A form was sent (`{ action, values }`, and `method` for a web page's): its submit button was chosen. First-party pages, and web pages given `forms`. See [Forms](#forms). |
| `forms` | A web page's forms (`webPage`), as `weblite`'s `page` gives them, or null: with `onSubmit`, their controls are drawn as widgets, and follow this as the page changes. See [Web pages' forms](#web-pages-forms). |

The compositor itself handles the following. The app has nothing to do for
them:

- Tab and Shift-Tab move through the links.
- Text can be selected with the pointer, or with Shift and the arrow keys,
  and copied with Command-C or the menu a secondary click opens.
- `<details>` opens and closes when its summary is chosen.
- In a first-party page, buttons with a built-in command
  (`command="show-modal"`, `close`, `toggle-popover` and the rest, with
  `commandfor`) open and close `<dialog>`s and `popover`s (#1043). A dialog
  opens in the middle of what the view shows. Escape closes the popovers,
  or else the last dialog, and a click outside a popover hides it. Setting
  `doc` again starts the page as its markup does.
- The Inspector shows the page's accessibility tree, with roles, names and
  bounds. No screen reader reads it yet.

## Profiles: what a page may use

simplehtml lays out three kinds of page, and the node decides which is which.
Only a node with `firstParty` gets a first-party page, and only one with
`webPage` gets a web page. A tree that only says it's either is still demoted.

- **Untrusted** (mail, feeds): the CSS that email uses, within limits
  on size and depth. No script, forms, fixed positioning, animation or web
  fonts.
- **Web** (Web Lite): also flexbox, grid and positioning, and with them
  shadows and gradients, within the same limits. Nothing else that
  first-party pages get.
- **First-party** (help, the app store): also flexbox and the app-layout
  features listed in simplehtml's README, such as shadows, gradients,
  positioning and grid, and buttons that send commands.

The README of the simplehtml version Moxon pins (`Cargo.toml`) is the list.

### Host elements

An element with `data-host="NAME"` in a first-party page is a place for one
of the app's own widgets (#1042). The page lays the element out, and the
app's widget is drawn in its box instead of what the element holds:

```ts
html({
  doc,
  firstParty: true,
  hosts: { install: button({ label: "Install", onClick: install }) },
});
```

- **A name used more than once:** give an array, and the widgets go in that
  name's hosts in the page's order. A host with no widget draws what it
  holds, as it would with no app.
- **Fallback:** what the element holds sizes its box, so give it content of
  about the widget's size.
- **Names** are letters, digits and `-`.

### Forms

A `<form action="--name">` in a first-party page keeps its text, search,
email and number fields, checkboxes, radios, text areas and selects (#1044).
Given `onSubmit`, the SDK draws each as its own widget, in the control's
box, starting as the markup does. Choosing a submit button (a `<button>`
with no `type`, or `type=submit`) sends the form:

```ts
html({ doc, firstParty: true, onSubmit: ({ action, values }) => save(action, values) });
```

- **`values`:** what a browser would send, by name in the page's order:
  - hidden inputs first;
  - nothing for a box that's off;
  - `on` for a box with no `value`;
  - a select's chosen option's value.
- **`doc`:** should be fixed while a form is shown, not a signal.
- **Not kept:** password, file and other inputs, and forms whose action is
  a URL. A select with `multiple` is drawn as a single choice.
- **No `onSubmit`:** the controls draw as the empty boxes they lay out as,
  and the submit button's command goes to `onCommand`.

None of these reach untrusted pages.

### Web pages' forms

A page from the web (`webPage`) keeps its forms too, each with the `http:`
or `https:` address it would be sent to and how (`get` or `post`). The
controls kept are a first-party form's, and its submit buttons (`<button>`,
`<input type=submit>`), which the SDK draws as buttons: such a page has no
commands. The compositor sends nothing; the app hears what would be sent
and decides.

```ts
html({
  docFrom, webPage: true,
  forms: () => page().forms ?? null,
  onSubmit: ({ action, method, values }) => (method === "get" ? go(withQuery(action, values)) : refuse()),
});
```

- **`forms`** is apart from the tree, so an app has it when the tree is held
  (`docFrom`). It may be a signal: widgets are made and destroyed as it
  changes, and kept while it's the same object.
- **The widgets take the theme, and a web page doesn't** (unless it has
  `followTheme`). Each widget has a class to style it by: `page-field` (a
  text field or area), `page-button` (a button or select), `page-check` (a
  checkbox or radio). Web Lite's sheet gives them the light theme's colours
  in an `@dark` section, so a white page's fields aren't dark.
- **Return** in a field sends its form, with the form's first submit button
  if that has a name, as a browser does. A chosen button sends only itself.
- **What's typed is the user's, and the address is the page's:** an app
  should send a form only where it would follow a link. Web Lite sends a
  `get` form (a search) as a visit to the address, and a `post` form's
  values through `weblite`'s `page` (`post`), showing the page that answers.
- **A posted form goes alone:** no cookies, `Referer` or `Origin` with it,
  at most 32 KB, and only over HTTPS to a public address. If the server
  redirects with "see the answer there" (301, 302, 303) the new address is
  only asked for; "send it again there" (307, 308) is followed on the same
  host only, so a server can't pass what was typed to another one. Going
  back to the answer, or reloading it, asks for its address and sends
  nothing again.
