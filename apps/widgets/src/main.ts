// Widgets: the built-in desktop widgets, all in this one process.
//
// Each is a kind `widgetHost` knows: the user places one from the Apps menu's
// Widgets submenu (the `widgets` in package.json), as many of each as they
// like, drags it about the desktop, and removes it from its right-click menu.
// Where each is, and its own settings, are in its `Widget` document, so they
// come back after a restart. A widget redraws only when its timer or the
// database says so, or when it's used.

import { widgetHost } from "@idealos/sdk";
import { analogClock, digitalClock } from "./clocks.ts";
import { caffeine, nowPlayingWidget, theme, volume } from "./controls.ts";
import { news, stats, tasks, weather } from "./info.ts";
import style from "./style.css";

widgetHost({
  style,
  kinds: {
    "digital-clock": digitalClock,
    "analog-clock": analogClock,
    weather,
    tasks,
    "now-playing": nowPlayingWidget,
    volume,
    caffeine,
    theme,
    stats,
    news,
  },
});
