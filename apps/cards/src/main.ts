// Cards: single-player card games. Each card is an image node showing one of
// the app's assets: its face, or the back, which every face-down card shares,
// so the compositor decodes and uploads each picture once however many cards
// show it. Click a card to pick it up (with the cards on it), then click where
// it goes; click a picked-up card again to send it where it best goes.

import {
  asset,
  button,
  dialog,
  effect,
  group,
  hstack,
  image,
  label,
  layers,
  openWindow,
  rect,
  select,
  signal,
  toolbar,
  vstack,
} from "@idealos/sdk";

import { BACK_FILE, faceFile } from "./cards.ts";
import { GAMES, gameNamed } from "./games.ts";
import { layout, type CardSpot } from "./layout.ts";
import { type Action, reduce, type Session, start } from "./session.ts";

/** The toolbar's height, taken from the window to leave the table. */
const BAR = 44;
/** How long a card takes to slide to its new place, in milliseconds. */
const SLIDE = 180;

const newSeed = () => 1 + Math.floor(Math.random() * 999_999);

const [session, setSession] = signal<Session>(start(GAMES[0], newSeed()));
const dispatch = (a: Action) => setSession((s) => reduce(s, a));
const [area, setArea] = signal({ width: 860, height: 620 - BAR });

const back = asset(BACK_FILE);

const win = await openWindow({ title: "Cards", width: 860, height: 620 }, () => {
  const table = () => {
    const s = session();
    return layout(s.state, s.rules.places(s.variant), s.rules.columns, area(), s.selected, s.moved, s.rules.rows);
  };
  const variants = () => session().rules.variants;
  const won = () => {
    const s = session();
    return s.state.moves > 0 && s.rules.won(s.state);
  };

  const bar = toolbar(
    { gap: 8, padding: [6, 10], align: "center" },
    select({
      options: GAMES.map((g) => g.name),
      value: () => session().rules.name,
      onChange: (name) => dispatch({ type: "new", seed: newSeed(), rules: gameNamed(name) }),
    }),
    select({
      hidden: () => variants().length === 0,
      options: () => variants().map((v) => v.label),
      value: () => variants().find((v) => v.name === session().variant)?.label ?? "",
      onChange: (text) => {
        const v = variants().find((x) => x.label === text);
        if (v) dispatch({ type: "new", seed: newSeed(), variant: v.name });
      },
    }),
    button({ label: "New Game", onClick: () => dispatch({ type: "new", seed: newSeed() }) }),
    button({ label: "Restart", onClick: () => dispatch({ type: "restart" }) }),
    button({ icon: "undo-2", label: "Undo", onClick: () => dispatch({ type: "undo" }) }),
    button({ icon: "redo-2", label: "Redo", onClick: () => dispatch({ type: "redo" }) }),
    label({ grow: 1, align: "right", color: "$muted", text: () => `Game ${session().seed} · ${session().state.moves} moves` }),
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
      onClick: () => dispatch({ type: "card", id: spot().card.id }),
    });

  const cards = layers(
    () => {
      const t = table();
      return t.cards.map((c) => ({ ...c, w: t.w, h: t.h }));
    },
    (c) => c.card.id,
    card,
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
    border_width: 3,
  });

  const felt = rect({ w: () => area().width, h: () => area().height, gradient: ["#2f7a4f", "#1d5536"], gradient_angle: 160 });

  const done = dialog(
    { hidden: () => !won(), gap: 14, padding: 22, w: 320 },
    label({ text: "You won!", size: 22, weight: "bold" }),
    label({ text: () => `${session().rules.name} game ${session().seed}, in ${session().state.moves} moves.` }),
    hstack(
      { gap: 8, justify: "end" },
      button({ label: "Undo", onClick: () => dispatch({ type: "undo" }) }),
      button({ label: "New Game", class: "primary", onClick: () => dispatch({ type: "new", seed: newSeed() }) }),
    ),
  );

  return vstack({ grow: 1 }, bar, group({ grow: 1, clip: true }, felt, slots, cards, highlight), done);
});

// The table is the window less the toolbar, following resizes.
effect(() => {
  const { width, height } = win.size();
  setArea({ width, height: Math.max(0, height - BAR) });
});
