// The video playing, if any: one session with videod at a time. Opening another
// closes the one before first (videod plays two at most, for every app
// together, so a viewer that kept them would soon be refused). It follows where
// videod says the video is, and steers it.
//
// A video from the Jellyfin server opens the same way, with a ticket the
// jellyfin service hands out (videod fetches the stream itself; the app never
// sees the server's key). While it plays, where it is goes back to the server
// every ten seconds, on each pause and play, and when it closes, so the server
// and its other players know where to carry on.

import { batch, request, signal, video } from "@idealos/sdk";
import type { Served } from "./facts.ts";
import { SERVICE, type Track, type Tracks } from "./jellyfin.ts";
import { frameAt, seeker } from "./videos.ts";

/** Seconds between telling the server where a video is. */
export const REPORT_SECS = 10;

export interface Player {
  /** What's open: a Video's id, `jellyfin:` and an item's id, or null. */
  doc: () => string | null;
  /** The title of the Jellyfin item open, or "". */
  title: () => string;
  /** Something to know about the video playing (it has no sound), or "". */
  notice: () => string;
  /** The session, once videod has opened it. */
  session: () => video.VideoSession | null;
  playing: () => boolean;
  /** Playing is held up waiting on the network, as videod last said. */
  buffering: () => boolean;
  /** Seconds in, as videod last said. */
  position: () => number;
  /** Seconds long. */
  length: () => number;
  /** The sound and subtitle tracks of the Jellyfin item playing, or null. */
  tracks: () => Tracks | null;
  /** How the server sends the Jellyfin item playing; null for a video on this device. */
  served: () => Served | null;
  /** Play on with these tracks, from where it is. */
  choose(playing: Tracks["playing"]): void;
  /** Why it couldn't open or stopped, or "". */
  problem: () => string;
  open(doc: string): void;
  /** Play Jellyfin item `jid`, from `from` seconds in. */
  openItem(jid: string, title: string, from: number): void;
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
      return "This video can't be played: it isn't H.264 or H.265 in MP4 or Matroska.";
    case "limit_exceeded":
      return "Another app is playing two videos already. Close one and try again.";
    // The jellyfin service's own words say why.
    case "not_playable":
    case "unreachable":
    case "signed_out":
    case "denied":
      return e instanceof Error ? e.message : String(e);
    default:
      return `This video couldn't be opened: ${e instanceof Error ? e.message : String(e)}`;
  }
}

/** What the jellyfin service's `play` answers. */
interface PlayResult {
  ticket: string;
  warning?: string;
  audio_tracks?: Track[];
  subtitle_tracks?: Track[];
  audio?: number;
  subtitle?: number;
  /** The server converts the picture, and what it converts the sound to. */
  converted?: boolean;
  sound_converted?: string;
}

export function createPlayer(): Player {
  const [doc, setDoc] = signal<string | null>(null);
  const [session, setSession] = signal<video.VideoSession | null>(null);
  const [playing, setPlaying] = signal(false);
  const [buffering, setBuffering] = signal(false);
  const [position, setPosition] = signal(0);
  const [problem, setProblem] = signal("");
  const [title, setTitle] = signal("");
  const [notice, setNotice] = signal("");
  const [tracks, setTracks] = signal<Tracks | null>(null);
  const [served, setServed] = signal<Served | null>(null);
  // The Jellyfin item playing, and when the server was last told where it is.
  let item: string | null = null;
  let told = 0;
  let toldPlaying = false;
  const tell = (method: "progress" | "stopped", jid: string, position: number, paused: boolean) => {
    void request(SERVICE, method, { item: jid, position, paused }).catch((e: unknown) => {
      console.error("Videos couldn't tell the server where the video is:", e instanceof Error ? e.message : String(e));
    });
  };
  // Which open is the latest: one that finishes after another began is closed.
  let opening = 0;
  let seek = (_frame: number) => {};

  const close = () => {
    opening++;
    if (item !== null && session()) tell("stopped", item, position(), !playing());
    item = null;
    session()?.close();
    batch(() => {
      setSession(null);
      setDoc(null);
      setPlaying(false);
      setBuffering(false);
      setPosition(0);
      setProblem("");
      setTitle("");
      setNotice("");
      setTracks(null);
      setServed(null);
    });
  };

  const listener = (): video.VideoListener => ({
    onEnded: () => setPlaying(false),
    onBuffering: (on) => setBuffering(on),
    onPosition: (frame, on) => {
      const s = session();
      const secs = s ? frame / s.frameRate : position();
      batch(() => {
        if (s) setPosition(secs);
        setPlaying(on);
      });
      if (item !== null && s) {
        const now = Date.now();
        if (on !== toldPlaying || now - told >= REPORT_SECS * 1000) {
          told = now;
          toldPlaying = on;
          tell("progress", item, secs, !on);
        }
      }
    },
  });

  /** `failed` may start it another way instead of the reason being shown. */
  const opened = (mine: number, s: video.VideoSession, failed?: () => boolean) => {
    seek = seeker((frame) => s.seek(frame));
    setSession(s);
    void s.closed.then((reason) => {
      if (mine !== opening || !reason || failed?.()) return;
      setProblem(`The video stopped: ${reason}`);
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

  /**
   * With `again`, it's playing already and is to go on with other tracks; or with
   * `convert`, this device couldn't play the file as it is, and the server is to
   * convert it.
   */
  const openItem = (
    jid: string,
    name: string,
    from: number,
    again?: { chosen: Tracks["playing"]; paused: boolean; convert?: boolean },
  ) => {
    close();
    const mine = ++opening;
    batch(() => {
      setDoc(`jellyfin:${jid}`);
      setTitle(name);
    });
    let direct = false;
    /** The file couldn't be played as it is: have the server convert it, once. */
    const convertInstead = (at: number, paused: boolean) => {
      if (!direct) return false;
      console.error("Videos: this device couldn't play the file; asking the server to convert it.");
      const chosen = tracks()?.playing ?? { audio: null, subtitle: null };
      openItem(jid, name, at, { chosen, paused, convert: true });
      return true;
    };
    void (async () => {
      try {
        const p = await request<PlayResult>(
          SERVICE,
          "play",
          // (A server converting it starts there.)
          {
            item: jid,
            start: from,
            ...(again?.convert ? { convert: true } : {}),
            ...(again && again.chosen.audio !== null ? { audio: again.chosen.audio } : {}),
            ...(again && again.chosen.subtitle !== null ? { subtitle: again.chosen.subtitle } : {}),
          },
          { timeoutMs: 60_000 },
        );
        if (mine !== opening) return;
        if (p.warning) setNotice(p.warning);
        setTracks({
          audio: p.audio_tracks ?? [],
          subtitles: p.subtitle_tracks ?? [],
          playing: { audio: p.audio ?? null, subtitle: p.subtitle ?? null },
        });
        setServed({ picture: p.converted === true, sound: p.sound_converted ?? null });
        direct = !p.converted;
        const s = await video.open({ ticket: p.ticket }, listener());
        if (mine !== opening) return s.close();
        item = jid;
        told = 0;
        toldPlaying = false;
        opened(mine, s, () => convertInstead(position(), !playing()));
        if (from > 0) seekTo(from);
        tell("progress", jid, from, true);
        told = Date.now();
        if (again?.paused) return;
        setPlaying(true);
        await s.play();
      } catch (e) {
        if (mine !== opening) return;
        const code = (e as { code?: unknown } | null)?.code;
        const undecoded = code === "unreadable" || code === "no_decoder";
        if (!undecoded || !convertInstead(from, again?.paused ?? false)) setProblem(why(e));
      }
    })();
  };

  return {
    doc,
    title,
    notice,
    session,
    playing,
    buffering,
    position,
    length,
    problem,
    open: (id) => {
      if (doc() === id && (session() || problem() === "")) return;
      close();
      const mine = ++opening;
      setDoc(id);
      video.open(id, listener()).then(
        (s) => {
          if (mine !== opening) return s.close();
          opened(mine, s);
        },
        (e: unknown) => {
          if (mine === opening) setProblem(why(e));
        },
      );
    },
    tracks,
    served,
    choose: (chosen) => {
      const t = tracks();
      if (!t || item === null) return;
      if (chosen.audio === t.playing.audio && chosen.subtitle === t.playing.subtitle) return;
      openItem(item, title(), position(), { chosen, paused: !playing() });
    },
    openItem: (jid, name, from) => openItem(jid, name, from),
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
