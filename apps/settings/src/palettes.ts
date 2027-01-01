// The Colours section: the palettes colour pickers offer. Open Color is always there;
// the rest are `Palette` documents, added here from a palette's text.

import {
  button,
  db,
  dialog,
  each,
  hstack,
  label,
  OPEN_COLOR,
  PALETTE_TYPE,
  paletteOf,
  parsePalette,
  rect,
  signal,
  textArea,
  textField,
  vstack,
  type Palette,
  type UiNode,
} from "moxonkit";
import { countOf, stripOf } from "./palettes-text.ts";
import { live } from "./live.ts";

/** A palette in the list, and its document (Open Color has none). */
interface Listed {
  id: string | null;
  palette: Palette;
}

const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));

export function coloursSection(shown: () => boolean): UiNode {
  const docs = live({ type: PALETTE_TYPE });
  const listed = (): Listed[] => [
    { id: null, palette: OPEN_COLOR },
    ...docs()
      .flatMap((d) => {
        const palette = paletteOf(d.data);
        return palette ? [{ id: d.id, palette }] : [];
      })
      .sort((a, b) => a.palette.name.localeCompare(b.palette.name)),
  ];
  const [message, setMessage] = signal("");
  const remove = async (id: string) => {
    try {
      await db.remove(id);
      setMessage("");
    } catch (e) {
      setMessage(`Couldn't remove the palette: ${errorText(e)}`);
    }
  };

  const [adding, setAdding] = signal(false);
  const [name, setName] = signal("");
  const [text, setText] = signal("");
  const [problem, setProblem] = signal("");
  const close = () => setAdding(false);
  const add = async () => {
    const read = parsePalette(text(), name());
    if ("error" in read) {
      setProblem(read.error);
      return;
    }
    // Pickers choose a palette by its name.
    if (listed().some((l) => l.palette.name === read.palette.name)) {
      setProblem(`There's a palette called ${read.palette.name} already.`);
      return;
    }
    try {
      await db.put(PALETTE_TYPE, { ...read.palette });
      close();
    } catch (e) {
      setProblem(`Couldn't add it: ${errorText(e)}`);
    }
  };

  const muted = (t: string) => label({ text: t, color: "$muted", size: 13 });
  return vstack(
    { gap: 12, hidden: () => !shown() },
    label({ text: "Colours", size: 18, weight: "bold" }),
    muted("Palettes are sets of colours. Wherever you choose a colour, they're under Palettes."),
    each(
      listed,
      (l) => l.id ?? "",
      (l) =>
        vstack(
          { gap: 6 },
          hstack(
            { gap: 8, align: "center" },
            label({ text: () => l().palette.name, weight: "bold", truncate: true }),
            label({ text: () => countOf(l().palette), color: "$muted", size: 13, grow: 1 }),
            button({
              label: "Remove",
              hidden: () => l().id === null,
              onClick: () => {
                const id = l().id;
                if (id !== null) void remove(id);
              },
            }),
          ),
          each(
            () => [stripOf(l().palette)],
            (s) => `${s.w} ${s.colors.join()}`,
            (s) => hstack({ gap: 0 }, ...s().colors.map((color) => rect({ w: s().w, h: 20, color }))),
          ),
        ),
      { gap: 16 },
    ),
    label({ text: message, color: "$danger", size: 13, hidden: () => message() === "" }),
    hstack(
      {},
      button({
        icon: "plus",
        label: "Add a palette…",
        onClick: () => {
          setName("");
          setText("");
          setProblem("");
          setAdding(true);
        },
      }),
    ),
    dialog(
      { hidden: () => !adding(), onCancel: close, gap: 10, padding: 16, w: 440 },
      label({ text: "Add a palette", size: 16, weight: "bold" }),
      textField({ value: name, onChange: setName, placeholder: "Name" }),
      textArea({
        value: text,
        onChange: setText,
        h: 180,
        placeholder: "#339af0 Sky\noklch(70% 0.15 150) Leaf\n--brand: hsl(20 90% 55%);",
      }),
      label({
        text: "Paste its colours, one to a line, as CSS writes them. A GIMP palette (.gpl) and JSON work too, and may have a name of their own.",
        color: "$muted",
        size: 13,
      }),
      label({ text: problem, color: "$danger", size: 13, hidden: () => problem() === "" }),
      hstack({ gap: 8 }, button({ label: "Cancel", onClick: close }), button({ label: "Add", class: "primary", onClick: () => void add() })),
    ),
  );
}
