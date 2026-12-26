// Mines: a minesweeper-style game. Open every cell that hides no mine, working
// out where they are from the numbers (board.ts). The board hears the pointer as
// one node and asks its topology which cell that's on, so any shape of board
// works the same; the keys move a cursor over it (cursor.ts). The game in
// progress, its time and each size's statistics are kept in the database (store.ts).

import {
  type AppAction,
  asset,
  button,
  countText,
  dialog,
  each,
  effect,
  group,
  hstack,
  icon,
  image,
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

import { amount, closedRound, type Look, look, minesLeft, status } from "./board.ts";
import { keyAction } from "./cursor.ts";
import { type Day, dayText } from "./daily.ts";
import { CREATURES, creatureFile, fright, nextLevel, START, stillOut, TEA_FILE, TOP } from "./garden.ts";
import { CONTROLS, GARDEN, RULES } from "./howto.ts";
import { blockLines } from "./liars.ts";
import { daily, MODES, sizeText } from "./modes.ts";
import { type Choice, newGameDialog } from "./newgame.ts";
import { dayOf, keyOf, keyText, runOfDays, type Stats, timeText, winRate } from "./stats.ts";
import { newSeed, openStore } from "./store.ts";
import style from "./style.css";
import { cellUnder, follow, framed, place, stripOf, type Tile, tiles } from "./table.ts";
import { type Point, wrap } from "./topology.ts";

/** The toolbar's height, taken from the window to leave the board. */
const BAR = 44;
/** In Night Garden, the heights of the strip that says how you stand, and of the
 * one that says who's still out. */
const YOU_BAR = 40;
const WHO_BAR = 44;
/** A heart, in a box 24 by 24. */
const HEART = "M12 21C5 15.5 2 12 2 8.2 2 5.3 4.2 3 7 3c2 0 3.8 1.1 5 3 1.2-1.9 3-3 5-3 2.8 0 5 2.3 5 5.2C22 12 19 15.5 12 21Z";

const store = await openStore();
const { session, dispatch, stats, problem, time } = store;
const [area, setArea] = signal({ width: 900, height: 620 - BAR });
const [showStats, setShowStats] = signal(false);
const [showHelp, setShowHelp] = signal(false);
/** The cell the pointer is held on. */
const [held, setHeld] = signal<number | null>(null);

/** What's out, in Night Garden. */
const night = memo(() => session().game.size.night ?? null);
/** Whether a number in each block lies. */
const lies = () => session().game.mode.lies === true;
const now = () => status(session().board);
const current = (): Stats | undefined => stats().find((x) => keyText(x) === keyText(keyOf(session())));

/** The mode and size `s` is for, by name. */
function nameOf(s: Stats): string {
  const mode = MODES.find((m) => m.id === s.mode);
  if (mode?.daily) return mode.name;
  const size = s.size === "custom" ? "Custom" : (mode?.sizes.find((x) => x.id === s.size)?.name ?? s.size);
  return `${mode?.name ?? s.mode}, ${size}`;
}

/** The statistics in the menu's order of modes and sizes. */
function ordered(): Stats[] {
  const all = MODES.flatMap((m) => [...m.sizes.map((s) => s.id), ...(m.fixed ? [] : ["custom"])].map((size) => keyText({ mode: m.id, size })));
  const rank = (s: Stats) => (all.includes(keyText(s)) ? all.indexOf(keyText(s)) : all.length);
  return [...stats()].sort((a, b) => rank(a) - rank(b));
}

const today = () => Temporal.Now.plainDateISO().toString();
const dailyStats = () => stats().find((s) => s.mode === daily.id);

/** Deal what was chosen; of the daily puzzle, today's. */
function newGame(choice: Choice) {
  const { mode, size, noGuess, piles } = choice;
  const date = today();
  if (mode.daily) dispatch({ type: "daily", mode, date, practice: dayOf(dailyStats(), date) !== undefined });
  else dispatch({ type: "new", seed: newSeed(), mode, size, noGuess, piles });
}
const again = () => newGame(session().game);

/** How a day's puzzle went: "solved in 3:21". */
const wentText = (d: Day) => (d.won ? `solved in ${timeText(d.time)}${d.assisted ? " with help" : ""}` : "lost");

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

    const you = () => session().board.you ?? START;
    const canDrink = () => now() === "playing" && you().tea > 0 && you().hearts < you().mostHearts;
    const sip = () => dispatch({ type: "tea" });

    /** The cell being marked, in Night Garden, with the picker by it. */
    const [marking, setMarking] = signal<number | null>(null);
    const markable = (cell: number | null): cell is number => cell !== null && !session().board.open[cell] && now() !== "won" && now() !== "lost";
    const flagHere = () => {
      const { cursor } = session();
      if (night() && cursor !== null) setMarking(markable(cursor) ? cursor : null);
      else dispatch({ type: "flagCursor" });
    };
    const markAs = (level: number) => {
      dispatch({ type: "mark", cell: marking(), level });
      setMarking(null);
    };

    const chooser = newGameDialog(newGame, () => {
      const date = today();
      const done = dayOf(dailyStats(), date);
      return done ? `${dayText(date)}: ${wentText(done)}. Another try is practice.` : `${dayText(date)}: not finished yet.`;
    });
    const openNewGame = () => chooser.open(session().game);
    actions = () => [
      { id: "new-document", label: "New Game", run: openNewGame },
      { id: "undo", enabled: canUndo(), run: undo },
      { id: "redo", enabled: canRedo(), run: () => dispatch({ type: "redo" }) },
      { id: "mines.again", label: "Another Game", run: again },
      { id: "mines.flag", label: night() ? "Mark" : "Flag", run: flagHere },
      { id: "mines.hint", label: "Hint", enabled: now() === "playing" && !lies(), run: () => dispatch({ type: "hint" }) },
      { id: "mines.tea", label: "Drink Tea", enabled: canDrink(), run: sip },
      { id: "mines.undo", label: undoOn() ? NO_UNDO : ALLOW_UNDO, run: () => setting.save(!undoOn()) },
      { id: "mines.help", label: "How to Play", run: () => setShowHelp(true) },
    ];

    const onKey = (e: KeyEvent) => {
      if (night() && !e.mods.logo && !e.mods.ctrl && !e.mods.alt) {
        if (/^[0-8]$/.test(e.key)) return markAs(Number(e.key));
        if (e.key === "Escape") return setMarking(null);
      }
      if (keyAction(e)) setMarking(null);
      const a = keyAction(e);
      const { cursor } = session();
      if (a?.type === "cursor" && cursor !== null) setPan(follow(topology(), pan(), cursor, a.dir));
      if (a) dispatch(a);
    };

    const face = () => (now() === "won" ? "party-popper" : now() === "lost" ? "frown" : "smile");
    const said = () => {
      if (problem()) return `Not saved: ${problem()}`;
      if (night() && now() === "lost") return undoOn() ? "Out of hearts! Undo, or start again." : "You're out of hearts.";
      if (now() === "lost") return undoOn() ? "A mine! Undo, or start again." : "That was a mine.";
      const { game, board, hint, past } = session();
      const scare = past.length > 0 ? fright(past[past.length - 1], board) : null;
      if (scare) return scare;
      if (night() && hint) return hint === "none" ? "Nothing here is certain to be free." : "The cell in green costs you nothing.";
      if (hint === "none") return "Nothing is certain here: take a guess.";
      if (hint) return hint.mine ? (game.piles === null ? "The cell in red is a mine." : hint.count ? `The cell in red holds ${countText(hint.count, "mine", "mines")}.` : "The cell in red holds a mine, or more.") : "The cell in green is safe to open.";
      if (game.date !== null) {
        const day = `${session().practice ? "Practice" : "Daily"}, ${dayText(game.date)}`;
        return board.field ? day : `${day} · start in green`;
      }
      const guess = (game.noGuess || lies()) && !night() && board.field && !board.field.sure ? " · may need a guess" : "";
      return `${game.size.name} ${game.seed}${guess}`;
    };
    const bar = toolbar(
      { h: BAR, gap: 8, padding: [6, 10], align: "center" },
      button({ icon: "plus", label: "New Game", onClick: openNewGame }),
      button({ icon: face, label: "Again", onClick: again }),
      button({ icon: "undo-2", label: "Undo", hidden: () => !undoOn(), onClick: undo }),
      button({ icon: "lightbulb", label: "Hint", hidden: lies, onClick: () => dispatch({ type: "hint" }) }),
      button({ icon: "trophy", label: "Stats", onClick: () => setShowStats(true) }),
      button({ icon: "circle-help", label: "How to Play", onClick: () => setShowHelp(true) }),
      label({ grow: 1, align: "right", truncate: true, color: () => (problem() ? "$danger" : "$muted"), text: said }),
      icon({ name: "bomb", size: 16, hidden: () => night() !== null }),
      label({ class: "count", hidden: () => night() !== null, w: 34, text: () => String(minesLeft(session().game, session().board)) }),
      icon({ name: "timer", size: 16 }),
      label({ class: "count", w: 52, text: () => timeText(time()) }),
    );

    // Night Garden's strips: how you stand, and who's still out.
    const XP_BAR = 150;
    const next = () => nextLevel(night() ?? { counts: [], xp: [] }, you());
    const youBar = hstack(
      { h: YOU_BAR, gap: 14, padding: [0, 14], align: "center", class: "night", hidden: () => night() === null },
      label({ class: "night-title", text: () => `Level ${you().level}` }),
      hstack(
        { gap: 3, align: "center" },
        ...Array.from({ length: START.mostHearts + TOP - 1 }, (_, i) =>
          path({ w: 17, h: 17, view_box: [0, 0, 24, 24], d: HEART, hidden: () => i >= you().mostHearts, fill: () => (i < you().hearts ? "#ff7a8a" : "#4a5a68") }),
        ),
      ),
      group(
        { w: XP_BAR, h: 10 },
        rect({ x: 0, y: 0, w: XP_BAR, h: 10, class: "xp" }),
        rect({ x: 0, y: 0, w: () => Math.round(XP_BAR * Math.min(1, you().xp / (next() ?? 1))), h: 10, class: "xp-done" }),
      ),
      label({ class: "night-text", text: () => (next() === null ? "Top level" : `${you().xp} / ${next()} experience`) }),
      label({ grow: 1, text: "" }),
      button({ label: "Drink Tea", hidden: () => !canDrink(), onClick: sip }),
      hstack({ gap: 4, align: "center" }, image({ blob: asset(TEA_FILE), w: 26, h: 26 }), label({ class: "night-title", text: () => `× ${you().tea}` })),
      label({ class: "night-title", align: "right", text: () => `${minesLeft(session().game, session().board)} left` }),
    );
    const out = memo(() => {
      const n = night();
      return n ? stillOut(n, session().board) : [];
    });
    const whoBar = hstack(
      { h: WHO_BAR, padding: [0, 14], align: "center", class: "night", hidden: () => night() === null },
      ...CREATURES.map((name, i) =>
        hstack(
          { grow: 1, gap: 7, align: "center" },
          image({ blob: asset(creatureFile(i + 1)), w: 32, h: 32 }),
          vstack(
            { gap: 0 },
            label({ class: "night-text", weight: "bold", text: `${i + 1} ${name}` }),
            label({ class: "night-quiet", size: 12, text: () => (out()[i] ? `${out()[i]} out` : "all home") }),
          ),
        ),
      ),
    );

    const topology = () => session().game.topology;
    const at = memo(() => place(topology(), area()));
    const [pan, setPan] = signal<Point>({ x: 0, y: 0 });
    // Another game starts with the board as it comes.
    const game = memo(() => session().game);
    effect(() => {
      game();
      setPan({ x: 0, y: 0 });
      setMarking(null);
    });
    /** How big a cell's box is. */
    const w = () => topology().shape.w * at().cell;
    const h = () => topology().shape.h * at().cell;
    /** Whole pixels for what's `n` px at a cell's usual size, more on a bigger one. */
    const thick = (n: number) => Math.round(n * at().scale);
    /** A cell's edge as path data, `inset` px in from it. */
    const edge = (inset: number): string => {
      const { corners } = topology().shape;
      const s = at().cell;
      const square = [[0, 0], [1, 0], [1, 1], [0, 1]].map(([x, y]) => ({ x, y }));
      const [cx, cy] = [w() / 2, h() / 2];
      const k = 1 - (2 * inset) / s;
      return `M${(corners ?? square).map((p) => `${(cx + (p.x * s - cx) * k).toFixed(2)} ${(cy + (p.y * s - cy) * k).toFixed(2)}`).join("L")}Z`;
    };
    /** A place in cells from the frame's top left, in px on the board. */
    const px = (cells: number) => (cells + stripOf(topology())) * at().cell;

    /** The cells that look pressed: the one held, or the ones a chord would open. */
    const pressed = memo<ReadonlySet<number>>(() => {
      const cell = held();
      if (cell === null || now() === "won" || now() === "lost") return new Set();
      const { game, board } = session();
      return new Set(board.open[cell] ? closedRound(game, board, cell) : board.flags[cell] > 0 ? [] : [cell]);
    });

    const ground = (cell: number): string => {
      const l = look(session().board, cell);
      if (l === "exploded" || l === "doubt" || l === "liar") return l;
      // The creatures never found stay in their closed cells.
      if (l === "mine" && night()) return "closed";
      if (l !== "closed" && l !== "flag" && l !== "wrong") return "sunk";
      return pressed().has(cell) ? "held" : "closed";
    };
    const ICONS: Record<string, [name: string, color: string]> = {
      flag: ["flag", "$flag"],
      wrong: ["x", "$flag"],
      mine: ["bomb", "$mine"],
      exploded: ["bomb", "#ffffff"],
    };
    const FILLS: Record<string, [fill: string, stroke: string]> = {
      closed: ["linear-gradient(180deg, var(--closed), var(--closed-end))", "$closed-edge"],
      held: ["$closed-end", "$closed-edge"],
      sunk: ["$sunk", "$sunk-edge"],
      exploded: ["#e5484d", "#b42318"],
    };
    const cornered = () => topology().shape.corners !== null;
    const inside = memo(() => edge(1.5 * at().scale));
    type Box = { x: () => number; y: () => number; w: () => number; h: () => number; align: "center"; justify: "center" };
    /** What's on a cell in Night Garden: a mark, a number, or a picture, with the
     * number in its corner once the cell is open. */
    const inGarden = (l: Look, n: number, level: number, box: Box) => {
      const size = () => Math.round(at().cell * 0.52);
      if (l === "flag" || l === "wrong") return vstack(box, label({ text: String(n || "?"), size, class: "mark" }));
      if (l === "number") return vstack(box, label({ text: String(n), size, class: `g${Math.min(n, 8)}` }));
      const opened = l === "met" || l === "tea";
      const side = () => Math.round(at().cell * (opened ? 0.7 : 0.8));
      const file = l === "tea" ? TEA_FILE : creatureFile(level);
      return group(
        { x: box.x, y: box.y, w: box.w, h: box.h },
        image({ blob: asset(file), x: () => Math.round((at().cell - side()) / (opened ? 3.5 : 2)), y: () => Math.round((at().cell - side()) / (opened ? 3.5 : 2)), w: side, h: side }),
        vstack(
          { x: 0, y: 0, w: box.w, h: box.h, padding: () => [0, thick(3), thick(1), 0], align: "end", justify: "end" },
          label({ text: opened && n > 0 ? String(n) : "", size: () => Math.round(at().cell * 0.36), class: "corner" }),
        ),
      );
    };
    /** Some of the cells, as they look now. */
    const drawn = (which: () => readonly Tile[]) => {
      const grounds = layers(() => [...which()], (t) => `${cornered()}:${t.key}`, (t) => {
        const { cell } = t();
        const x = () => px(t().x);
        const y = () => px(t().y);
        if (cornered()) {
          return path({ x, y, w, h, d: inside, fill: () => FILLS[ground(cell)][0], stroke: () => FILLS[ground(cell)][1], stroke_width: 1 });
        }
        // A little gap between cells.
        return rect({ x: () => x() + thick(1), y: () => y() + thick(1), w: () => at().cell - 2 * thick(1), h: () => at().cell - 2 * thick(1), radius: () => thick(4), class: () => (night() ? `night-${ground(cell)}` : ground(cell)) });
      });
      // What's on the cells: only those with something to show have a node.
      const marks = memo(() => {
        const { board } = session();
        return which().flatMap((t) => {
          const l = look(board, t.cell);
          return l === "closed" || l === "empty" ? [] : [{ ...t, look: l, n: amount(board, t.cell), level: night() ? (board.field?.mines[t.cell] ?? 0) : null }];
        });
      });
      const contents = layers(
        marks,
        (m) => `${m.key}:${m.look}:${m.n}:${m.level}`,
        (m) => {
          const { look: l, n, level } = m();
          const size = () => Math.round(at().cell * 0.56);
          const box = { x: () => px(m().x), y: () => px(m().y), w, h, align: "center", justify: "center" } as const;
          if (level !== null) return inGarden(l, n, level, box);
          const shown = ICONS[l];
          if (l === "liar") {
            // What it said, and in the corner, the truth.
            const { game, board } = session();
            const truth = game.mode.number(game.topology, board.field?.mines ?? [], m().cell);
            return group(
              { x: box.x, y: box.y, w, h },
              vstack({ x: 0, y: 0, w, h, align: "center", justify: "center" }, label({ text: String(n), size: () => Math.round(at().cell * 0.5), class: "lie" })),
              vstack({ x: 0, y: 0, w, h, padding: () => [0, thick(3), thick(1), 0], align: "end", justify: "end" }, label({ text: String(truth), size: () => Math.round(at().cell * 0.34), class: "lie" })),
            );
          }
          if (!shown) return vstack(box, label({ text: String(n), size, class: `n${Math.min(n, 8)}` }));
          if (n < 2) return vstack(box, icon({ name: shown[0], size, color: shown[1] }));
          // Flags or mines, and how many.
          const small = () => Math.round(at().cell * 0.42);
          return hstack(box, icon({ name: shown[0], size: small, color: shown[1] }), label({ text: String(n), size: small, weight: "bold", color: shown[1] }));
        },
      );
      return [grounds, contents];
    };
    const drawing = memo(() => tiles(topology(), pan()));
    const cells = drawn(() => drawing().inside);
    const strip = group({ opacity: 0.5, hidden: () => topology().period === null }, ...drawn(() => drawing().strip));

    // The lines between a liar board's blocks.
    const blocks = path({
      hidden: () => !lies(),
      x: () => px(0),
      y: () => px(0),
      w: () => topology().width * at().cell,
      h: () => topology().height * at().cell,
      d: () => (lies() ? blockLines(topology(), at().cell) : ""),
      fill: "none",
      stroke: "$block",
      stroke_width: () => thick(2),
    });

    // Outlines round a cell: paths, which are drawn over the cells.
    const outline = (cell: () => number | null, stroke: string | (() => string)) =>
      path({
        hidden: () => cell() === null,
        x: () => px(framed(topology(), pan(), cell() ?? 0).x),
        y: () => px(framed(topology(), pan(), cell() ?? 0).y),
        w,
        h,
        d: () => edge(1.5 * at().scale),
        fill: "none",
        stroke,
        stroke_width: () => thick(3),
      });
    const hinted = () => {
      const { hint } = session();
      return hint === "none" ? null : hint;
    };
    const hint = outline(() => hinted()?.cell ?? null, () => (hinted()?.mine ? "$flag" : "$safe"));
    // Where a daily puzzle must be begun.
    const begin = outline(() => (session().board.field ? null : session().game.start), "$safe");
    const cursor = outline(() => session().cursor, "$accent");
    const marked = outline(marking, "#ffe9a8");

    /** Where the pointer is, in cells from the frame's top left. */
    const under = (e: Point): Point => ({ x: e.x / at().cell - stripOf(topology()), y: e.y / at().cell - stripOf(topology()) });
    const cellAt = (e: Point) => cellUnder(topology(), pan(), under(e).x, under(e).y);
    let from: { cell: number | null; at: Point; pan: Point; moved: boolean } | null = null;
    const onTrack = (e: TrackEvent) => {
      // A press beside the picker only puts it away.
      if (e.phase === "start" && marking() !== null) return setMarking(null);
      if (e.phase === "start") from = { cell: cellAt(e), at: under(e), pan: pan(), moved: false };
      if (!from) return;
      const { period } = topology();
      if (period && e.phase === "move") {
        // Dragged, a board that wraps moves round, a whole cell at a time.
        const [dx, dy] = [Math.round(under(e).x - from.at.x), Math.round(under(e).y - from.at.y)];
        from.moved ||= dx !== 0 || dy !== 0;
        if (from.moved) setPan({ x: wrap(from.pan.x - dx, period.x), y: wrap(from.pan.y - dy, period.y) });
      }
      if (from.moved && e.phase === "cancel") setPan(from.pan);
      // Dragged off the cell it was pressed on, it isn't a click.
      const cell = cellAt(e);
      const on = !from.moved && cell === from.cell ? cell : null;
      setHeld(e.phase === "start" || e.phase === "move" ? on : null);
      if (e.phase === "end" && on !== null) dispatch({ type: "press", cell: on });
    };
    const onSecondaryClick = (e: { x: number; y: number }) => {
      const cell = cellAt(e);
      if (night()) setMarking(markable(cell) ? cell : null);
      else if (cell !== null) dispatch({ type: "flag", cell });
    };
    const board = group(
      {
        x: () => at().x,
        y: () => at().y,
        w: () => (topology().width + 2 * stripOf(topology())) * at().cell,
        h: () => (topology().height + 2 * stripOf(topology())) * at().cell,
        onTrack,
        onSecondaryClick,
        onKey,
        focusable: true,
      },
      strip,
      ...cells,
      blocks,
      hint,
      begin,
      cursor,
      marked,
    );

    // The picker: every creature, and no mark, by the cell being marked.
    const PICK = 52;
    const PICKER = { w: 4 * PICK + 12, h: 2 * PICK + 50 };
    const picked = () => session().board.flags[marking() ?? 0];
    const choice = (level: number) =>
      vstack(
        { w: PICK, h: PICK, align: "center", justify: "center", class: () => (picked() === level ? "pick picked" : "pick"), onClick: () => markAs(level) },
        image({ blob: asset(creatureFile(level)), w: 30, h: 30 }),
        label({ text: String(level), size: 13, weight: "bold", class: "mark" }),
      );
    const spot = memo(() => framed(topology(), pan(), marking() ?? 0));
    const keepIn = (at: number, room: number) => Math.max(4, Math.min(at, room - 4));
    const picker = vstack(
      {
        hidden: () => marking() === null,
        class: "picker",
        padding: 6,
        gap: 4,
        w: PICKER.w,
        h: PICKER.h,
        x: () => keepIn(at().x + px(spot().x) + (w() - PICKER.w) / 2, area().width - PICKER.w),
        // Under the cell, or over it if there's no room.
        y: () => {
          const top = at().y + px(spot().y);
          return keepIn(top + h() + 4 + PICKER.h <= area().height ? top + h() + 4 : top - 4 - PICKER.h, area().height - PICKER.h);
        },
      },
      ...[0, 4].map((from) => hstack({ gap: 0 }, ...[1, 2, 3, 4].map((i) => choice(from + i)))),
      button({ label: "No Mark", onClick: () => markAs(0) }),
    );

    const done = dialog(
      { hidden: () => now() !== "won", gap: 14, padding: 22, w: 340 },
      label({ text: () => (night() ? "Everyone's home!" : "All clear!"), size: 22, weight: "bold" }),
      label({
        text: () => {
          const { size, date } = session().game;
          const what = date === null ? size.name : `Daily, ${dayText(date)}${session().practice ? ", practice" : ""}`;
          return `${what} (${sizeText(size)}) in ${timeText(time())}${session().assisted ? ", with help" : ""}.`;
        },
      }),
      label({
        color: "$muted",
        text: () => {
          const s = current();
          if (!s) return "";
          const best = s.best > 0 ? `Best ${timeText(s.best)} · ` : "";
          const { date } = session().game;
          const run = date === null ? `${s.streak} in a row` : `${countText(runOfDays(s, date), "day", "days")} in a row`;
          return `${best}${s.won} of ${s.played} won · ${run}`;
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
    /** The last week's daily puzzles. */
    const recent = () => dailyStats()?.days.slice(0, 7) ?? [];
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
              () => [s().played, s().won, winRate(s()), s().assisted, s().best > 0 ? timeText(s().best) : "–", s().mode === daily.id ? runOfDays(s(), today()) : s().streak, s().bestStreak].map(String),
            ),
          { gap: 6 },
        ),
      ),
      vstack(
        { hidden: () => recent().length === 0, gap: 6 },
        label({ text: "Daily puzzles", weight: "bold" }),
        each(recent, (d) => d.date, (d) => label({ text: () => `${dayText(d().date)}: ${wentText(d())}` }), { gap: 4 }),
      ),
      hstack({ justify: "end" }, button({ label: "Done", class: "primary", onClick: () => setShowStats(false) })),
    );

    const paragraphs = (texts: readonly string[]) => texts.map((text) => label({ text }));
    const helpDialog = dialog(
      { hidden: () => !showHelp(), gap: 12, padding: 22, w: 560, onCancel: () => setShowHelp(false) },
      label({ text: "How to play Mines", size: 20, weight: "bold" }),
      scroll(
        { h: 380, gap: 10, padding: [0, 18, 0, 0] },
        // Night Garden's rules come after the rest, or alone when it's being played.
        vstack({ gap: 10, hidden: () => night() !== null }, ...paragraphs(RULES), label({ text: "Playing", weight: "bold" }), ...paragraphs(CONTROLS)),
        label({ text: "Night Garden", weight: "bold" }),
        ...paragraphs(GARDEN),
      ),
      hstack({ justify: "end" }, button({ label: "Done", class: "primary", onClick: () => setShowHelp(false) })),
    );

    return vstack({ grow: 1, onKey }, bar, youBar, whoBar, vstack({ grow: 1, class: () => (night() ? "night" : "board") }, group({ grow: 1, clip: true }, board, picker)), done, statsDialog, helpDialog, chooser.node);
  },
);

// The board has the window less the toolbar and any strips, following resizes.
effect(() => {
  const { width, height } = win.size();
  setArea({ width, height: Math.max(0, height - BAR - (night() ? YOU_BAR + WHO_BAR : 0)) });
});
