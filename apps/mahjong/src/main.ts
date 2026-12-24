// Mahjong: tile solitaire. Tiles are stacked in a layout; take them away in
// matching pairs of free tiles (board.ts) until the table is clear. Each tile is
// an image node showing one of the app's 42 pictures, one per kind, so the
// compositor decodes and uploads each once however many tiles show it. Click a
// free tile, then its match, or drag one onto the other; the keys do the same
// (cursor.ts). The game in progress and each layout's statistics are kept in
// the database (store.ts).

import {
  type AppAction,
  type KeyEvent,
  asset,
  button,
  countText,
  dialog,
  each,
  effect,
  group,
  hstack,
  image,
  label,
  layers,
  openWindow,
  path,
  scroll,
  signal,
  sound,
  stored,
  toolbar,
  vstack,
} from "@idealos/sdk";

import { available, tilesLeft, won } from "./board.ts";
import { keyAction } from "./cursor.ts";
import { CONTROLS, RULES } from "./howto.ts";
import { LAYOUTS } from "./layouts.ts";
import { newGameDialog } from "./newgame.ts";
import { SOUNDS, soundOf } from "./sounds.ts";
import { type Stats, winRate } from "./stats.ts";
import type { Action } from "./session.ts";
import { newSeed, openStore } from "./store.ts";
import style from "./style.css";
import { type Box, layOut, roundedBox, type TileSpot } from "./table.ts";
import { tileFile } from "./tiles.ts";

/** The toolbar's height, taken from the window to leave the table. */
const BAR = 44;

const store = await openStore();
const { session, stats, problem } = store;
/** Whether matches make sounds, and changing it: from the window's setting. */
let soundsOn: () => boolean = () => false;
let setSoundsOn: (on: boolean) => void = () => {};
const dispatch = (a: Action) => {
  const before = session();
  store.dispatch(a);
  const name = soundOf(before, session(), a);
  // A machine with no sound plays on in silence.
  if (name && soundsOn()) sound.play(SOUNDS[name]).catch(() => {});
};
const [area, setArea] = signal({ width: 1100, height: 700 - BAR });
const [showStats, setShowStats] = signal(false);
/** The tile under the pointer. */
const [hovered, setHovered] = signal<number | null>(null);
const [showHelp, setShowHelp] = signal(false);

/** This layout's statistics. */
const current = (): Stats | undefined => stats().find((x) => x.layout === session().layout.id);

/** The statistics in the menu's order of layouts. */
const ordered = (): Stats[] => {
  const rank = (s: Stats) => {
    const i = LAYOUTS.findIndex((l) => l.id === s.layout);
    return i < 0 ? LAYOUTS.length : i;
  };
  return [...stats()].sort((a, b) => rank(a) - rank(b));
};

const MUTE = "Turn Off Sounds";
const UNMUTE = "Turn On Sounds";

/** What the game does, by name: set once the window is built. */
let actions: () => AppAction[] = () => [];
const MENU = ["new-document", "mahjong.restart", "mahjong.hint", "mahjong.shuffle", "mahjong.sounds", "mahjong.help"].map((action) => ({ action }));

const win = await openWindow({ title: "Mahjong", width: 1100, height: 700, style, menu: MENU, actions: () => actions() }, () => {
  const setting = stored("mahjong.sounds", (v) => v !== false);
  const [chosen, setChosen] = signal<boolean | null>(null);
  soundsOn = () => chosen() ?? setting.value();
  setSoundsOn = (on) => {
    setChosen(on);
    setting.save(on);
  };
  const table = () => {
    const s = session();
    return layOut(s.layout, s.board, area(), s.selected, s.hint, s.cursor, hovered());
  };
  const onKey = (e: KeyEvent) => {
    const a = keyAction(e);
    if (a) dispatch(a);
  };
  const chooser = newGameDialog((layout) => dispatch({ type: "new", seed: newSeed(), layout }));
  const openNewGame = () => chooser.open(session().layout);
  actions = () => [
    { id: "new-document", label: "New Game", run: openNewGame },
    { id: "undo", enabled: session().past.length > 0, run: () => dispatch({ type: "undo" }) },
    { id: "redo", enabled: session().future.length > 0, run: () => dispatch({ type: "redo" }) },
    { id: "mahjong.restart", label: "Restart", run: () => dispatch({ type: "restart" }) },
    { id: "mahjong.hint", label: "Hint", run: () => dispatch({ type: "hint" }) },
    { id: "mahjong.shuffle", label: "Shuffle", run: () => dispatch({ type: "shuffle" }) },
    { id: "mahjong.sounds", label: soundsOn() ? MUTE : UNMUTE, run: () => setSoundsOn(!soundsOn()) },
    { id: "mahjong.help", label: "How to Play", run: () => setShowHelp(true) },
  ];
  const isWon = () => won(session().board);
  const pairsFree = () => available(session().layout, session().board).length;
  const stuck = () => !isWon() && pairsFree() === 0;

  const bar = toolbar(
    { h: BAR, gap: 8, padding: [6, 10], align: "center" },
    button({ icon: "plus", label: "New Game", onClick: openNewGame }),
    button({ label: "Restart", onClick: () => dispatch({ type: "restart" }) }),
    button({ icon: "undo-2", label: "Undo", onClick: () => dispatch({ type: "undo" }) }),
    button({ icon: "redo-2", label: "Redo", onClick: () => dispatch({ type: "redo" }) }),
    button({ icon: "lightbulb", label: "Hint", onClick: () => dispatch({ type: "hint" }) }),
    button({ icon: "shuffle", label: "Shuffle", onClick: () => dispatch({ type: "shuffle" }) }),
    button({ icon: "trophy", label: "Stats", onClick: () => setShowStats(true) }),
    button({ icon: "circle-help", label: "How to Play", onClick: () => setShowHelp(true) }),
    label({
      grow: 1,
      align: "right",
      truncate: true,
      color: () => (problem() ? "$danger" : "$muted"),
      text: () => {
        if (problem()) return `Not saved: ${problem()}`;
        const s = session();
        return `${s.layout.name} ${s.seed} · ${countText(tilesLeft(s.board), "tile", "tiles")} left · ${countText(pairsFree(), "pair", "pairs")} free`;
      },
    }),
  );

  const tile = (t: () => TileSpot & { w: number; h: number }) =>
    image({
      class: "tile",
      blob: () => asset(tileFile(t().kind)),
      x: () => t().x,
      y: () => t().y,
      w: () => t().w,
      h: () => t().h,
      // A free tile can be dragged onto its match.
      drag: () => (t().free ? { group: `tile${t().spot}`, rank: 0 } : null),
      dropTarget: () => String(t().spot),
      onClick: () => dispatch({ type: "tile", spot: t().spot }),
      onHover: (over) => setHovered((h) => (over ? t().spot : h === t().spot ? null : h)),
      onDragDrop: (to) => dispatch({ type: "drag", spot: t().spot, to: to === null ? null : Number(to) }),
    });

  const tiles = layers(
    () => {
      const t = table();
      return t.tiles.map((x) => ({ ...x, w: t.imageW, h: t.imageH }));
    },
    (x) => String(x.spot),
    tile,
  );

  // Outlines over the faces. They're paths, as a window draws its rects under
  // its images and its paths over them; they hear no clicks, so those reach the tiles.
  const outline = (box: () => Box | null | undefined, fill: string, border: string, width: number) =>
    path({
      hidden: () => !box(),
      x: () => box()?.x ?? 0,
      y: () => box()?.y ?? 0,
      w: () => box()?.w ?? 0,
      h: () => box()?.h ?? 0,
      d: () => roundedBox(box(), Math.round(table().w * 0.1), width),
      fill,
      stroke: border,
      stroke_width: width,
    });
  const highlights = group(
    {},
    outline(() => table().hovered, "#ffd54a1c", "#f5b82e", 3),
    outline(() => table().hint[0], "#4fc3f733", "#29b6f6", 3),
    outline(() => table().hint[1], "#4fc3f733", "#29b6f6", 3),
    outline(() => table().selected, "#ffd54a40", "#ffb300", 3),
    outline(() => table().cursor, "none", "#ffffff", 3),
  );

  const done = dialog(
    { hidden: () => !isWon(), gap: 14, padding: 22, w: 340 },
    label({ text: "Cleared!", size: 22, weight: "bold" }),
    label({
      text: () => {
        const s = session();
        const shuffles = s.board.shuffles;
        return `${s.layout.name} game ${s.seed}, ${shuffles === 0 ? "without a shuffle" : `with ${countText(shuffles, "shuffle", "shuffles")}`}.`;
      },
    }),
    label({
      color: "$muted",
      text: () => {
        const s = current();
        return s ? `${s.won} of ${s.played} won · ${s.streak} in a row` : "";
      },
    }),
    hstack(
      { gap: 8, justify: "end" },
      button({ label: "Undo", onClick: () => dispatch({ type: "undo" }) }),
      button({ label: "New Game…", onClick: openNewGame }),
      button({ label: "Play Again", class: "primary", onClick: () => dispatch({ type: "new", seed: newSeed() }) }),
    ),
  );

  const noMoves = dialog(
    { hidden: () => !stuck(), gap: 14, padding: 22, w: 380 },
    label({ text: "No pairs left", size: 20, weight: "bold" }),
    label({
      text: () =>
        session().noShuffle
          ? "No shuffle can clear the tiles left: some lie on their only matches. Undo a few pairs, or start again."
          : "None of the free tiles match. Shuffle the tiles left, undo, or start again.",
    }),
    hstack(
      { gap: 8, justify: "end" },
      button({ label: "Undo", onClick: () => dispatch({ type: "undo" }) }),
      button({ label: "New Game…", onClick: openNewGame }),
      button({ label: "Shuffle", class: "primary", hidden: () => session().noShuffle, onClick: () => dispatch({ type: "shuffle" }) }),
    ),
  );

  // A row of the statistics table: the layout, then its numbers, right-aligned.
  const COLUMNS = ["Played", "Won", "Win rate", "No shuffle", "Streak", "Best streak"];
  const row = (name: () => string, cells: () => string[], weight: "normal" | "bold" = "normal") =>
    hstack(
      { gap: 8 },
      label({ text: name, w: 140, truncate: true, weight }),
      ...COLUMNS.map((_, i) => label({ text: () => cells()[i] ?? "", w: 80, align: "right", weight })),
    );
  const statsDialog = dialog(
    { hidden: () => !showStats(), gap: 10, padding: 22, w: 700, onCancel: () => setShowStats(false) },
    label({ text: "Statistics", size: 20, weight: "bold" }),
    label({ hidden: () => stats().length > 0, color: "$muted", text: "No games played yet." }),
    vstack(
      { hidden: () => stats().length === 0, gap: 6 },
      row(() => "Layout", () => COLUMNS, "bold"),
      each(
        ordered,
        (s) => s.layout,
        (s) =>
          row(
            () => LAYOUTS.find((l) => l.id === s().layout)?.name ?? s().layout,
            () => [s().played, s().won, winRate(s()), s().clean, s().streak, s().bestStreak].map(String),
          ),
        { gap: 6 },
      ),
    ),
    hstack({ justify: "end" }, button({ label: "Done", class: "primary", onClick: () => setShowStats(false) })),
  );

  const paragraphs = (texts: readonly string[]) => texts.map((text) => label({ text }));
  const helpDialog = dialog(
    { hidden: () => !showHelp(), gap: 12, padding: 22, w: 560, onCancel: () => setShowHelp(false) },
    label({ text: "How to play Mahjong", size: 20, weight: "bold" }),
    scroll(
      { h: 380, gap: 10, padding: [0, 18, 0, 0] },
      ...paragraphs(RULES),
      label({ text: "Taking tiles", weight: "bold" }),
      ...paragraphs(CONTROLS),
    ),
    hstack({ justify: "end" }, button({ label: "Done", class: "primary", onClick: () => setShowHelp(false) })),
  );

  return vstack(
    { grow: 1, onKey },
    bar,
    // A Tab stop, so the keyboard can get back to the table from the toolbar.
    // The felt is the stack's background, so it fills the window by layout and
    // not from `area`, which hears of a resize a moment after it.
    vstack({ grow: 1, class: "felt" }, group({ grow: 1, clip: true, onKey, focusable: true }, tiles, highlights)),
    done,
    noMoves,
    statsDialog,
    helpDialog,
    chooser.node,
  );
});

// The table is the window less the toolbar, following resizes.
effect(() => {
  const { width, height } = win.size();
  setArea({ width, height: Math.max(0, height - BAR) });
});
