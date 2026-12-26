// Cards: single-player card games. Each card is an image node showing one of
// the app's assets: its face, or the back, which every face-down card shares,
// so the compositor decodes and uploads each picture once however many cards
// show it. Click a card to pick it up (with the cards on it), then click where
// it goes, or drag it there; click a picked-up card again to send it where it
// best goes. The card under the pointer lights up if a click would do
// something with it (hover.ts). The keys
// do the same: the arrows move a cursor, Space or Enter is a click where it is,
// Escape puts cards back (cursor.ts); D deals, and it, undo and the rest are actions. The game
// in progress and each game's statistics are kept in the database (store.ts).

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
  memo,
  openWindow,
  rect,
  scroll,
  signal,
  toolbar,
  untrack,
  vstack,
} from "@idealos/sdk";

import { BACK_FILE, faceFile } from "./cards.ts";
import { keyAction } from "./cursor.ts";
import { GAMES } from "./games.ts";
import { boxOf, type Hovered, lit } from "./hover.ts";
import { CONTROLS, guide } from "./howto.ts";
import { layout, type CardSpot } from "./layout.ts";
import { newGameDialog } from "./newgame.ts";
import { type Frame, frames } from "./playback.ts";
import { type Stats, winRate } from "./stats.ts";
import { find } from "./session.ts";
import { newSeed, openStore } from "./store.ts";
import style from "./style.css";

/** The toolbar's height; the table has the rest of the window. */
const BAR = 38;
/** How long a card takes to slide to its new place, in milliseconds. */
const SLIDE = 180;
/** How long after one card sets off for the foundations the next one does. */
const STEP = 110;

const { session, dispatch, stats, problem } = await openStore();
const [area, setArea] = signal({ width: 1080, height: 620 - BAR });
const [showStats, setShowStats] = signal(false);
const [showHelp, setShowHelp] = signal(false);
const [hovered, setHovered] = signal<Hovered | null>(null);

/** How a game and variant are named in the statistics: "Klondike, Draw three". */
function title(s: Stats): string {
  const rules = GAMES.find((g) => g.id === s.game);
  const variant = rules?.variants.find((v) => v.name === s.variant)?.label;
  return [rules?.name ?? s.game, variant].filter(Boolean).join(", ");
}

/** The statistics in the menu's order of games, then variants. */
function ordered(): Stats[] {
  const rank = (s: Stats) => {
    const g = GAMES.findIndex((r) => r.id === s.game);
    const v = GAMES[g]?.variants.findIndex((x) => x.name === s.variant) ?? 0;
    return (g < 0 ? GAMES.length : g) * 100 + Math.max(v, 0);
  };
  return [...stats()].sort((a, b) => rank(a) - rank(b));
}

/** This game and variant's statistics. */
function current(): Stats | undefined {
  const s = session();
  return stats().find((x) => x.game === s.rules.id && x.variant === s.variant);
}

const back = asset(BACK_FILE);

// The table shows `shown`: the session's cards, except while a change plays out
// one card at a time (playback.ts), when it steps through the states between.
// `playing` stays true until the last card has landed, so "You won!" waits.
const [shown, setShown] = signal<Frame>({ state: session().state, moved: session().moved });
const [playing, setPlaying] = signal(false);
{
  let last = session().state;
  let timer: ReturnType<typeof setTimeout> | undefined;
  effect(() => {
    const s = session();
    untrack(() => {
      if (timer !== undefined) clearTimeout(timer);
      const before = last;
      last = s.state;
      // Anything but a change of cards (a pick-up, the cursor) finishes it at once.
      const queue = s.state === before || s.between.length === 0 ? [] : frames(before, s);
      const next = () => {
        const f = queue.shift();
        setShown(f ?? { state: s.state, moved: s.moved });
        setPlaying(f !== undefined);
        if (f) timer = setTimeout(next, queue.length > 0 ? STEP : SLIDE);
      };
      next();
    });
  });
}

/** What the game does, by name: set once the window is built. */
let actions: () => AppAction[] = () => [];
const MENU = ["new-document", "cards.restart", "cards.help"].map((action) => ({ action }));

const win = await openWindow({ title: () => `Cards - ${session().rules.name}`, style, width: 1080, height: 620, menu: MENU, actions: () => actions() }, () => {
  const table = memo(() => {
    const s = session();
    const f = shown();
    return layout(f.state, s.rules.places(s.variant), s.rules.columns, area(), s.selected, f.moved, s.rules.rows, s.cursor);
  });
  // Keys come here from the table, or from the toolbar when a key isn't one its
  // focused control uses (the arrows past a button, say).
  const onKey = (e: KeyEvent) => {
    const a = keyAction(e);
    if (a) dispatch(a);
  };
  const chooser = newGameDialog(({ rules, variant }) => dispatch({ type: "new", seed: newSeed(), rules, variant }));
  const openNewGame = () => chooser.open(session().rules, session().variant);
  actions = () => [
    { id: "new-document", label: "New Game", run: openNewGame },
    { id: "undo", enabled: session().past.length > 0, run: () => dispatch({ type: "undo" }) },
    { id: "redo", enabled: session().future.length > 0, run: () => dispatch({ type: "redo" }) },
    { id: "cards.deal", label: "Deal", run: () => dispatch({ type: "deal" }) },
    { id: "cards.restart", label: "Restart", run: () => dispatch({ type: "restart" }) },
    { id: "cards.help", label: "How to Play", run: () => setShowHelp(true) },
  ];
  const won = () => {
    const s = session();
    return s.state.moves > 0 && s.rules.won(s.state);
  };

  const bar = toolbar(
    { h: BAR, gap: 8, padding: [6, 10], align: "center" },
    button({ icon: "plus", label: "New Game", onClick: openNewGame }),
    button({ label: "Restart", onClick: () => dispatch({ type: "restart" }) }),
    button({ icon: "undo-2", label: "Undo", onClick: () => dispatch({ type: "undo" }) }),
    button({ icon: "redo-2", label: "Redo", onClick: () => dispatch({ type: "redo" }) }),
    button({ icon: "trophy", label: "Stats", onClick: () => setShowStats(true) }),
    button({ icon: "circle-help", label: "How to Play", onClick: () => setShowHelp(true) }),
    label({
      grow: 1,
      align: "right",
      truncate: true,
      color: () => (problem() ? "#c62828" : "$muted"),
      text: () => (problem() ? `Not saved: ${problem()}` : `Game ${session().seed} · ${countText(session().state.moves, "move", "moves")}`),
    }),
  );

  // The empty places piles sit in; clicking one is putting the picked-up cards there.
  const slots = layers(
    () => table().piles.filter((p) => p.slot).map((p) => ({ ...p, kind: session().state.piles[p.pile].kind, w: table().w, h: table().h })),
    (p) => `${session().rules.id}:${p.pile}`,
    (p) =>
      rect({
        x: () => p().x,
        y: () => p().y,
        w: () => p().w,
        h: () => p().h,
        radius: () => Math.round(p().w * 0.07),
        color: "#ffffff14",
        border_color: () => (p().kind === "foundation" ? "#ffffff66" : "#ffffff33"),
        border_width: 2,
        dropTarget: () => String(p().pile),
        onClick: () => dispatch({ type: "pile", pile: p().pile }),
      }),
  );

  const card = (spot: () => CardSpot & { w: number; h: number }) =>
    image({
      blob: () => (spot().up ? asset(faceFile(spot().card)) : back),
      x: () => spot().x,
      y: () => spot().y,
      w: () => spot().w,
      h: () => spot().h,
      radius: () => Math.round(spot().w * 0.06),
      transition: { x: [SLIDE, "ease-out"], y: [SLIDE, "ease-out"] },
      // A card that can be picked up can be dragged, with the cards on it: those
      // of its pile drawn after it.
      drag: () => {
        const { pile, index } = spot();
        const s = session();
        return !playing() && s.rules.canPick(s.state, pile, index) ? { group: String(pile), rank: index } : null;
      },
      dropTarget: () => String(spot().pile),
      onClick: () => dispatch({ type: "card", id: spot().card.id }),
      // Going from one card to the next, this one's left as that one's come onto, in either order.
      onHover: (over) => {
        const { card, pile } = spot();
        if (over) setHovered({ id: card.id, pile });
        else if (untrack(hovered)?.id === card.id) setHovered(null);
      },
      onDragDrop: (to) => {
        const { id } = spot().card;
        dispatch({ type: "drag", id, to: to === null ? null : Number(to) });
        // The pointer's still on it, in the pile it's in now.
        const at = find(untrack(session).state, id);
        if (at && untrack(hovered)?.id === id) setHovered({ id, pile: at.pile });
      },
    });

  const cards = layers(
    () => {
      const t = table();
      return t.cards.map((c) => ({ ...c, w: t.w, h: t.h }));
    },
    (c) => c.card.id,
    card,
  );

  // Around the cards the pointer is on, just outside them: pictures are drawn
  // over shapes, so a card would hide anything inside its edges. A new one for each card, so it comes up
  // in place rather than sliding from the last; and it's in their pile's drag
  // group, so it goes along when they're dragged, and slides back as they do.
  const glow = layers(
    () => {
      const at = playing() ? null : lit(session(), hovered());
      const box = at && boxOf(table(), at, table().line);
      return at && box ? [{ ...at, ...box }] : [];
    },
    (g) => `${g.pile}:${g.index}`,
    (g) =>
      rect({
        class: "hovered",
        x: () => g().x,
        y: () => g().y,
        w: () => g().w,
        h: () => g().h,
        radius: () => Math.round(table().w * 0.08),
        color: "#00000000",
        border_color: "#fff3c4",
        border_width: () => table().line,
        transition: { x: [SLIDE, "ease-out"], y: [SLIDE, "ease-out"] },
        drag: () => ({ group: String(g().pile), rank: g().index }),
      }),
  );

  // Around the picked-up cards; it hears no clicks, so they reach the cards.
  const highlight = rect({
    hidden: () => table().highlight === null,
    x: () => table().highlight?.x ?? 0,
    y: () => table().highlight?.y ?? 0,
    w: () => table().highlight?.w ?? 0,
    h: () => table().highlight?.h ?? 0,
    radius: () => Math.round(table().w * 0.08),
    color: "#ffd54a26",
    border_color: "#ffd54a",
    border_width: () => table().line,
  });

  // Where the keyboard is; outside the selection's outline, so both show.
  const cursor = rect({
    hidden: () => table().cursor === null,
    x: () => table().cursor?.x ?? 0,
    y: () => table().cursor?.y ?? 0,
    w: () => table().cursor?.w ?? 0,
    h: () => table().cursor?.h ?? 0,
    radius: () => Math.round(table().w * 0.1),
    color: "#00000000",
    border_color: "#ffffff",
    border_width: () => table().line,
  });

  const done = dialog(
    { hidden: () => !won() || playing(), gap: 14, padding: 22, w: 320 },
    label({ text: "You won!", size: 22, weight: "bold" }),
    label({ text: () => `${session().rules.name} game ${session().seed}, in ${countText(session().state.moves, "move", "moves")}.` }),
    label({
      color: "$muted",
      text: () => {
        const s = current();
        return s ? `${s.won} of ${s.played} won · ${s.streak} in a row · best ${countText(s.best, "move", "moves")}` : "";
      },
    }),
    hstack(
      { gap: 8, justify: "end" },
      button({ label: "Undo", onClick: () => dispatch({ type: "undo" }) }),
      button({ label: "New Game…", onClick: openNewGame }),
      button({ label: "Play Again", class: "primary", onClick: () => dispatch({ type: "new", seed: newSeed() }) }),
    ),
  );

  // A row of the statistics table: the game, then its numbers, right-aligned.
  const COLUMNS = ["Played", "Won", "Win rate", "Best", "Streak", "Best streak"];
  const row = (name: () => string, cells: () => string[], weight: "normal" | "bold" = "normal") =>
    hstack(
      { gap: 8 },
      label({ text: name, w: 200, truncate: true, weight }),
      ...COLUMNS.map((_, i) => label({ text: () => cells()[i] ?? "", w: 76, align: "right", weight })),
    );

  const statsDialog = dialog(
    { hidden: () => !showStats(), gap: 10, padding: 22, w: 760, onCancel: () => setShowStats(false) },
    label({ text: "Statistics", size: 20, weight: "bold" }),
    label({ hidden: () => stats().length > 0, color: "$muted", text: "No games played yet." }),
    vstack(
      { hidden: () => stats().length === 0, gap: 6 },
      row(() => "Game", () => COLUMNS, "bold"),
      each(
        ordered,
        (s) => `${s.game}/${s.variant}`,
        (s) =>
          row(
            () => title(s()),
            () => [s().played, s().won, winRate(s()), s().best || "–", s().streak, s().bestStreak].map(String),
          ),
        { gap: 6 },
      ),
    ),
    hstack({ justify: "end" }, button({ label: "Done", class: "primary", onClick: () => setShowStats(false) })),
  );

  // How to play the game and variant on the table, then how to move cards here.
  const howTo = () => {
    const s = session();
    return guide(s.rules, s.variant);
  };
  const paragraphs = (texts: () => readonly string[]) =>
    each(
      () => texts().map((text, i) => ({ text, key: String(i) })),
      (p) => p.key,
      (p) => label({ text: () => p().text }),
      { gap: 10 },
    );
  const helpDialog = dialog(
    { hidden: () => !showHelp(), gap: 12, padding: 22, w: 560, onCancel: () => setShowHelp(false) },
    label({ text: () => howTo().title, size: 20, weight: "bold" }),
    scroll(
      { h: 380, gap: 10, padding: [0, 18, 0, 0] },
      paragraphs(() => howTo().paragraphs),
      label({ text: "Moving cards", weight: "bold" }),
      paragraphs(() => CONTROLS),
    ),
    hstack({ justify: "end" }, button({ label: "Done", class: "primary", onClick: () => setShowHelp(false) })),
  );

  return vstack(
    { grow: 1, onKey },
    bar,
    // Its green is its own background, so it always fills the window, even while
    // that's being resized. A Tab stop, so the keyboard can get back to the table from the toolbar.
    group({ grow: 1, clip: true, onKey, focusable: true, class: "felt" }, slots, cards, glow, highlight, cursor),
    done,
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
