// Saving: a new video is asked its name, and made by videod of what's kept.

import { button, dialog, hstack, label, opens, progress, signal, textField, video, type UiNode } from "moxonkit";
import type { Card, Cover, CutPart, Overlay } from "../../../sdk/src/protocol.ts";
import { clock, type Film } from "./pieces.ts";
import type { Player } from "./player.ts";
import { type Item, length, plan } from "./titles.ts";

export interface Saving {
  node: UiNode;
  /** Ask what to call it, and save it. */
  ask: () => void;
}

type State = { at: "closed" | "asking" | "saving" } | { at: "saved"; doc: string };

function why(e: unknown): string {
  const code = (e as { code?: unknown } | null)?.code;
  if (code === "limit_exceeded") return "The video decoder is in use. Close another video, then try again.";
  if (code === "no_space") return "There isn't enough free space to save it.";
  return `It couldn't be saved: ${e instanceof Error ? e.message : String(e)}`;
}

type Drawn = () => Promise<{ covers: readonly Cover[]; overlays: readonly Overlay[]; cards: readonly Card[] }>;

/** Save `parts` of `doc` as a new video, its id. The picture's let go of meanwhile: a
 * Pi's video chip may not have room for it beside the decoder and encoder this takes. */
export async function save(doc: string, called: string, parts: readonly CutPart[], drawn: Drawn, picture: Pick<Player, "rest" | "wake">): Promise<string> {
  // The captions and titles are drawn to the picture's size, so while it's there.
  const on = await drawn();
  picture.rest();
  try {
    return await video.cut(doc, called, parts, on);
  } finally {
    picture.wake();
  }
}

export function saving(doc: string, film: Film, title: () => string, items: () => readonly Item[], drawn: Drawn, picture: Player): Saving {
  const [state, setState] = signal<State>({ at: "closed" });
  const [name, setName] = signal("");
  const [problem, setProblem] = signal("");
  const at = () => state().at;
  const close = () => {
    // Once begun it's saved, watched or not.
    setState({ at: "closed" });
  };
  const begin = () => {
    if (at() !== "asking") return;
    setProblem("");
    setState({ at: "saving" });
    const [called, kept] = [name().trim() || `${title()} (edited)`, plan(items()).parts];
    save(doc, called, kept, drawn, picture).then(
      (made) => setState({ at: "saved", doc: made }),
      (e: unknown) => {
        setProblem(why(e));
        setState({ at: "asking" });
      },
    );
  };
  const show = () => {
    const s = state();
    close();
    // Videos plays it: this app opens Videos too, so it's named.
    if (s.at === "saved") void opens.open(s.doc, undefined, "org.moxon-os.videos").catch((e: Error) => console.error("Video Editor couldn't open Videos:", e.message));
  };
  const node = dialog(
    { hidden: () => at() === "closed", onCancel: () => at() !== "saving" && close(), gap: 14, padding: 20, w: 440 },
    label({ text: () => (at() === "saved" ? "Saved" : "Save as a New Video"), size: 18, weight: "bold" }),
    label({
      text: () =>
        at() === "saved"
          ? `“${name()}” is in Videos.`
          : `${clock(length(items()) / film.frameRate)} from ${clock(film.frames / film.frameRate)}. The original stays as it is.`,
      color: "$muted",
    }),
    textField({ value: name, placeholder: "Name", onChange: setName, onSubmit: begin, hidden: () => at() !== "asking" }),
    progress({ value: null, hidden: () => at() !== "saving" }),
    label({ text: problem, class: "err", hidden: () => problem() === "" || at() !== "asking" }),
    hstack(
      { gap: 8, justify: "end", hidden: () => at() === "saving" },
      button({ label: () => (at() === "saved" ? "Done" : "Cancel"), onClick: close }),
      button({ label: "Save", class: "primary", onClick: begin, hidden: () => at() !== "asking" }),
      button({ label: "Show in Videos", class: "primary", onClick: show, hidden: () => at() !== "saved" }),
    ),
  );
  return {
    node,
    ask: () => {
      if (at() === "saving" || length(items()) === 0) return;
      setName(`${title()} (edited)`);
      setProblem("");
      setState({ at: "asking" });
    },
  };
}
