// The New Game dialog: pick a game from the list, then one of its varieties
// (Draw one or Draw three, say), reading what each is like, and Play deals it.
// It opens on the game and variety being played, so Play alone deals another
// of the same.

import { button, dialog, each, hstack, label, signal, virtualList, vstack, type UiNode } from "@idealos/sdk";

import type { Rules } from "./game.ts";
import { GAMES } from "./games.ts";

/** A row of the list of games, in px. */
const ROW = 34;

export interface Choice {
  readonly rules: Rules;
  readonly variant: string;
}

export interface NewGameDialog {
  /** Show it, on `rules`' variant `variant` (what's on the table). */
  open(rules: Rules, variant: string): void;
  readonly node: UiNode;
}

/** The dialog; `play` is told what was chosen when Play is pressed. */
export function newGameDialog(play: (choice: Choice) => void): NewGameDialog {
  const [shown, setShown] = signal(false);
  const [game, setGame] = signal<Rules>(GAMES[0]);
  const [variant, setVariant] = signal("");

  const pick = (rules: Rules) => {
    if (rules === game()) return;
    setGame(rules);
    setVariant(rules.variants[0]?.name ?? "");
  };
  const chosen = () => game().variants.find((v) => v.name === variant());
  const close = () => setShown(false);
  const go = () => {
    close();
    play({ rules: game(), variant: variant() });
  };

  const row = (i: number) => hstack({ align: "center", padding: [0, 10] }, label({ text: GAMES[i]?.name ?? "", truncate: true, grow: 1 }));

  const node = dialog(
    { hidden: () => !shown(), gap: 14, padding: 22, w: 620, onCancel: close },
    label({ text: "New Game", size: 20, weight: "bold" }),
    hstack(
      { gap: 18, align: "start" },
      vstack(
        { w: 180 },
        virtualList(
          {
            count: GAMES.length,
            rowHeight: ROW,
            grow: 1,
            h: ROW * GAMES.length,
            selectable: "single",
            selected: () => [GAMES.indexOf(game())],
            onSelectionChange: (rows) => {
              const g = GAMES[rows[0] ?? -1];
              if (g) pick(g);
            },
            onActivate: (i) => {
              const g = GAMES[i];
              if (g) {
                pick(g);
                go();
              }
            },
          },
          row,
        ),
      ),
      vstack(
        { grow: 1, gap: 10 },
        label({ text: () => game().name, size: 17, weight: "bold" }),
        label({ text: () => game().summary }),
        label({ hidden: () => game().variants.length === 0, text: "Variety", weight: "bold" }),
        each(
          () => game().variants.map((v) => ({ ...v, game: game().id })),
          (v) => `${v.game}/${v.name}`,
          (v) =>
            button({
              label: () => v().label,
              class: () => (v().name === variant() ? "primary" : ""),
              onClick: () => setVariant(v().name),
            }),
          { gap: 6, align: "start" },
        ),
        label({ hidden: () => !chosen(), color: "$muted", text: () => chosen()?.howTo ?? "" }),
      ),
    ),
    hstack({ gap: 8, justify: "end" }, button({ label: "Cancel", onClick: close }), button({ label: "Play", class: "primary", onClick: go })),
  );

  return {
    open(rules, v) {
      setGame(rules);
      setVariant(v);
      setShown(true);
    },
    node,
  };
}
