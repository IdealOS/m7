// The picture of the video being edited, played as it will be saved: over what's taken
// out. videod plays the original; when playing reaches the end of a part that's kept,
// this has it go on from the next. A part that's to be faster is shown by seeking on
// through it, to where it should be by the clock, with no sound: as it'll be saved, but
// with fewer pictures a second.

import { signal, untrack, video } from "moxonkit";
import { type Film, type Pieces, playsFrom } from "./pieces.ts";

export interface Player {
  session: () => video.VideoSession | null;
  /** The frame showing, or, with no decoder, the one that would be. */
  frame: () => number;
  playing: () => boolean;
  /** Why there's no picture, or "". */
  problem: () => string;
  /** Show frame `to`, a cut point; or while the playhead's `passing`, one near it, sooner. */
  seek: (to: number, passing?: boolean) => void;
  toggle: () => void;
  /** The pieces changed. */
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
const HURRIED = 8;

/** How long a seek is waited for before where videod says it is counts again, in ms. */
const PATIENCE = 1000;

function why(e: unknown): string {
  const code = (e as { code?: unknown } | null)?.code;
  if (code === "no_decoder") return "This device has no video decoder, so there's no picture. The video can still be cut.";
  if (code === "limit_exceeded") return "Two other videos are open, so there's no picture. Close one and open this again.";
  return `There's no picture: ${e instanceof Error ? e.message : String(e)}`;
}

export function player(doc: string, film: Film, pieces: () => Pieces): Player {
  const [session, setSession] = signal<video.VideoSession | null>(null);
  // From the first part that's kept.
  const [frame, setFrame] = signal(untrack(() => playsFrom(pieces(), 0)?.from ?? 0));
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
  /** A faster part being shown: from which frame, since when, and to where. */
  let race: { from: number; since: number; to: number; speed: number; timer: ReturnType<typeof setTimeout> } | undefined;
  const stay = () => {
    if (race) clearTimeout(race.timer);
    race = undefined;
    if (turn !== undefined) clearTimeout(turn);
    turn = undefined;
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
      const next = playsFrom(pieces(), to);
      if (!next) {
        seek(Math.min(to, film.frames) - 1);
        return pause();
      }
      if (next.speed > 1) {
        seek(next.from);
        return hurry(next.from, next.to, next.speed);
      }
      resume(next.from);
    };
    race = { from, since: Date.now(), to, speed, timer: setTimeout(on, every) };
  };
  /** Playing, at `at`: go on to the next part if this one's over, else be back when it is. */
  const follow = (at: number) => {
    stay();
    const s = session();
    if (!s || !playing()) return;
    const next = playsFrom(pieces(), at);
    if (!next) return pause();
    if (next.from > at) return seek(next.from);
    if (next.speed > 1) return hurry(at, next.to, next.speed);
    // Past the last frame there's nothing to stop for: videod does.
    if (next.to < s.frames) turn = setTimeout(() => follow(next.to), ((next.to - at) / s.frameRate) * 1000);
  };

  const open = () => {
    const mine = ++opening;
    const gone = () => closed || mine !== opening;
    video
      .open(doc, {
        onEnded: () => {
          if (gone()) return;
          stay();
          setPlaying(false);
        },
        onPosition: (at, on) => {
          if (gone()) return;
          // From before the seek on its way: videod says where that lands.
          const near = going?.near ?? false;
          if (going && !near && at !== going.to && Date.now() - going.at < PATIENCE) return;
          going = undefined;
          // In a faster part it's paused, as far as videod knows.
          if (!race) setPlaying(on);
          if (waiting !== undefined) {
            const { to, near } = waiting;
            waiting = undefined;
            return seek(to, near);
          }
          // The playhead's where it was dragged to, not at the picture shown on the way.
          if ((near && !on) || race) return;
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
    playing,
    problem,
    seek: (to, passing) => {
      const was = race !== undefined;
      stay();
      if (was) resume();
      seek(to, passing);
    },
    toggle: () => {
      const s = session();
      if (!s) return;
      if (playing()) {
        stay();
        return pause();
      }
      // At the end, or past all that's kept: from the top.
      const at = frame() >= s.frames - 1 ? 0 : frame();
      const next = playsFrom(pieces(), at) ?? playsFrom(pieces(), 0);
      if (!next) return;
      if (next.from !== frame()) seek(next.from);
      setPlaying(true);
      void s.play().catch(() => setPlaying(false));
      if (!going) follow(frame());
    },
    changed: () => {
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
