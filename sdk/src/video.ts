// Video, through the `video` service (it needs the `service:video` grant). Open a
// `Video`, then show it in a `surface` node (`service: "video"`, `id: video.id`,
// `input: false`) shaped like the picture: videod's frames are the video's own
// size, and the compositor scales them to the node. It starts paused on its first
// frame. The video is read as the app, so it opens only one the app may read.

import { request, stream } from "./bus.ts";
import type { RequestError } from "./bus.ts";
import type { Card, Cover, CutPart, CutPoints, CutResult, Overlay, VideoEvent, VideoInfo } from "./protocol.ts";

export interface VideoSession {
  /** The session's id at videod: the surface node's `id`. */
  readonly id: string;
  /** The picture's size in pixels. */
  readonly width: number;
  readonly height: number;
  readonly frameRate: number;
  readonly frames: number;
  /** Resolves when the video closes: closed by the app, or decoding failed (with why). */
  readonly closed: Promise<string | undefined>;
  play(): Promise<void>;
  pause(): Promise<void>;
  /** Go to the keyframe at or before `frame` (from 0) and show it; or if `exact`, to
   * `frame` itself, which can take a moment longer. */
  seek(frame: number, exact?: boolean): Promise<void>;
  close(): void;
}

export interface VideoListener {
  /** It played to the end and paused; `play` starts it again from the top. */
  onEnded?: () => void;
  /**
   * Frame `frame` (from 0) is showing, and whether it's playing: after each
   * play, pause and seek (the frame a seek landed on), at the end,
   * and four times a second while playing.
   */
  onPosition?: (frame: number, playing: boolean) => void;
  /**
   * Playing is held up waiting on the network (a stream from a server) or on
   * its sound, or goes on again: the frame showing stays until then. Said only
   * on a change, while playing or seeking.
   */
  onBuffering?: (buffering: boolean) => void;
}

/**
 * What Video `doc`'s file holds: its codec, size, tracks. It needs no decoder and
 * opens nothing. What isn't known is left out.
 */
export function describe(doc: string): Promise<VideoInfo> {
  return request<VideoInfo>("video", "describe", { doc });
}

/**
 * Where Video `doc` can be cut: its keyframes, and any other frame if `exact`, which
 * takes a device that can code video. It needs no decoder. Rejects with the
 * code `not_cuttable` for a video that isn't H.264 in an MP4 file.
 */
export function cutPoints(doc: string): Promise<CutPoints> {
  return request<CutPoints>("video", "cut_points", { doc }, { timeoutMs: 60_000 });
}

/**
 * Make a new Video, called `title`, of `parts` of Video `doc`: its id. Each part is the
 * frames `from` up to, not including, `to`, both cut points (or `to` the end), in order.
 * The picture and sound are copied as they're coded, so nothing is lost and it takes
 * about as long as copying the file; only where a part starts between keyframes are the
 * pictures up to the next one coded again. For a video that's `exact`,
 * `covers` are boxes to hide, so what was there isn't in the new one, and `overlays` are
 * PNGs to lay over it, as captions are, and `cards` are PNGs to show between the parts, as
 * titles are. The app needs `create` access to `Video`. Rejects
 * with the code `no_space` if the disk hasn't room.
 */
export function cut(doc: string, title: string, parts: readonly CutPart[], drawn: { covers?: readonly Cover[]; overlays?: readonly Overlay[]; cards?: readonly Card[] } = {}): Promise<string> {
  return request<CutResult>("video", "cut", { doc, title, parts, ...drawn }, { timeoutMs: 1_800_000 }).then((r) => r.doc);
}

/**
 * Open Video `doc`, or `{ ticket }` from a service that hands out streams (the
 * `jellyfin` service's `play`): videod redeems it with that service. Rejects with the error's `code`: `unreadable` (not a stream
 * videod can play), `no_decoder` (this device has no hardware decoder), `not_found`
 * or `permission_denied` (the app may not read it), `limit_exceeded`.
 */
export function open(doc: string | { ticket: string }, listener: VideoListener = {}): Promise<VideoSession> {
  return new Promise((resolve, reject) => {
    let opened = false;
    let done = (_why?: string) => {};
    const closed = new Promise<string | undefined>((r) => (done = r));
    const cancel = stream<VideoEvent>(
      "video",
      "open",
      typeof doc === "string" ? { doc } : { ticket: doc.ticket },
      (event) => {
        switch (event.event) {
          case "opened": {
            opened = true;
            const id = event.id;
            resolve({
              id,
              width: event.width,
              height: event.height,
              frameRate: event.frame_rate,
              frames: event.frames,
              closed,
              play: () => request<null>("video", "play", { id }).then(() => {}),
              pause: () => request<null>("video", "pause", { id }).then(() => {}),
              seek: (frame, exact = false) => request<null>("video", "seek", exact ? { id, frame, exact } : { id, frame }).then(() => {}),
              close: () => {
                cancel();
                done();
              },
            });
            break;
          }
          case "ended":
            listener.onEnded?.();
            break;
          case "position":
            listener.onPosition?.(event.frame, event.playing);
            break;
          case "buffering":
            listener.onBuffering?.(event.buffering);
            break;
          case "failed":
            done(event.reason);
            break;
        }
      },
      (error?: RequestError) => {
        if (!opened) reject(error ?? new Error("the video closed before it opened"));
        done(error?.message);
      },
    );
  });
}
