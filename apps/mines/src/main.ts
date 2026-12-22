// Mines: a minesweeper-style game. Open every cell that hides no mine, working
// out where they are from the numbers (board.ts). The board hears the pointer as
// one node and asks its topology which cell that's on, so any shape of board
// works the same; the keys move a cursor over it (cursor.ts). The game in
// progress, its time and each size's statistics are kept in the database (store.ts).

import {
  type AppAction,
  button,
  dialog,
  each,
  effect,
  group,
  hstack,
  icon,
  type KeyEvent,
  label,
  layers,
  memo,
  openWindow,
  path,
  rect,
  scroll,
  signal,
  stored,
  toolbar,
  type TrackEvent,
  vstack,
} from "@idealos/sdk";

import { closedRound, look, minesLeft, status } from "./board.ts";
import { keyAction } from "./cursor.ts";
import { CONTROLS, RULES } from "./howto.ts";
import { MODES, sizeText } from "./modes.ts";
import { newGameDialog } from "./newgame.ts";
import { keyOf, keyText, type Stats, timeText, winRate } from "./stats.ts";
import { newSeed, openStore } from "./store.ts";
import style from "./style.css";
import { place } from "./table.ts";

/** The toolbar's height, taken from the window to leave the board. */
const BAR = 44;

const store = await openStore();
const { session, dispatch, stats, problem, time } = store;
const [area, setArea] = signal({ width: 900, height: 620 - BAR });
const [showStats, setShowStats] = signal(false);
const [showHelp, setShowHelp] = signal(false);
/** The cell the pointer is held on. */
const [held, setHeld] = signal<number | null>(null);

const now = () => status(session().board);
const current = (): Stats | undefined => stats().find((x) => keyText(x) === keyText(keyOf(session())));

/** The mode and size `s` is for, by name. */
function nameOf(s: Stats): string {
  const mode = MODES.find((m) => m.id === s.mode);
  const size = s.size === "custom" ? "Custom" : (mode?.sizes.find((x) => x.id === s.size)?.name ?? s.size);
  return `${mode?.name ?? s.mode}, ${size}`;
}

/** The statistics in the menu's order of modes and sizes. */
function ordered(): Stats[] {
  const all = MODES.flatMap((m) => [...m.sizes.map((s) => s.id), "custom"].map((size) => keyText({ mode: m.id, size })));
  const rank = (s: Stats) => (all.includes(keyText(s)) ? all.indexOf(keyText(s)) : all.length);
  return [...stats()].sort((a, b) => rank(a) - rank(b));
}

const again = () => dispatch({ type: "new", seed: newSeed() });

const NO_UNDO = "Turn Off Undo";
const ALLOW_UNDO = "Turn On Undo";

/** What the game does, by name: set once the window is built. */
let actions: () => AppAction[] = () => [];
const MENU = ["new-document", "mines.again", "mines.hint", "mines.undo", "mines.help"].map((action) => ({ action }));

const win = await openWindow(
  {
    title: "Mines",
    width: 900,
    height: 620,
    style,
    menu: MENU,
    actions: () => actions(),
    onHidden: () => store.pause(true),
    onShown: () => store.pause(false),
    // Hold on until the time is saved.
    onClose: () => {
      void store.flush().then(() => win.close());
      return false;
    },
  },
  () => {
    const setting = stored("mines.undo", (v) => v !== false);
    const undoOn = setting.value;
    const undo = () => dispatch({ type: "undo" });
    const canUndo = () => undoOn() && session().past.length > 0;
    const canRedo = () => undoOn() && session().future.length > 0;

    const chooser = newGameDialog((choice) => dispatch({ type: "new", seed: newSeed(), ...choice }));
    const openNewGame = () => chooser.open(session().game);
    actions = () => [
      { id: "new-document", label: "New Game", run: openNewGame },
      { id: "undo", enabled: canUndo(), run: undo },
      { id: "redo", enabled: canRedo(), run: () => dispatch({ type: "redo" }) },
      { id: "mines.again", label: "Another Game", run: again },
      { id: "mines.flag", label: "Flag", run: () => dispatch({ type: "flagCursor" }) },
      { id: "mines.hint", label: "Hint", enabled: now() === "playing", run: () => dispatch({ type: "hint" }) },
      { id: "mines.undo", label: undoOn() ? NO_UNDO : ALLOW_UNDO, run: () => setting.save(!undoOn()) },
      { id: "mines.help", label: "How to Play", run: () => setShowHelp(true) },
    ];

    const onKey = (e: KeyEvent) => {
      const a = keyAction(e);
      if (a) dispatch(a);
    };

    const face = () => (now() === "won" ? "party-popper" : now() === "lost" ? "frown" : "smile");
    const said = () => {
      if (problem()) return `Not saved: ${problem()}`;
      if (now() === "lost") return undoOn() ? "That was a mine. Undo, or start again." : "That was a mine.";
      const { game, board, hint } = session();
      if (hint === "none") return "Nothing can be told for certain here: it takes a guess.";
      if (hint) return hint.mine ? "The cell in red is a mine." : "The cell in green is safe to open.";
      const guess = game.noGuess && board.field && !board.field.sure ? " · may need a guess" : "";
      return `${game.size.name} ${game.seed}${guess}`;
    };
    const bar = toolbar(
      { h: BAR, gap: 8, padding: [6, 10], align: "center" },
      button({ icon: "plus", label: "New Game", onClick: openNewGame }),
      button({ icon: face, label: "Again", onClick: again }),
      button({ icon: "undo-2", label: "Undo", hidden: () => !undoOn(), onClick: undo }),
      button({ icon: "lightbulb", label: "Hint", onClick: () => dispatch({ type: "hint" }) }),
      button({ icon: "trophy", label: "Stats", onClick: () => setShowStats(true) }),
      button({ icon: "circle-help", label: "How to Play", onClick: () => setShowHelp(true) }),
      label({ grow: 1, align: "right", truncate: true, color: () => (problem() ? "$danger" : "$muted"), text: said }),
      icon({ name: "bomb", size: 16 }),
      label({ class: "count", w: 34, text: () => String(minesLeft(session().game, session().board)) }),
      icon({ name: "timer", size: 16 }),
      label({ class: "count", w: 52, text: () => timeText(time()) }),
    );

    const topology = () => session().game.topology;
    const at = memo(() => place(topology(), area()));
    const cells = memo(() => Array.from({ length: topology().count }, (_, cell) => cell));
    /** Where a cell's box is, on the board. */
    const x = (cell: number) => topology().at(cell).x * at().cell;
    const y = (cell: number) => topology().at(cell).y * at().cell;

    /** The cells that look pressed: the one held, or the ones a chord would open. */
    const pressed = memo<ReadonlySet<number>>(() => {
      const cell = held();
      if (cell === null || now() === "won" || now() === "lost") return new Set();
      const { game, board } = session();
      return new Set(board.open[cell] ? closedRound(game, board, cell) : board.flags[cell] > 0 ? [] : [cell]);
    });

    const ground = (cell: number): string => {
      const l = look(session().board, cell);
      if (l === "exploded") return "exploded";
      if (l === "empty" || l === "number" || l === "mine") return "sunk";
      return pressed().has(cell) ? "held" : "closed";
    };
    const grounds = layers(cells, String, (c) => {
      const cell = c();
      // A little gap between cells. (The shape of the board may change under a
      // cell on its way out.)
      return rect({ x: () => x(cell) + 1, y: () => y(cell) + 1, w: () => at().cell - 2, h: () => at().cell - 2, class: () => ground(cell) });
    });

    // What's on the cells: only those with something to show have a node.
    const marks = memo(() => {
      const { board } = session();
      return cells().flatMap((cell) => {
        const l = look(board, cell);
        return l === "closed" || l === "empty" ? [] : [{ cell, look: l, n: l === "number" ? board.field!.numbers[cell] : 0 }];
      });
    });
    const ICONS: Record<string, [name: string, color: string]> = {
      flag: ["flag", "$flag"],
      wrong: ["x", "$flag"],
      mine: ["bomb", "$mine"],
      exploded: ["bomb", "#ffffff"],
    };
    const contents = layers(
      marks,
      (m) => `${m.cell}:${m.look}:${m.n}`,
      (m) => {
        const { cell, look: l, n } = m();
        const size = () => Math.round(at().cell * 0.56);
        const box = { x: () => x(cell), y: () => y(cell), w: () => at().cell, h: () => at().cell, align: "center", justify: "center" } as const;
        const shown = ICONS[l];
        return vstack(box, shown ? icon({ name: shown[0], size, color: shown[1] }) : label({ text: String(n), size, class: `n${Math.min(n, 8)}` }));
      },
    );

    // Outlines round a cell: paths, which are drawn over the cells.
    const outline = (cell: () => number | null, stroke: string | (() => string)) =>
      path({
        hidden: () => cell() === null,
        x: () => x(cell() ?? 0),
        y: () => y(cell() ?? 0),
        w: () => at().cell,
        h: () => at().cell,
        d: () => {
          const s = at().cell - 1.5;
          return `M1.5 1.5H${s}V${s}H1.5Z`;
        },
        fill: "none",
        stroke,
        stroke_width: 3,
      });
    const hinted = () => {
      const { hint } = session();
      return hint === "none" ? null : hint;
    };
    const hint = outline(() => hinted()?.cell ?? null, () => (hinted()?.mine ? "$flag" : "$safe"));
    const cursor = outline(() => session().cursor, "$accent");

    const cellAt = (e: { x: number; y: number }) => topology().cellAt(e.x / at().cell, e.y / at().cell);
    let from: number | null = null;
    const onTrack = (e: TrackEvent) => {
      const cell = cellAt(e);
      if (e.phase === "start") from = cell;
      // Dragged off the cell it was pressed on, it isn't a click.
      const on = cell !== null && cell === from ? cell : null;
      setHeld(e.phase === "start" || e.phase === "move" ? on : null);
      if (e.phase === "end" && on !== null) dispatch({ type: "press", cell: on });
    };
    const onSecondaryClick = (e: { x: number; y: number }) => {
      const cell = cellAt(e);
      if (cell !== null) dispatch({ type: "flag", cell });
    };
    const board = group(
      {
        x: () => at().x,
        y: () => at().y,
        w: () => topology().width * at().cell,
        h: () => topology().height * at().cell,
        onTrack,
        onSecondaryClick,
        onKey,
        focusable: true,
      },
      grounds,
      contents,
      hint,
      cursor,
    );

    const done = dialog(
      { hidden: () => now() !== "won", gap: 14, padding: 22, w: 340 },
      label({ text: "All clear!", size: 22, weight: "bold" }),
      label({
        text: () => {
          const { size } = session().game;
          return `${size.name} (${sizeText(size)}) in ${timeText(time())}${session().assisted ? ", with help" : ""}.`;
        },
      }),
      label({
        color: "$muted",
        text: () => {
          const s = current();
          if (!s) return "";
          const best = s.best > 0 ? `Best ${timeText(s.best)} · ` : "";
          return `${best}${s.won} of ${s.played} won · ${s.streak} in a row`;
        },
      }),
      hstack(
        { gap: 8, justify: "end" },
        button({ label: "New Game…", onClick: openNewGame }),
        button({ label: "Play Again", class: "primary", onClick: again }),
      ),
    );

    // A row of the statistics table: the size, then its numbers, right-aligned.
    const COLUMNS = ["Played", "Won", "Win rate", "With help", "Best time", "Streak", "Best streak"];
    const row = (name: () => string, values: () => string[], weight: "normal" | "bold" = "normal") =>
      hstack(
        { gap: 8 },
        label({ text: name, w: 160, truncate: true, weight }),
        ...COLUMNS.map((_, i) => label({ text: () => values()[i] ?? "", w: 78, align: "right", weight })),
      );
    const statsDialog = dialog(
      { hidden: () => !showStats(), gap: 10, padding: 22, w: 810, onCancel: () => setShowStats(false) },
      label({ text: "Statistics", size: 20, weight: "bold" }),
      label({ hidden: () => stats().length > 0, color: "$muted", text: "No games played yet." }),
      vstack(
        { hidden: () => stats().length === 0, gap: 6 },
        row(() => "Size", () => COLUMNS, "bold"),
        each(
          ordered,
          keyText,
          (s) =>
            row(
              () => nameOf(s()),
              () => [s().played, s().won, winRate(s()), s().assisted, s().best > 0 ? timeText(s().best) : "–", s().streak, s().bestStreak].map(String),
            ),
          { gap: 6 },
        ),
      ),
      hstack({ justify: "end" }, button({ label: "Done", class: "primary", onClick: () => setShowStats(false) })),
    );

    const paragraphs = (texts: readonly string[]) => texts.map((text) => label({ text }));
    const helpDialog = dialog(
      { hidden: () => !showHelp(), gap: 12, padding: 22, w: 560, onCancel: () => setShowHelp(false) },
      label({ text: "How to play Mines", size: 20, weight: "bold" }),
      scroll(
        { h: 380, gap: 10, padding: [0, 18, 0, 0] },
        ...paragraphs(RULES),
        label({ text: "Playing", weight: "bold" }),
        ...paragraphs(CONTROLS),
      ),
      hstack({ justify: "end" }, button({ label: "Done", class: "primary", onClick: () => setShowHelp(false) })),
    );

    return vstack({ grow: 1, onKey }, bar, vstack({ grow: 1, class: "board" }, group({ grow: 1, clip: true }, board)), done, statsDialog, helpDialog, chooser.node);
  },
);

// The board has the window less the toolbar, following resizes.
effect(() => {
  const { width, height } = win.size();
  setArea({ width, height: Math.max(0, height - BAR) });
});
