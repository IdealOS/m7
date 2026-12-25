// Finding a cover for an album that has none, or a better one: a dialog that
// searches for the album's name and artist (words the listener can change) and
// shows the covers found, through importd. Picking one sets it on the album's
// songs; until then nothing changes.

import { button, dialog, each, hstack, image, IMPORT_SERVICE, label, scroll, signal, stream, textControl, textField, untrack, vstack, type FindCoversResult, type FoundCover, type UiNode } from "@idealos/sdk";
import { coverSearch, withCover, type Album } from "./library.ts";

const COVER = 128;
const GAP = 14;
const ACROSS = 4;

export interface CoverDialogProps {
  /** The album a cover is being found for, or null when the dialog is closed. */
  album: () => Album | null;
  close: () => void;
  /** Give the album this cover, a blob's hash. */
  pick: (a: Album, blob: string) => void;
}

export function coverDialog(props: CoverDialogProps): UiNode {
  // The search running, which a new one, or closing, ends.
  let cancel = () => {};
  const close = () => {
    cancel();
    props.close();
  };
  return dialog(
    { hidden: () => props.album() === null, onCancel: close, gap: 12, padding: 20, w: ACROSS * (COVER + GAP) + 60 },
    // Built afresh each time it opens.
    each(
      () => {
        const a = props.album();
        return a ? [a.key] : [];
      },
      (k) => k,
      () => form(props, close, (stop) => (cancel = stop), () => cancel()),
    ),
  );
}

function form(props: CoverDialogProps, close: () => void, running: (stop: () => void) => void, stop: () => void): UiNode {
  // As it was when the dialog opened: the tracks to change are its own.
  const album = untrack(props.album) as Album;
  const [text, setText] = signal(coverSearch(album));
  const [found, setFound] = signal<FoundCover[]>([]);
  const [searching, setSearching] = signal(false);
  const [problem, setProblem] = signal("");
  /** The places that were too busy to ask. */
  const [missing, setMissing] = signal<string[]>([]);
  const field = textControl();

  const search = () => {
    const words = text().trim();
    if (words === "") return;
    stop();
    setFound([]);
    setMissing([]);
    setProblem("");
    setSearching(true);
    running(
      stream<FoundCover, FindCoversResult>(
        IMPORT_SERVICE,
        "find_covers",
        { text: words, track: album.tracks[0].id },
        (cover) => setFound((all) => withCover(all, cover, album)),
        (error, result) => {
          setSearching(false);
          setMissing(result?.missing ?? []);
          if (error) setProblem(`Couldn't look for covers: ${error.message}`);
        },
      ),
    );
  };
  setTimeout(search, 0);

  const pick = (cover: FoundCover) => {
    props.pick(album, cover.blob);
    close();
  };
  /** A place in the grid: the cover that's there, if there is one. */
  const tile = (at: () => FoundCover | undefined) =>
    each(
      () => {
        const cover = at();
        return cover ? [cover] : [];
      },
      (f) => f.blob,
      (f) =>
        vstack(
          { w: COVER, gap: 2 },
          image({ blob: f().blob, w: COVER, h: COVER, radius: 6, fit: "cover", onClick: () => pick(f()) }),
          button({ label: f().title, class: "flat", max_w: COVER, size: 12, onClick: () => pick(f()) }),
          label({ text: f().artist, color: "$muted", size: 11, w: COVER, align: "center", truncate: true }),
        ),
      { w: COVER },
    );
  const state = () => {
    if (problem()) return problem();
    if (searching()) return "Searching…";
    const busy = missing().length > 0 ? `${missing().join(" and ")} didn't answer, so search again later for more.` : "";
    const what = found().length > 0 ? "Click the cover to use." : busy ? "No covers found." : "No covers found. Try fewer words, or just the title.";
    return [what, busy].filter(Boolean).join(" ");
  };

  return vstack(
    { gap: 12 },
    label({ text: `Find a cover for “${album.title}”`, size: 18, weight: "bold" }),
    hstack(
      { gap: 8, align: "center" },
      textField({ search: true, value: text, onChange: setText, onSubmit: search, control: field, placeholder: "Album or artist", grow: 1 }),
      button({ icon: "search", label: "Search", onClick: search }),
    ),
    label({ text: state, color: () => (problem() ? "$danger" : "$muted"), size: 13 }),
    scroll(
      { h: 2 * (COVER + 54) },
      each(
        () => Array.from({ length: Math.ceil(found().length / ACROSS) }, (_, row) => row),
        String,
        (row) => hstack({ gap: GAP, align: "start" }, ...Array.from({ length: ACROSS }, (_, col) => tile(() => found()[row() * ACROSS + col]))),
        { gap: GAP },
      ),
    ),
    hstack({ justify: "end" }, button({ label: "Cancel", onClick: close })),
  );
}
