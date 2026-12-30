# Debugging

## What the app printed

Everything an app writes with `console.log`, `warn` and `error` is kept by the
system, with uncaught exceptions and their stack traces:

```sh
osctl app logs com.example.readinglist            # what it printed
osctl app logs com.example.readinglist --follow yes   # and what it prints next
```

On a Mac add `--socket ~/code/moxon-os/target/hosted/bus.sock`; on a device, run it
over ssh. An exception while the app starts ends it, so if a window never
appears, look here first. Style sheet mistakes are logged here too, as
warnings with their line and column.

`osctl screenshot app.png --app com.example.readinglist` saves a picture of the
app's window.

`osctl app list` shows which apps are installed and running; `osctl app stop
ID` and `osctl app launch ID` stop and start one.

## The layout inspector

The compositor lays out every window, so it can show where everything went:

- **Ctrl+Alt+I** boxes the node under the pointer: padding green, gaps purple,
  content blue, labelled with its type, id, size and classes.
- **Ctrl+Alt+O** outlines every node of the frontmost window.
- **Ctrl+Alt+P** flashes each part of the screen as it's redrawn, to find what
  redraws more than it should.

Nodes are labelled with the name of the function in your code that made them,
read off the call stack: nodes made by `const bookRow = (b) => hstack(...)` show
as `bookRow: hstack #12`. Give a node `debug: "Name"` to name it by hand.

From a terminal:

```sh
osctl inspect windows                          # every window, with what it costs the compositor
osctl inspect tree --app com.example.readinglist   # the window's nodes, where each is, its props
osctl inspect at 400 300                       # the nodes under a point
osctl inspect lint --app com.example.readinglist   # layout mistakes
osctl inspect set 12 text="Hello" --app com.example.readinglist   # change a node while it runs
osctl inspect reset 12                         # and put it back
```

## The Inspector app

The Inspector (in the Apps menu) shows all of this in a window: any app's node
tree and the props of the selected node, its log, its bus traffic as it
happens, and the database as that app sees it, which answers "why can't my
app see that document?". Its Source tab lists the app's source files, as they
were installed, and opens the one that made the selected node at that line.

## The bus and the database

`osctl` speaks to every service, which helps when the app's view of things
seems wrong:

```sh
osctl db query '{"type": "ReadingListBook"}'        # what's there
osctl db create ReadingListBook '{"title": "Dune"}' # make one, and watch the window update
osctl db history ID                                 # every change to a document, and who made it
osctl perm list                                     # every app's grants
osctl bus call weather now '{"latitude": 51.5, "longitude": -0.12}'
```

## Common problems

- **The window is empty and nothing's logged.** A live query the app isn't
  allowed ends with an error the window may not show: check `live.error()`,
  and that the manifest's `permissions` cover the type. Reinstall after
  changing the manifest, since grants are given at install.
- **`permission_denied`** on a write: the document wouldn't be covered by the
  grant afterwards, or the grant lacks `create` or `write`.
- **A prop doesn't update.** It was given as a value, not a function: write
  `text: () => name()`, not `text: name()`.
- **A list rebuilds every row on each change.** Its `key` function isn't
  stable: key by document id.
- **The layout doesn't fill the window.** Something between the window and the
  part that should grow lacks `grow: 1`; `osctl inspect lint` says which.
