// The picture of the video being edited, played as it will be saved: over what's taken
// out. videod plays the original; when playing reaches the end of a part that's kept,
// this has it go on from the next. A part that's to be faster is shown by seeking on
// through it, to where it should be by the clock, with no sound: as it'll be saved, but
// with fewer pictures a second. While a title card's shown it's paused, and already where
// it goes on from after that.

import { signal, untrack, video } from "moxonkit";
import type { Film, Pieces } from "./pieces.ts";
import { type Item, type Place, reel, type Titles } from "./titles.ts";

export interface Player {
  session: () => video.VideoSession | null;
  /** The frame showing, or, with no decoder, the one that would be. */
  frame: () => number;
  /** The same, and between what videod says while a part with a fade plays: smoothly. */
  closely: () => number;
  /** The title card that's shown in its place, and how many frames of it have been. */
  card: () => Place["card"] | null;
  playing: () => boolean;
  /** Why there's no picture, or "". */
  problem: () => string;
  /** Show frame `to`, a cut point; or while the playhead's `passing`, one near it, sooner.
   * Or a card, which is before that. */
  seek: (to: number, passing?: boolean, card?: Place["card"]) => void;
  toggle: () => void;
  /** The pieces or titles changed. */
  changed: () => void;
  /** Let go of the video, for its decoder's room, until it's to `wake`. */
  rest: () => void;
  /** Open it again, where it was. */
  wake: () => void;
  /** Whether it's let go of. */
  resting: () => boolean;
  close: () => void;
}

/** How often a faster part's picture is moved on, in ms, and from which speed only
 * keyframes are shown of it: decoding all there is between takes too long. */
const STRIDE = 100;
/** How often a card or a fade's moved on, in ms. */
const SMOOTH = 40;
const HURRIED = 8;

/** How long a seek is waited for before where videod says it is counts again, in ms. */
const PATIENCE = 1000;

function why(e: unknown): string {
  const code = (e as { code?: unknown } | null)?.code;
  if (code === "no_decoder") return "This device has no video decoder, so there's no picture. The video can still be cut.";
  if (code === "limit_exceeded") return "Two other videos are open, so there's no picture. Close one and open this again.";
  return `There's no picture: ${e instanceof Error ? e.message : String(e)}`;
}

type PartItem = Extract<Item, { kind: "part" }>;
type CardItem = Extract<Item, { kind: "card" }>;
const isPart = (i: Item): i is PartItem => i.kind === "part";

export function player(doc: string, film: Film, pieces: () => Pieces, titles: () => Titles = () => []): Player {
  const items = () => reel(pieces(), titles());
  /** What comes after the part that ends at `to`, or if there's none, after all before it. */
  const after = (to: number): Item | undefined => {
    const all = items();
    return all[all.findLastIndex((i) => isPart(i) && i.to <= to) + 1];
  };
  const [session, setSession] = signal<video.VideoSession | null>(null);
  // From the first thing that's shown.
  const [frame, setFrame] = signal(untrack(() => items().find(isPart)?.from ?? 0));
  const [card, setCard] = signal<Place["card"] | null>(untrack(() => {
    const first = items()[0];
    return first?.kind === "card" ? { id: first.title.id, into: 0 } : null;
  }));
  const [playing, setPlaying] = signal(false);
  const [problem, setProblem] = signal("");
  const [resting, setResting] = signal(false);
  let closed = false;
  /** Which opening of the video counts: one before it has been let go of. */
  let opening = 0;
  /** A seek on its way: where to, and since when. */
  let going: { to: number; at: number; near: boolean } | undefined;
  /** One asked for meanwhile: only the last matters. */
  let waiting: { to: number; near: boolean } | undefined;
  /** When playing comes to the end of the part it's in. */
  let turn: ReturnType<typeof setTimeout> | undefined;
  /** And where that is. */
  let until: number | undefined;
  /** A card being shown: when it's to move on. */
  let showing: ReturnType<typeof setTimeout> | undefined;
  /** Where playing is by the clock, in a part that fades, and when that's to move on. */
  const [clocked, setClocked] = signal<number | null>(null);
  let beat: ReturnType<typeof setTimeout> | undefined;
  /** A faster part being shown: from which frame, since when, and to where. */
  let race: { from: number; since: number; to: number; speed: number; timer: ReturnType<typeof setTimeout> } | undefined;
  const stay = () => {
    if (race) clearTimeout(race.timer);
    race = undefined;
    if (turn !== undefined) clearTimeout(turn);
    turn = undefined;
    if (showing !== undefined) clearTimeout(showing);
    showing = undefined;
    if (beat !== undefined) clearTimeout(beat);
    beat = undefined;
    setClocked(null);
  };
  /** In a part up to `to`, from `at` now: count on. */
  const count = (at: number, to: number) => {
    const since = Date.now();
    const on = () => {
      setClocked(Math.min(to - 1, at + Math.floor(((Date.now() - since) / 1000) * film.frameRate)));
      beat = setTimeout(on, SMOOTH);
    };
    on();
  };

  const seek = (to: number, passing = false) => {
    setFrame(to);
    const s = session();
    if (!s) return;
    if (going && Date.now() - going.at < PATIENCE) {
      waiting = { to, near: passing };
      return;
    }
    // A cut point that isn't a keyframe takes decoding all since the one before it.
    const exact = film.exact && !passing;
    going = { to, at: Date.now(), near: film.exact && passing };
    void s.seek(to, exact).catch(() => {});
  };
  const pause = () => {
    until = undefined;
    setPlaying(false);
    void session()?.pause().catch(() => {});
  };
  /** Have videod play again, from `at` if that isn't where it is. */
  const resume = (at?: number) => {
    void session()?.play().catch(() => setPlaying(false));
    if (at !== undefined) seek(at);
  };
  const hurry = (from: number, to: number, speed: number) => {
    void session()?.pause().catch(() => {});
    const every = Math.max(STRIDE, speed >= HURRIED ? 1000 / speed : 0);
    const on = () => {
      if (!race) return;
      const at = Math.floor(race.from + ((Date.now() - race.since) / 1000) * film.frameRate * race.speed);
      if (at < race.to) {
        race.timer = setTimeout(on, every);
        return seek(at, race.speed >= HURRIED);
      }
      race = undefined;
      const next = after(to);
      if (!next) {
        seek(Math.min(to, film.frames) - 1);
        return pause();
      }
      go(next, true);
    };
    race = { from, since: Date.now(), to, speed, timer: setTimeout(on, every) };
  };
  /** Show a card, from `into` frames into it, and then what comes after. */
  const show = ({ title }: CardItem, into = 0) => {
    stay();
    until = undefined;
    setPlaying(true);
    setCard({ id: title.id, into });
    void session()?.pause().catch(() => {});
    // So that it's there by the time it's seen.
    const from = items().find((i, n, all) => isPart(i) && n > all.findIndex((o) => o.kind === "card" && o.title.id === title.id));
    if (from && isPart(from) && from.from !== frame()) seek(from.from);
    const since = Date.now();
    const on = () => {
      showing = undefined;
      const all = items();
      const i = all.findIndex((o) => o.kind === "card" && o.title.id === title.id);
      const now = all[i];
      if (now?.kind !== "card") return;
      const at = into + Math.floor(((Date.now() - since) / 1000) * film.frameRate);
      if (at < now.title.frames) {
        setCard({ id: title.id, into: at });
        showing = setTimeout(on, SMOOTH);
        return;
      }
      const next = all[i + 1];
      // The last there is stays.
      if (next) return go(next, true);
      setCard({ id: title.id, into: now.title.frames - 1 });
      pause();
    };
    showing = setTimeout(on, SMOOTH);
  };
  /** Go on to `next`, with videod playing, or `paused`. */
  const go = (next: Item, paused: boolean) => {
    if (next.kind === "card") return show(next);
    setCard(null);
    const there = frame() === next.from;
    if (next.speed > 1) {
      if (!there) seek(next.from);
      return hurry(next.from, next.to, next.speed);
    }
    if (!paused) return seek(next.from);
    resume(there ? undefined : next.from);
    if (there && !going) follow(next.from);
  };
  /** Playing, at `at`: go on to the next part if this one's over, else be back when it is. */
  const follow = (at: number) => {
    stay();
    const s = session();
    if (!s || !playing()) return;
    // The part that was playing is over, or there's none here.
    const over = until !== undefined && at >= until ? until : undefined;
    const part = items().filter(isPart).find((p) => p.from <= at && at < p.to);
    const next = over !== undefined || !part ? after(over ?? at) : part;
    until = undefined;
    if (!next) return pause();
    if (!isPart(next) || at < next.from || at >= next.to) return go(next, false);
    if (next.speed > 1) return hurry(at, next.to, next.speed);
    until = next.to;
    if (next.fadeIn || next.fadeOut) count(at, next.to);
    // Past the last frame there's nothing to stop for, unless there's a card: videod does.
    if (next.to < s.frames || after(next.to)) turn = setTimeout(() => follow(next.to), ((next.to - at) / s.frameRate) * 1000);
  };

  const open = () => {
    const mine = ++opening;
    const gone = () => closed || mine !== opening;
    video
      .open(doc, {
        onEnded: () => {
          if (gone() || untrack(card)) return;
          const next = until === undefined ? undefined : after(until);
          if (next?.kind === "card") return show(next);
          stay();
          setPlaying(false);
        },
        onPosition: (at, on) => {
          if (gone()) return;
          // From before the seek on its way: videod says where that lands.
          const near = going?.near ?? false;
          if (going && !near && at !== going.to && Date.now() - going.at < PATIENCE) return;
          going = undefined;
          // In a faster part or on a card it's paused, as far as videod knows.
          if (!race && !card()) setPlaying(on);
          if (waiting !== undefined) {
            const { to, near } = waiting;
            waiting = undefined;
            return seek(to, near);
          }
          // The playhead's where it was dragged to, not at the picture shown on the way.
          if ((near && !on) || race || card()) return;
          setFrame(at);
          follow(at);
        },
      })
      .then(
        (s) => {
          if (gone()) return s.close();
          setSession(s);
          if (frame() > 0) seek(frame());
          void s.closed.then((reason) => {
            if (gone()) return;
            stay();
            setSession(null);
            setPlaying(false);
            if (reason) setProblem(`The picture stopped: ${reason}`);
          });
        },
        (e: unknown) => {
          if (!gone()) setProblem(why(e));
        },
      );
  };
  open();

  return {
    session,
    frame,
    closely: () => clocked() ?? frame(),
    card,
    playing,
    problem,
    seek: (to, passing, into) => {
      // On a card, or in a faster part, videod's paused.
      const was = race !== undefined || (playing() && card() !== null);
      stay();
      until = undefined;
      if (into) {
        const item = items().find((i): i is CardItem => i.kind === "card" && i.title.id === into.id);
        if (item && playing() && !passing) return show(item, into.into);
        void session()?.pause().catch(() => {});
      }
      setCard(into ?? null);
      if (was && !into) resume();
      seek(to, passing);
    },
    toggle: () => {
      const s = session();
      if (!s) return;
      if (playing()) {
        stay();
        return pause();
      }
      const all = items();
      const on = card();
      const i = all.findIndex((o) => o.kind === "card" && o.title.id === on?.id);
      const shown = all[i];
      if (on && shown?.kind === "card" && (on.into < shown.title.frames - 1 || all[i + 1])) return show(shown, on.into);
      // At the end, or past all that's kept: from the top.
      const at = frame();
      const here = !on && at < s.frames - 1 ? (all.find((o) => isPart(o) && o.from <= at && at < o.to) ?? after(at)) : undefined;
      const next = here ?? all[0];
      if (!next) return;
      setCard(null);
      if (next.kind === "card") return show(next);
      if (next !== here || next.from > at) seek(next.from);
      setPlaying(true);
      void s.play().catch(() => setPlaying(false));
      if (!going) follow(frame());
    },
    changed: () => {
      until = undefined;
      const on = card();
      if (on) {
        if (titles().some((t) => t.id === on.id)) return;
        stay();
        setCard(null);
        if (playing()) resume(frame());
        return;
      }
      // What's playing may be faster now, or not any more.
      if (race) {
        stay();
        return resume(frame());
      }
      if (!going) follow(frame());
    },
    rest: () => {
      if (closed || untrack(resting)) return;
      setResting(true);
      opening++;
      stay();
      going = waiting = undefined;
      const s = untrack(session);
      setPlaying(false);
      setSession(null);
      s?.close();
    },
    wake: () => {
      if (closed || !untrack(resting)) return;
      setResting(false);
      setProblem("");
      open();
    },
    resting,
    close: () => {
      closed = true;
      stay();
      session()?.close();
    },
  };
}
