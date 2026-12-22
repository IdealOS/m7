// The New Game dialog: pick a mode from the list, then a size, reading what each
// is like, and Play deals it. It opens on what's being played, so Play alone
// deals another of the same.

import { button, checkbox, dialog, each, hstack, label, select, signal, textField, virtualList, vstack, type UiNode } from "@idealos/sdk";

import { customSize, LIMITS, type Mode, MODES, mostMines, type Often, type Piles, type Size, sizeText } from "./modes.ts";

/** A row of the list of modes, in px. */
const ROW = 34;

const MOST: Record<string, Piles["most"]> = { "Up to 2 in a cell": 2, "Up to 3 in a cell": 3 };
const OFTEN: Record<string, Often> = { "Few piles": "few", "Some piles": "some", "Many piles": "many" };
const nameOf = <T>(names: Record<string, T>, value: T): string => Object.keys(names).find((k) => names[k] === value)!;

export interface Choice {
  readonly mode: Mode;
  readonly size: Size;
  readonly noGuess: boolean;
  /** For a mode whose cells may hold more than one mine: how. */
  readonly piles: Piles | null;
}

export interface NewGameDialog {
  /** Show it, on what's being played. */
  open(now: Choice): void;
  readonly node: UiNode;
}

/** The dialog; `play` is told what was chosen when Play is pressed, and `today`
 * says how the daily puzzle stands. */
export function newGameDialog(play: (choice: Choice) => void, today: () => string): NewGameDialog {
  const [shown, setShown] = signal(false);
  const [mode, setMode] = signal<Mode>(MODES[0]);
  const [sizeId, setSizeId] = signal("beginner");
  const [noGuess, setNoGuess] = signal(true);
  const [piles, setPiles] = signal<Piles>({ most: 2, often: "some" });
  // What's typed for a custom size, as it's typed.
  const [cols, setCols] = signal("20");
  const [rows, setRows] = signal("16");
  const [mines, setMines] = signal("50");

  const custom = () => customSize(Number(cols()) || 0, Number(rows()) || 0, Number(mines()) || 0);
  const size = (): Size => mode().sizes.find((s) => s.id === sizeId()) ?? (sizeId() === "custom" && !mode().fixed ? custom() : mode().sizes[Math.min(1, mode().sizes.length - 1)]);
  const isDaily = () => mode().daily === true;
  const isCustom = () => size().id === "custom";
  const close = () => setShown(false);
  const go = () => {
    close();
    play({ mode: mode(), size: size(), noGuess: noGuess(), piles: mode().piles ? piles() : null });
  };

  const row = (i: number) => hstack({ align: "center", padding: [0, 10] }, label({ text: MODES[i]?.name ?? "", truncate: true, grow: 1 }));

  const field = (name: string, value: () => string, set: (v: string) => void, range: () => { min: number; max: number }) =>
    vstack({ gap: 4, w: 84 }, label({ text: name, color: "$muted" }), textField({ value, onChange: set, onScrub: set, onSubmit: go, scrub: range }));

  const node = dialog(
    { hidden: () => !shown(), gap: 14, padding: 22, w: 560, onCancel: close },
    label({ text: "New Game", size: 20, weight: "bold" }),
    hstack(
      { gap: 18, align: "start" },
      vstack(
        { w: 150 },
        virtualList(
          {
            count: MODES.length,
            rowHeight: ROW,
            grow: 1,
            h: ROW * MODES.length,
            selectable: "single",
            selected: () => [MODES.indexOf(mode())],
            onSelectionChange: (picked) => {
              const m = MODES[picked[0] ?? -1];
              if (m) setMode(m);
            },
            onActivate: go,
          },
          row,
        ),
      ),
      vstack(
        { grow: 1, gap: 10 },
        label({ text: () => mode().name, size: 17, weight: "bold" }),
        label({ text: () => mode().summary }),
        label({ hidden: () => !isDaily(), text: today }),
        label({ hidden: isDaily, text: () => (mode().sizes[0].night ? "Difficulty" : "Size"), weight: "bold" }),
        each(
          () => [...mode().sizes.map(({ id, name }) => ({ id, name })), ...(mode().fixed ? [] : [{ id: "custom", name: "Custom" }])],
          (s) => s.id,
          (s) =>
            button({
              label: () => s().name,
              w: 120,
              class: () => (s().id === size().id ? "primary" : ""),
              onClick: () => setSizeId(s().id),
            }),
          { hidden: isDaily, gap: 6, align: "start" },
        ),
        hstack(
          { hidden: () => !isCustom(), gap: 12 },
          field("Width", cols, setCols, () => ({ min: LIMITS.cols[0], max: LIMITS.cols[1] })),
          field("Height", rows, setRows, () => ({ min: LIMITS.rows[0], max: LIMITS.rows[1] })),
          field("Mines", mines, setMines, () => ({ min: 1, max: mostMines(custom().cols, custom().rows) })),
        ),
        label({ color: "$muted", text: () => sizeText(size()) }),
        hstack(
          { hidden: () => !mode().piles, gap: 10 },
          select({ options: Object.keys(MOST), value: () => nameOf(MOST, piles().most), onChange: (v) => setPiles({ ...piles(), most: MOST[v] }) }),
          select({ options: Object.keys(OFTEN), value: () => nameOf(OFTEN, piles().often), onChange: (v) => setPiles({ ...piles(), often: OFTEN[v] }) }),
        ),
        checkbox({ hidden: () => mode().fixed === true || mode().lies === true, label: "No guessing: every board can be worked out", checked: noGuess, onChange: setNoGuess }),
      ),
    ),
    hstack({ gap: 8, justify: "end" }, button({ label: "Cancel", onClick: close }), button({ label: "Play", class: "primary", onClick: go })),
  );

  return {
    open({ mode: m, size: s, noGuess: sure, piles: p }) {
      setMode(m);
      if (p) setPiles(p);
      setNoGuess(sure);
      setSizeId(s.id);
      if (m.daily) setSizeId("beginner");
      if (s.id === "custom") {
        setCols(String(s.cols));
        setRows(String(s.rows));
        setMines(String(s.mines));
      }
      setShown(true);
    },
    node,
  };
}
