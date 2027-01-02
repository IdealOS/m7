// What the Videos app knows about videos, without any UI: a `Video` document as
// a clip in the library, the library's order, times as words, the actions the
// player does, and seeks that don't pile up. Kept apart so it can be tested on
// its own.

import type { Doc } from "moxonkit";
import { countText } from "../../../sdk/src/count.ts";

/** One `Video` document, as the app reads it. */
export interface Clip {
  id: string;
  title: string;
  /** Its poster frame's blob (a JPEG importd had videod make). */
  poster?: string;
  /** Seconds. */
  duration?: number;
  width?: number;
  height?: number;
  /** When it was imported, in milliseconds since the Unix epoch. */
  imported?: number;
}

/** The fields a library query needs. */
export const FIELDS = ["title", "poster", "duration", "width", "height", "source"];

const isNum = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v);
const isStr = (v: unknown): v is string => typeof v === "string";
const blobOf = (v: unknown): string | undefined => {
  const hash = (v as { $blob?: unknown } | null)?.$blob;
  return isStr(hash) && hash !== "" ? hash : undefined;
};

/** A document as a clip. */
export function clipOf(d: Doc): Clip {
  const data = d.data as Record<string, unknown>;
  const c: Clip = { id: d.id, title: isStr(data.title) && data.title !== "" ? data.title : "Untitled" };
  const poster = blobOf(data.poster);
  if (poster) c.poster = poster;
  if (isNum(data.duration) && data.duration >= 0) c.duration = data.duration;
  if (isNum(data.width) && isNum(data.height) && data.width > 0 && data.height > 0) {
    c.width = data.width;
    c.height = data.height;
  }
  const imported = (data.source as { imported?: unknown } | null | undefined)?.imported;
  if (isNum(imported)) c.imported = imported;
  return c;
}

/** The library's order: the latest imported first, then by title. */
export function newestFirst(clips: Clip[]): Clip[] {
  return [...clips].sort(
    (a, b) => (b.imported ?? 0) - (a.imported ?? 0) || a.title.localeCompare(b.title) || a.id.localeCompare(b.id),
  );
}

/** Seconds as a clock: "0:05", "12:34", "1:02:03". */
export function clock(secs: number): string {
  const s = Math.max(0, Math.floor(Number.isFinite(secs) ? secs : 0));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const ss = String(s % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
}

/** A clip's length and size in a line: "1:00 · 1920×1080". */
export function details(c: Clip): string {
  const parts: string[] = [];
  if (c.duration !== undefined) parts.push(clock(c.duration));
  if (c.width !== undefined && c.height !== undefined) parts.push(`${c.width}×${c.height}`);
  return parts.join(" · ");
}

/** "3 videos", "1 video", "No videos". */
export function videoCount(n: number): string {
  return n === 0 ? "No videos" : countText(n, "video", "videos");
}

/** What to call these clips: “Beach day”, or "3 videos". */
export function nameOf(clips: readonly Clip[]): string {
  return clips.length === 1 ? `“${clips[0].title}”` : countText(clips.length, "video", "videos");
}

/** The clip to select once those with these `ids` are gone: the one after the
 * first of them, or the last if none follow. */
export function afterDeleting(clips: readonly Clip[], ids: readonly string[]): string | undefined {
  const first = clips.findIndex((c) => ids.includes(c.id));
  const left = clips.filter((c) => !ids.includes(c.id));
  return (clips.slice(Math.max(0, first)).find((c) => !ids.includes(c.id)) ?? left.at(-1))?.id;
}

/** The largest box of the picture's shape that fits in `w` x `h`. */
export function fitted(w: number, h: number, pictureW: number, pictureH: number): { w: number; h: number } {
  if (w <= 0 || h <= 0 || pictureW <= 0 || pictureH <= 0) return { w: Math.max(1, w), h: Math.max(1, h) };
  const scale = Math.min(w / pictureW, h / pictureH);
  return { w: Math.max(1, Math.round(pictureW * scale)), h: Math.max(1, Math.round(pictureH * scale)) };
}

/** The frame at `secs`, within a video of `frames` frames. */
export function frameAt(secs: number, frameRate: number, frames: number): number {
  return Math.min(Math.max(0, frames - 1), Math.max(0, Math.round(secs * frameRate)));
}

/** Seconds an arrow key moves, on the seek slider or off it. */
export const STEP = 5;

/** Two clicks this close, in milliseconds, are a double click. */
const DOUBLE_CLICK = 400;

/** What hears clicks, calling `then` for each double one. */
export function doubleClicks(then: () => void, now: () => number = Date.now): () => void {
  let last = -Infinity;
  return () => {
    const at = now();
    const twice = at - last <= DOUBLE_CLICK;
    last = twice ? -Infinity : at;
    if (twice) then();
  };
}

/**
 * Whether the player's controls show. In a window, always. Over a video that fills
 * the screen, with the pointer, which hides when it's left alone; and whenever it
 * isn't playing.
 */
export function controlsShow(at: { full: boolean; pointer: boolean; playing: boolean }): boolean {
  return !at.full || at.pointer || !at.playing;
}

/** What one of the player's actions does. */
export type Action =
  | { kind: "toggle" }
  | { kind: "skip"; by: number }
  | { kind: "start" }
  | { kind: "full" };

/**
 * The player's own actions, which keymap.json gives keys: Space or K plays and
 * pauses, J and L go back and on ten seconds, the arrows five, 0 or Home to the
 * start, F fills the screen or stops. (The seek slider has arrows, Home and End of
 * its own; Escape leaves full screen, and else goes back to the library.) Keys alone, they act only while the focus isn't in a text
 * field, and a focused button keeps its Space.
 */
export const PLAYER_ACTIONS: readonly { readonly id: string; readonly label: string; readonly does: Action }[] = [
  { id: "videos.play-pause", label: "Play or Pause", does: { kind: "toggle" } },
  { id: "videos.skip-back", label: "Back 10 Seconds", does: { kind: "skip", by: -10 } },
  { id: "videos.skip-forward", label: "Forward 10 Seconds", does: { kind: "skip", by: 10 } },
  { id: "videos.step-back", label: "Back 5 Seconds", does: { kind: "skip", by: -STEP } },
  { id: "videos.step-forward", label: "Forward 5 Seconds", does: { kind: "skip", by: STEP } },
  { id: "videos.to-start", label: "Go to Start", does: { kind: "start" } },
  { id: "videos.full-screen", label: "Full Screen", does: { kind: "full" } },
];

/**
 * Seeks one at a time: while one is on its way, a newer one waits, replacing any
 * that waited before, so dragging the slider sends the latest place, not every
 * place it passed.
 */
export function seeker(send: (frame: number) => Promise<void>): (frame: number) => void {
  let busy = false;
  let waiting: number | null = null;
  const go = (frame: number) => {
    busy = true;
    send(frame)
      .catch(() => {})
      .finally(() => {
        busy = false;
        if (waiting !== null) {
          const next = waiting;
          waiting = null;
          go(next);
        }
      });
  };
  return (frame) => {
    if (busy) waiting = frame;
    else go(frame);
  };
}
