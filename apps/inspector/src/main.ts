// Inspector: see any app's window as a tree of nodes, and change how they look
// while it runs (a label's text, a button's icon, padding, colours), the way a
// browser's developer tools edit a page. Pick finds a node by clicking it on
// screen, and an icon prop has a picker of every icon there is. A line at the
// bottom says what the window takes in the compositor (its nodes, its buffer,
// its pictures), and another what the desktop background is and what animating
// it costs (its frames a second, their time, its share of each second), or why it's
// paused. Changes live in the compositor, over the app's own values,
// until they're reset. On a Mac's desktop (tools/run-hosted), Save writes them
// into the app's TypeScript source through devd (Preview says what it would
// change first); on the device there's no devd, and no Save. The Logs tab shows
// what the window's app printed, as session keeps it, following it as it prints
// more. The Data tab shows the database as that app sees it, and its grants.
// The Bus tab shows the messages that app sends and gets, as the broker taps them.
// The node chosen in the tree is boxed in its window on screen, as the pointer's
// is while picking, edged in blue, so the two can be matched up.
// The Source tab lists the window's app's source files and shows one: the file
// the chosen node was made in, at the call that made it, or one picked from the
// list. On a Mac's desktop devd reads them from the repository; on the device
// they're the ones the app was installed with, read by the compositor.
//
// It takes the `inspect` capability: the compositor's inspect_* methods show
// what's in every window, and an app's source, so other apps may not use them. Reading other apps'
// logs takes `inspect_logs` (and `service:session`, to ask session for them),
// reading the database as another app does, and its grants, `inspect_data`,
// following another app's bus traffic `inspect_bus`, and saving and showing
// source from the repository take `service:dev`, for devd's ui_save, source_read
// and source_files.

import { button, effect, findAction, hstack, label, memo, onCleanup, openWindow, select, signal, split, textControl, toolbar, vstack, type AppAction } from "@idealos/sdk";
import { noBusReason } from "./bus.ts";
import { busPane } from "./busPane.ts";
import { createBusStore } from "./busStore.ts";
import { dataPane } from "./dataPane.ts";
import { createDataStore } from "./dataStore.ts";
import { iconPicker } from "./iconPicker.ts";
import { createLogStore } from "./logStore.ts";
import { appOf, noDataReason, noLogsReason } from "./logs.ts";
import { logsPane } from "./logsPane.ts";
import { backgroundLine, memoryLine, windowName } from "./model.ts";
import { propsPane } from "./props.ts";
import { saveReport } from "./saveReport.ts";
import { hint, placeOf, sameTarget, type SourceTarget } from "./source.ts";
import { sourcePane } from "./sourcePane.ts";
import { createSourceStore } from "./sourceStore.ts";
import { createStore } from "./store.ts";
import style from "./style.css";
import { treePane } from "./tree.ts";

/** How often the tree is fetched again, to follow the app as it changes. */
const REFRESH_EVERY = 1000;

type Tab = "Layout" | "Source" | "Logs" | "Data" | "Bus";
const TABS: { tab: Tab; icon: string }[] = [
  { tab: "Layout", icon: "list-tree" },
  { tab: "Source", icon: "file-code" },
  { tab: "Logs", icon: "scroll-text" },
  { tab: "Data", icon: "database" },
  { tab: "Bus", icon: "arrow-left-right" },
];

const s = createStore();
const logs = createLogStore();
const data = createDataStore();
const bus = createBusStore();
const source = createSourceStore();

/** What the window does by name, set once it's built: a function, so it
 * follows the tab shown. */
let actions = (): AppAction[] => [];

const win = await openWindow({ title: "Inspector", width: 900, height: 600, style, menu: [{ action: "find" }], actions: () => actions() }, () => {
  const [tab, setTab] = signal<Tab>("Layout");
  const timer = setInterval(() => {
    void s.refresh();
    // Counts change as any type's documents come and go.
    if (tab() === "Data") data.reload();
  }, REFRESH_EVERY);
  void s.refresh();
  const chosen = () => s.windows().find((w) => w.window === s.window());
  // Logs are followed while their tab shows, for the chosen window's app.
  const logApp = memo(() => (tab() === "Logs" ? appOf(chosen()) : undefined));
  effect(() => logs.watch(logApp()));
  // And the database, while the Data tab shows.
  const dataApp = memo(() => (tab() === "Data" ? appOf(chosen()) : undefined));
  effect(() => data.watch(dataApp()));
  // And its bus traffic, while the Bus tab shows.
  const busApp = memo(() => (tab() === "Bus" ? appOf(chosen()) : undefined));
  effect(() => bus.watch(busApp()));
  // And its source, and where the chosen node was made, while the Source tab shows.
  const sourceOf = memo(
    (): SourceTarget | undefined =>
      tab() === "Source" ? { window: s.window(), dev: s.canSave(), node: s.selected(), place: placeOf(s.node()) } : undefined,
    sameTarget,
  );
  effect(() => source.watch(sourceOf()));
  // The chosen node is boxed on screen, to find it in the app's window.
  effect(() => s.highlight(s.window(), s.selected()));
  // Fetching stops when the window closes, with its effects.
  onCleanup(() => {
    clearInterval(timer);
    logs.watch(undefined);
    data.watch(undefined);
    bus.watch(undefined);
    s.highlight(undefined, undefined);
  });
  // Two tabs have a search, there while they have something to list.
  const logSearch = textControl();
  const busSearch = textControl();
  actions = () =>
    tab() === "Bus"
      ? [findAction(busSearch, "Find Message", { enabled: noBusReason(chosen()) === "" })]
      : [findAction(logSearch, "Find in Logs", { enabled: tab() === "Logs" && noLogsReason(chosen()) === "" })];
  const icons = iconPicker(s);
  const memory = () => memoryLine(chosen()?.memory);
  const background = () => backgroundLine(s.background());
  return vstack(
    { grow: 1 },
    toolbar(
      { gap: 8, padding: [6, 10], align: "center" },
      select({
        icon: "app-window",
        options: () => s.windows().map(windowName),
        value: () => {
          const w = s.windows().find((x) => x.window === s.window());
          return w ? windowName(w) : "No windows";
        },
        onChange: (name) => s.chooseWindow(s.windows().find((w) => windowName(w) === name)?.window),
        w: 340,
      }),
      button({
        icon: () => (s.picking() ? "x" : "mouse-pointer-click"),
        label: () => (s.picking() ? "Cancel pick" : "Pick"),
        onClick: s.togglePick,
      }),
      button({
        icon: "refresh-cw",
        label: "Refresh",
        onClick: () => {
          void s.refresh();
          // A logs stream that ended (session restarted, say) starts again.
          logs.watch(logApp());
          data.refresh();
          bus.watch(busApp());
          source.reload();
        },
      }),
      hstack({ grow: 1 }),
      // Only with devd there to save through; a click while one runs is ignored.
      button({
        icon: "file-search",
        label: "Preview",
        hidden: () => !s.canSave() || tab() !== "Layout",
        onClick: () => void s.save(true),
      }),
      button({
        icon: "save",
        label: () => (s.saving() ? "Saving…" : "Save"),
        hidden: () => !s.canSave() || tab() !== "Layout",
        onClick: () => void s.save(false),
      }),
      button({ icon: "undo-2", label: "Reset all", hidden: () => tab() !== "Layout", onClick: () => void s.resetAll() }),
    ),
    // The tabs get a row of their own: with the window's tools beside them the
    // toolbar was wider than the window.
    hstack(
      { gap: 8, padding: [6, 10] },
      ...TABS.map(({ tab: t, icon }) =>
        button({ icon, label: t, text_color: () => (tab() === t ? "$accent" : "$text"), onClick: () => setTab(t) }),
      ),
    ),
    split({ ratio: 0.45, grow: 1, hidden: () => tab() !== "Layout" }, treePane(s), propsPane(s, icons.open)),
    vstack({ hidden: () => tab() !== "Layout" }, saveReport(s)),
    vstack({ grow: 1, hidden: () => tab() !== "Source" }, sourcePane(source, () => (chosen() ? "" : "No other windows are open."), () => hint(s.node()))),
    vstack({ grow: 1, hidden: () => tab() !== "Logs" }, logsPane(logs, () => noLogsReason(chosen()), logSearch)),
    vstack({ grow: 1, hidden: () => tab() !== "Data" }, dataPane(data, () => noDataReason(chosen()))),
    vstack({ grow: 1, hidden: () => tab() !== "Bus" }, busPane(bus, () => noBusReason(chosen()), busSearch)),
    // What the chosen window takes in the compositor, fetched with the tree.
    hstack(
      { padding: [4, 10], hidden: () => memory() === "" },
      label({ text: () => `In the compositor: ${memory()}`, size: 12, color: "$muted", truncate: true, grow: 1 }),
    ),
    // The desktop background is no window's, so it has a line of its own.
    hstack(
      { padding: [4, 10], hidden: () => background() === "" },
      label({ text: () => `Desktop background: ${background()}`, size: 12, color: "$muted", truncate: true, grow: 1 }),
    ),
    icons.view,
  );
});
s.setOwn(win.id);
