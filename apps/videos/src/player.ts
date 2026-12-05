// The video playing, if any: one session with videod at a time. Opening another
// closes the one before first (videod plays two at most, for every app
// together, so a viewer that kept them would soon be refused). It follows where
// videod says the video is, and steers it.

import { batch, signal, video } from "@idealos/sdk";
import { frameAt, seeker } from "./videos.ts";

export interface Player {
  /** The Video open (its id), or null. */
  doc: () => string | null;
  /** The session, once videod has opened it. */
  session: () => video.VideoSession | null;
  playing: () => boolean;
  /** Seconds in, as videod last said. */
  position: () => number;
  /** Seconds long. */
  length: () => number;
  /** Why it couldn't open or stopped, or "". */
  problem: () => string;
  open(doc: string): void;
  close(): void;
  toggle(): void;
  /** Go to `secs` in (the keyframe at or before it). */
  seekTo(secs: number): void;
  /** Go `by` seconds on (back if negative). */
  skip(by: number): void;
}

/** Words for why a video couldn't open, by the error's code. */
function why(e: unknown): string {
  const code = (e as { code?: unknown } | null)?.code;
  switch (code) {
    case "no_decoder":
      return "This device has no video decoder, so videos play only on the device.";
    case "unreadable":
      return "This video can't be played: it isn't H.264 in MP4 or Matroska.";
    case "limit_exceeded":
      return "Another app is playing two videos already. Close one and try again.";
    default:
      return `This video couldn't be opened: ${e instanceof Error ? e.message : String(e)}`;
  }
}

export function createPlayer(): Player {
  const [doc, setDoc] = signal<string | null>(null);
  const [session, setSession] = signal<video.VideoSession | null>(null);
  const [playing, setPlaying] = signal(false);
  const [position, setPosition] = signal(0);
  const [problem, setProblem] = signal("");
  // Which open is the latest: one that finishes after another began is closed.
  let opening = 0;
  let seek = (_frame: number) => {};

  const close = () => {
    opening++;
    session()?.close();
    batch(() => {
      setSession(null);
      setDoc(null);
      setPlaying(false);
      setPosition(0);
      setProblem("");
    });
  };

  const length = () => {
    const s = session();
    return s ? s.frames / s.frameRate : 0;
  };

  const seekTo = (secs: number) => {
    const s = session();
    if (!s) return;
    const frame = frameAt(secs, s.frameRate, s.frames);
    // Show the place at once; videod's next position says where it landed.
    setPosition(frame / s.frameRate);
    seek(frame);
  };

  return {
    doc,
    session,
    playing,
    position,
    length,
    problem,
    open: (id) => {
      if (doc() === id && (session() || problem() === "")) return;
      close();
      const mine = ++opening;
      setDoc(id);
      video
        .open(id, {
          onEnded: () => setPlaying(false),
          onPosition: (frame, on) => {
            const s = session();
            batch(() => {
              if (s) setPosition(frame / s.frameRate);
              setPlaying(on);
            });
          },
        })
        .then(
          (s) => {
            if (mine !== opening) return s.close();
            seek = seeker((frame) => s.seek(frame));
            setSession(s);
            void s.closed.then((reason) => {
              if (mine === opening && reason) setProblem(`The video stopped: ${reason}`);
            });
          },
          (e: unknown) => {
            if (mine === opening) setProblem(why(e));
          },
        );
    },
    close,
    toggle: () => {
      const s = session();
      if (!s) return;
      const next = !playing();
      setPlaying(next);
      void (next ? s.play() : s.pause());
    },
    seekTo,
    skip: (by) => seekTo(Math.min(Math.max(0, position() + by), length())),
  };
}
