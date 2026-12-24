# Desktop widgets

A desktop widget is a small window that lives on the desktop: a clock, the
weather, what's playing. It has no title bar, sits under every app's window,
shows on every workspace, and is dragged by any part of it that isn't a
control. The user places widgets from the **Widgets** submenu of the Apps menu
(the Apps button, or a right click on the desktop, which puts the widget where
the click was), as many of one kind as they like, and removes one from its
right-click menu. They come back where they were after a restart.

The built-in widgets are one app, `apps/widgets`: a digital and an analog
clock, the weather, today's to-dos, what's playing, the volume, Caffeine (how
long the display stays awake), light and dark, the system's busyness, and the
newest unread news.

## Offering widgets

List them in the manifest:

```json
"idealos": {
  "id": "org.example.clocks",
  "name": "Clocks",
  "widgets": [{ "id": "world-clock", "name": "World Clock" }],
  "permissions": [
    { "type": "Widget", "access": ["read", "write"], "filter": { "app": "org.example.clocks" } }
  ]
}
```

and hand `widgetHost` a kind for each, by its `id`:

```ts
import { label, vstack, widgetHost } from "@idealos/sdk";

widgetHost({
  kinds: {
    "world-clock": {
      name: "World Clock",
      width: 200,
      height: 80,
      build: (w) => {
        const minute = w.tick(60_000);
        return vstack({ padding: 12 }, label({ text: () => new Date(minute()).toUTCString() }));
      },
      menu: (w) => [{ label: "Reset", run: () => w.saveSettings({ zone: null }) }],
    },
  },
});
```

Each widget placed is a `Widget` document, `{app, kind, x, y, settings?}`.
`widgetHost` follows the app's own, opens a widget window for each, keeps `x`
and `y` as it's dragged, adds **Remove Widget** to its right-click menu (after
the kind's own `menu` items), and closes it when its document goes. Every widget
of an app runs in the app's one process, so ten widgets cost one process, not
ten. The app keeps running while `widgetHost` is following its widgets, with
none placed too; give it `"autostart": true` so its widgets are back after a
restart.

## Drawing seldom

A widget draws only when a signal it reads changes, so it costs nothing while
nothing changes. The `WidgetContext` a kind's `build` gets has what it needs to
wake only as often as it must:

| | |
| --- | --- |
| `tick(ms)` | The time, changing once every `ms`, on the boundary: `tick(60_000)` changes as each minute starts. A clock showing minutes reads it and redraws once a minute. |
| `every(ms, fn)` | Calls `fn` now and then every `ms`: to fetch what changes slowly, such as the weather or `sysmon`'s numbers. |
| `settings()`, `saveSettings(patch)` | The widget's own settings, in its document (so each of several clocks can show seconds or not). |
| `remove()` | Remove it. |

For what's in the database, a `db.live` query wakes it when a matching document
changes, and a service's stream (`audio`'s `watch`) when the service has news.
Timers and queries made in `build` end when the widget is removed.
