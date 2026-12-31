// The lolcat being made, kept in one `Lolcat` document so it's still there when the
// window next opens: saved a moment after each change.

import { db, effect, signal, untrack } from "moxonkit";
import { FIRST, LOLCAT, restored, saved, type Meme } from "./meme.ts";

/** How long a change waits for more before it's saved. */
const PAUSE = 400;

export interface Store {
  meme: () => Meme;
  change: (by: (m: Meme) => Meme) => void;
  /** Keep `blob`, the last picture made, for as long as it may be pasted from here. */
  keep: (blob: string) => Promise<void>;
  /** Whether there's something db doesn't have yet. */
  unsaved: () => boolean;
  flush: () => Promise<void>;
}

/** Load the last lolcat, and keep it saved from here on. Call `follow` in the window. */
export async function openStore(onProblem: (text: string) => void): Promise<Store & { follow: () => void }> {
  const [doc] = await db.query({ type: LOLCAT, limit: 1 });
  let id = doc?.id;
  const [meme, setMeme] = signal<Meme>(doc ? restored(doc.data) : FIRST);
  let made: string | undefined;
  let last = JSON.stringify(saved(untrack(meme)));
  let timer: ReturnType<typeof setTimeout> | undefined;

  // One write at a time, so the document is made once before it's updated.
  let writing: Promise<void> = Promise.resolve();
  const write = (data: Record<string, unknown>) =>
    (writing = writing
      .then(async () => {
        if (id) await db.update(id, data);
        else id = (await db.put(LOLCAT, data)).id;
      })
      .catch((e: Error) => onProblem(`Couldn’t save it: ${e.message}`)));
  const flush = () => {
    if (timer !== undefined) clearTimeout(timer);
    timer = undefined;
    const data = saved(untrack(meme));
    const text = JSON.stringify(data);
    if (text === last) return writing;
    last = text;
    return write(data);
  };
  return {
    meme,
    change: (by) => setMeme(by(untrack(meme))),
    keep: async (blob) => {
      if (blob === made) return;
      made = blob;
      await write({ ...saved(untrack(meme)), made: { $blob: blob } });
    },
    unsaved: () => JSON.stringify(saved(untrack(meme))) !== last,
    flush,
    follow: () =>
      effect(() => {
        meme();
        timer ??= setTimeout(() => void flush(), PAUSE);
      }),
  };
}
